//! Everything the relay remembers, and all its decisions. No sockets and no clock
//! in here: the caller passes the time, so tests need not wait.

use crate::RelayConfig;
use openplay_reach::ReachId;
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tracing::warn;

const MINUTE: Duration = Duration::from_secs(60);

/// Address blocks remembered at the same time. When full, new ones are refused.
const MAX_SOURCES: usize = 65_536;

/// The address a connection comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Source(IpAddr);

impl From<IpAddr> for Source {
    fn from(ip: IpAddr) -> Self {
        Self(ip.to_canonical())
    }
}

impl Source {
    /// What a connection counts against: its IPv4 address, or its IPv6 /64 and also the
    /// /48 around that. One home gets at least a /64, but a customer can have a whole
    /// /56 or /48, which is 256 or 65 536 times a /64.
    fn blocks(self) -> impl Iterator<Item = Block> {
        let block = |ip: Ipv6Addr, prefix: u32| Block {
            network: IpAddr::V6(Ipv6Addr::from(
                u128::from(ip) & (u128::MAX << (128 - prefix)),
            )),
            is_site: prefix == 48,
        };
        let (own, site) = match self.0 {
            IpAddr::V6(ip) => (block(ip, 64), Some(block(ip, 48))),
            network => {
                let is_site = false;
                (Block { network, is_site }, None)
            }
        };
        std::iter::once(own).chain(site)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Block {
    network: IpAddr,
    /// An IPv6 /48. Its limits are higher, see [`RelayConfig::ipv6_site_factor`].
    is_site: bool,
}

impl Block {
    fn factor(self, config: &RelayConfig) -> u32 {
        if self.is_site {
            config.ipv6_site_factor
        } else {
            1
        }
    }
}

/// Counters. They say how much, never who.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Open connections, parked ones and pipes, right now.
    pub connections: usize,
    pub parked: usize,
    pub pipes: usize,
    /// Since the start: pipes made, connections or requests refused because of a
    /// limit, wrong IDs, and bytes forwarded.
    pub paired: u64,
    pub refused: u64,
    pub wrong_ids: u64,
    pub bytes: u64,
    /// Minutes in which there were very many wrong IDs. Somebody may be guessing.
    pub guessing_alarms: u64,
}

/// Something counted. [`Slot`] gives it back.
#[derive(Clone, Copy)]
pub(crate) enum Use {
    /// A socket, whose address may not be known yet (behind a proxy).
    Connection,
    /// The same socket, once the address is known.
    From(Source),
    Parked(Source),
    Pipe(Source),
}

impl Use {
    fn source(self) -> Option<Source> {
        match self {
            Self::Connection => None,
            Self::From(source) | Self::Parked(source) | Self::Pipe(source) => Some(source),
        }
    }

    fn max_per_ip(self, config: &RelayConfig) -> usize {
        match self {
            Self::Connection => config.max_connections,
            Self::From(_) => config.max_connections_per_ip,
            Self::Parked(_) => config.max_parked_per_ip,
            Self::Pipe(_) => config.max_pipes_per_ip,
        }
    }
}

#[derive(Default)]
struct PerBlock {
    connections: usize,
    parked: usize,
    pipes: usize,
    new: PerMinute,
    failures: u32,
    backoff: Duration,
    /// Wrong IDs are not looked up before this, and are forgotten some time after.
    blocked_until: Option<Instant>,
}

impl PerBlock {
    fn count(&mut self, what: Use) -> &mut usize {
        match what {
            Use::Connection | Use::From(_) => &mut self.connections,
            Use::Parked(_) => &mut self.parked,
            Use::Pipe(_) => &mut self.pipes,
        }
    }

    fn is_blocked(&self, now: Instant) -> bool {
        self.blocked_until.is_some_and(|until| now < until)
    }

    fn forget_old_failures(&mut self, now: Instant, memory: Duration) {
        let quiet = |since| now.saturating_duration_since(since) >= memory;
        if self.blocked_until.is_some_and(quiet) {
            self.failures = 0;
            self.backoff = Duration::ZERO;
            self.blocked_until = None;
        }
    }

    fn fail(&mut self, now: Instant, config: &RelayConfig, allowed: u32) {
        self.forget_old_failures(now, config.failure_memory);
        self.failures += 1;
        if self.failures >= allowed {
            self.backoff = (self.backoff * 2)
                .max(config.failure_backoff)
                .min(config.failure_backoff_max);
        }
        self.blocked_until = Some(now + self.backoff);
    }
}

/// Counts events in fixed windows of one minute.
#[derive(Default)]
struct PerMinute {
    start: Option<Instant>,
    count: u32,
}

impl PerMinute {
    fn count(&mut self, now: Instant) -> u32 {
        if !self.is_running(now) {
            *self = Self {
                start: Some(now),
                count: 0,
            };
        }
        self.count
    }

    fn is_running(&self, now: Instant) -> bool {
        self.start
            .is_some_and(|start| now.saturating_duration_since(start) < MINUTE)
    }

    /// Counts one more and gives the new count.
    fn add(&mut self, now: Instant) -> u32 {
        self.count = self.count(now).saturating_add(1);
        self.count
    }
}

/// A parked receiver. `T` is how its connection is told about the sender.
struct Waiting<T> {
    expires: Instant,
    notify: T,
}

/// The answer to a sender's request.
pub(crate) enum Lookup<T> {
    Found(T),
    /// Unknown, used, expired or malformed. The caller must not know which.
    No,
    Busy,
}

pub(crate) struct State<T> {
    config: RelayConfig,
    stats: Stats,
    sources: HashMap<Block, PerBlock>,
    waiting: HashMap<ReachId, Waiting<T>>,
    failures: PerMinute,
    /// When the bytes let through so far fit in the rate.
    bytes_paid_until: Option<Instant>,
}

impl<T> State<T> {
    pub(crate) fn new(config: RelayConfig) -> Self {
        Self {
            config,
            stats: Stats::default(),
            sources: HashMap::new(),
            waiting: HashMap::new(),
            failures: PerMinute::default(),
            bytes_paid_until: None,
        }
    }

    pub(crate) fn stats(&self) -> Stats {
        self.stats
    }

    /// Counts `what`, or says no because a limit is reached.
    pub(crate) fn take(&mut self, what: Use, now: Instant) -> bool {
        let taken = self.try_take(what, now);
        if !taken {
            self.stats.refused += 1;
        }
        taken
    }

    /// Counts a connection which was turned away for another reason than a cap.
    pub(crate) fn count_refusal(&mut self) {
        self.stats.refused += 1;
    }

    fn try_take(&mut self, what: Use, now: Instant) -> bool {
        let config = &self.config;
        let is_total_full = match what {
            Use::Connection => self.stats.connections >= config.max_connections,
            Use::From(_) => false, // counted as a `Connection` already
            Use::Parked(_) => self.stats.parked >= config.max_parked,
            Use::Pipe(_) => self.stats.pipes >= config.max_pipes,
        };
        if is_total_full {
            return false;
        }

        // First look at all blocks, then count in all: a refusal must count nowhere.
        let is_new = matches!(what, Use::From(_));
        let blocks = || what.source().into_iter().flat_map(Source::blocks);
        for block in blocks() {
            let factor = block.factor(config);
            if self.sources.len() >= MAX_SOURCES && !self.sources.contains_key(&block) {
                return false;
            }
            let from = self.sources.entry(block).or_default();
            let max = what.max_per_ip(config).saturating_mul(factor as usize);
            let max_new = config.connections_per_minute_per_ip.saturating_mul(factor);
            if *from.count(what) >= max || (is_new && from.new.count(now) >= max_new) {
                return false;
            }
        }
        for block in blocks() {
            let from = self.sources.entry(block).or_default();
            *from.count(what) += 1;
            if is_new {
                from.new.add(now);
            }
        }
        if let Some(total) = self.total(what) {
            *total += 1;
        }
        true
    }

    fn give_back(&mut self, what: Use) {
        for block in what.source().into_iter().flat_map(Source::blocks) {
            *self.sources.entry(block).or_default().count(what) -= 1;
        }
        if let Some(total) = self.total(what) {
            *total -= 1;
        }
    }

    fn total(&mut self, what: Use) -> Option<&mut usize> {
        match what {
            Use::Connection => Some(&mut self.stats.connections),
            Use::From(_) => None,
            Use::Parked(_) => Some(&mut self.stats.parked),
            Use::Pipe(_) => Some(&mut self.stats.pipes),
        }
    }

    /// Gives a parked receiver its ID.
    pub(crate) fn park(&mut self, notify: T, now: Instant) -> ReachId {
        let expires = now + self.config.id_ttl;
        loop {
            // A clash with a live ID is next to impossible, but would hand one
            // receiver's sender to another.
            if let Entry::Vacant(free) = self.waiting.entry(ReachId::random()) {
                let id = free.key().clone();
                free.insert(Waiting { expires, notify });
                return id;
            }
        }
    }

    pub(crate) fn unpark(&mut self, id: &ReachId) {
        self.waiting.remove(id);
    }

    /// A sender from `source` asks for `id`, which is `None` if it was malformed.
    ///
    /// On [`Lookup::Found`] the ID is used up and a pipe is counted for `source`,
    /// which the caller gives back. The limits are checked first, so that
    /// [`Lookup::Busy`] says nothing about the ID.
    pub(crate) fn connect(
        &mut self,
        id: Option<ReachId>,
        source: Source,
        now: Instant,
    ) -> Lookup<T> {
        let blocked = source.blocks().any(|block| {
            let from = self.sources.get(&block);
            from.is_some_and(|from| from.is_blocked(now))
        });
        if blocked {
            self.stats.refused += 1;
            return Lookup::Busy;
        }
        if !self.take(Use::Pipe(source), now) {
            return Lookup::Busy;
        }

        let found = id
            .and_then(|id| self.waiting.remove(&id))
            .filter(|waiting| now < waiting.expires);
        if let Some(waiting) = found {
            self.stats.paired += 1;
            return Lookup::Found(waiting.notify);
        }

        self.give_back(Use::Pipe(source));
        self.stats.wrong_ids += 1;
        // Only a warning. A limit for everyone together would let anyone who sends
        // enough wrong IDs switch the relay off for all others.
        if self.failures.add(now) == self.config.failures_alarm_per_minute {
            self.stats.guessing_alarms += 1;
            warn!("Very many wrong IDs in one minute. Somebody may be guessing");
        }
        for block in source.blocks() {
            let allowed = self.config.failures_per_ip;
            let allowed = allowed.saturating_mul(block.factor(&self.config));
            let from = self.sources.entry(block).or_default();
            from.fail(now, &self.config, allowed);
        }
        Lookup::No
    }

    /// Counts forwarded bytes, and says how long to wait before sending them. One
    /// second worth of bytes may pass at once.
    pub(crate) fn forward(&mut self, bytes: u64, now: Instant) -> Duration {
        self.stats.bytes += bytes;
        let paid = self.bytes_paid_until.unwrap_or(now).max(now);
        let cost = Duration::from_secs_f64(bytes as f64 / self.config.bytes_per_second as f64);
        self.bytes_paid_until = Some(paid + cost);
        (paid + cost)
            .saturating_duration_since(now)
            .saturating_sub(Duration::from_secs(1))
    }

    /// Drops what is known about addresses which are gone and owe nothing.
    pub(crate) fn sweep(&mut self, now: Instant) {
        let memory = self.config.failure_memory;
        self.sources.retain(|_, from| {
            from.forget_old_failures(now, memory);
            from.connections + from.parked + from.pipes > 0
                || from.new.is_running(now)
                || from.blocked_until.is_some()
        });
    }
}

/// The state, shared by all connections.
pub(crate) struct Shared<T>(Mutex<State<T>>);

impl<T> Shared<T> {
    pub(crate) fn new(state: State<T>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(state)))
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State<T>> {
        // The counters stay usable even if a task panicked with the lock held.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn take(self: &Arc<Self>, what: Use) -> Option<Slot<T>> {
        let taken = self.lock().take(what, Instant::now());
        taken.then(|| self.slot(what))
    }

    /// Wraps something which is counted already.
    pub(crate) fn slot(self: &Arc<Self>, what: Use) -> Slot<T> {
        Slot {
            shared: Arc::clone(self),
            what,
        }
    }
}

/// Gives back what was counted when dropped, on every way out of a task.
pub(crate) struct Slot<T> {
    shared: Arc<Shared<T>>,
    what: Use,
}

impl<T> Drop for Slot<T> {
    fn drop(&mut self) {
        self.shared.lock().give_back(self.what);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn source(last: u8) -> Source {
        IpAddr::from([192, 0, 2, last]).into()
    }

    fn state(change: impl FnOnce(&mut RelayConfig)) -> (State<u8>, Instant) {
        let mut config = RelayConfig::default();
        change(&mut config);
        (State::new(config), Instant::now())
    }

    fn is_no(answer: Lookup<u8>) -> bool {
        matches!(answer, Lookup::No)
    }

    fn is_busy(answer: Lookup<u8>) -> bool {
        matches!(answer, Lookup::Busy)
    }

    #[test]
    fn an_id_works_once() {
        let (mut state, now) = state(|_| {});
        let id = state.park(7, now);
        let first = state.connect(Some(id.clone()), source(1), now);
        assert!(matches!(first, Lookup::Found(7)));
        assert!(is_no(state.connect(Some(id), source(1), now)));
        assert_eq!((state.stats().paired, state.stats().pipes), (1, 1));
    }

    #[test]
    fn an_id_works_till_its_time_is_over_and_not_after() {
        let ttl = RelayConfig::default().id_ttl;
        assert_eq!(ttl, Duration::from_secs(900));
        for (age, works) in [(ttl - SECOND, true), (ttl, false), (ttl * 2, false)] {
            let (mut state, now) = state(|_| {});
            let id = state.park(7, now);
            let answer = state.connect(Some(id), source(1), now + age);
            assert_eq!(matches!(answer, Lookup::Found(7)), works, "{age:?}");
            assert_eq!(is_no(answer), !works, "{age:?}");
        }
    }

    #[test]
    fn unparking_makes_the_id_unknown() {
        let (mut state, now) = state(|_| {});
        let id = state.park(7, now);
        state.unpark(&id);
        assert!(is_no(state.connect(Some(id), source(1), now)));
    }

    #[test]
    fn wrong_ids_make_the_wait_longer_each_time_for_that_address_only() {
        let (mut state, mut now) = state(|c| {
            c.failures_per_ip = 3;
            c.failure_backoff = 30 * SECOND;
            c.failure_backoff_max = 100 * SECOND;
        });
        for _ in 0..3 {
            assert!(is_no(state.connect(None, source(1), now)));
        }
        for wait in [30, 60, 100, 100] {
            let good = state.park(7, now);
            let early = now + wait * SECOND - Duration::from_millis(1);
            assert!(is_busy(state.connect(Some(good.clone()), source(1), early)));
            // The refusal did not use up the ID, and others are not affected.
            let other = state.connect(Some(good), source(2), early);
            assert!(matches!(other, Lookup::Found(7)));

            now += wait * SECOND;
            assert!(is_no(state.connect(None, source(1), now)), "after {wait} s");
        }
    }

    #[test]
    fn wrong_ids_are_forgotten_after_a_quiet_time() {
        let (mut state, now) = state(|c| c.failures_per_ip = 2);
        assert!(is_no(state.connect(None, source(1), now)));
        let later = now + RelayConfig::default().failure_memory;
        assert!(is_no(state.connect(None, source(1), later)));
        // This would be the second of two, had the first not been forgotten.
        assert!(is_no(state.connect(None, source(1), later)));
        assert!(is_busy(state.connect(None, source(1), later)));
    }

    /// Otherwise it would be a switch with which anyone can turn the relay off.
    #[test]
    fn very_many_wrong_ids_raise_an_alarm_and_refuse_nobody_else() {
        let (mut state, now) = state(|c| c.failures_alarm_per_minute = 3);
        for last in 1..=5 {
            assert!(is_no(state.connect(None, source(last), now)));
        }
        assert_eq!(state.stats().guessing_alarms, 1, "one for each minute");
        let id = state.park(7, now);
        let answer = state.connect(Some(id), source(9), now);
        assert!(matches!(answer, Lookup::Found(7)));

        for last in 1..=3 {
            assert!(is_no(state.connect(None, source(last), now + MINUTE)));
        }
        assert_eq!(state.stats().guessing_alarms, 2);
    }

    #[test]
    fn a_full_relay_says_busy_for_good_and_bad_ids_alike() {
        let (mut state, now) = state(|c| c.max_pipes = 1);
        let first = state.park(1, now);
        let second = state.park(2, now);
        assert!(matches!(
            state.connect(Some(first), source(1), now),
            Lookup::Found(1)
        ));
        assert!(is_busy(state.connect(Some(second.clone()), source(2), now)));
        assert!(is_busy(state.connect(None, source(2), now)));
        state.give_back(Use::Pipe(source(1)));
        assert!(matches!(
            state.connect(Some(second), source(2), now),
            Lookup::Found(2)
        ));
    }

    #[test]
    fn every_cap_refuses_at_its_limit_and_takes_again_after_a_return() {
        let from = Use::From(source(1));
        let parked = Use::Parked(source(1));
        let pipe = Use::Pipe(source(1));
        type Change = fn(&mut RelayConfig);
        let cases: [(Use, Change); 6] = [
            (Use::Connection, |c| c.max_connections = 2),
            (from, |c| c.max_connections_per_ip = 2),
            (parked, |c| c.max_parked = 2),
            (parked, |c| c.max_parked_per_ip = 2),
            (pipe, |c| c.max_pipes = 2),
            (pipe, |c| c.max_pipes_per_ip = 2),
        ];
        for (i, (what, change)) in cases.into_iter().enumerate() {
            let (mut state, now) = state(change);
            assert!(state.take(what, now) && state.take(what, now), "case {i}");
            assert!(!state.take(what, now), "case {i}");
            assert_eq!(state.stats().refused, 1);
            state.give_back(what);
            assert!(state.take(what, now), "case {i}");
        }
    }

    #[test]
    fn the_caps_of_one_address_do_not_touch_another() {
        let (mut state, now) = state(|c| c.max_parked_per_ip = 1);
        assert!(state.take(Use::Parked(source(1)), now));
        assert!(!state.take(Use::Parked(source(1)), now));
        assert!(state.take(Use::Parked(source(2)), now));
    }

    #[test]
    fn new_connections_are_limited_per_minute() {
        let (mut state, now) = state(|c| c.connections_per_minute_per_ip = 2);
        let from = Use::From(source(1));
        for _ in 0..2 {
            assert!(state.take(from, now));
            state.give_back(from);
        }
        assert!(!state.take(from, now + MINUTE - SECOND));
        assert!(state.take(from, now + MINUTE));
    }

    fn at(ip: &str) -> Source {
        ip.parse::<IpAddr>().unwrap().into()
    }

    #[test]
    fn an_ipv6_64_is_one_source_and_a_mapped_ipv4_is_ipv4() {
        let same = |a: &str, b: &str| at(a).blocks().next() == at(b).blocks().next();
        assert!(same("2001:db8:1:2::1", "2001:db8:1:2:ffff::9"));
        assert!(!same("2001:db8:1:2::1", "2001:db8:1:3::1"));
        assert!(same("::ffff:192.0.2.1", "192.0.2.1"));
        assert!(!same("192.0.2.1", "192.0.2.2"));
        assert_eq!(at("192.0.2.1").blocks().count(), 1);
    }

    /// A customer with a /48 has 65 536 networks of /64.
    #[test]
    fn a_whole_ipv6_48_has_a_limit_too() {
        type Make = fn(Source) -> Use;
        for make in [Use::From as Make, Use::Parked, Use::Pipe] {
            let (mut state, now) = state(|c| {
                c.max_connections_per_ip = 1;
                c.max_parked_per_ip = 1;
                c.max_pipes_per_ip = 1;
                c.ipv6_site_factor = 3;
            });
            for network in 1..=3 {
                let what = make(at(&format!("2001:db8:1:{network}::1")));
                assert!(state.take(what, now), "network {network}");
                assert!(!state.take(what, now), "one /64 has its own limit");
            }
            let fourth = make(at("2001:db8:1:4::1"));
            assert!(!state.take(fourth, now));
            assert!(state.take(make(at("2001:db8:2:4::1")), now), "another /48");
            state.give_back(make(at("2001:db8:1:1::1")));
            assert!(state.take(fourth, now), "a refusal must not stay counted");
        }
    }

    #[test]
    fn new_connections_and_wrong_ids_count_for_the_48_too() {
        let (mut state, now) = state(|c| {
            c.connections_per_minute_per_ip = 1;
            c.failures_per_ip = 1;
            c.ipv6_site_factor = 2;
        });
        let from = |network: u8| at(&format!("2001:db8:1:{network}::1"));
        for network in 1..=2 {
            assert!(state.take(Use::From(from(network)), now));
            assert!(is_no(state.connect(None, from(network), now)));
        }
        assert!(!state.take(Use::From(from(3)), now));
        assert!(is_busy(state.connect(None, from(3), now)));
        assert!(is_no(state.connect(None, at("2001:db8:2:3::1"), now)));
    }

    #[test]
    fn bytes_above_the_rate_have_to_wait() {
        let (mut state, now) = state(|c| c.bytes_per_second = 1000);
        assert_eq!(state.forward(1000, now), Duration::ZERO);
        assert_eq!(state.forward(500, now), SECOND / 2);
        assert_eq!(state.forward(500, now), SECOND);
        // Two seconds pay for all of it, so a full second may pass at once again.
        assert_eq!(state.forward(1000, now + 2 * SECOND), Duration::ZERO);
        assert_eq!(state.stats().bytes, 3000);
    }

    #[test]
    fn an_address_is_forgotten_when_it_is_gone_and_owes_nothing() {
        let (mut state, now) = state(|_| {});
        let from = Use::From(source(1));
        assert!(state.take(from, now));
        state.sweep(now + 2 * MINUTE);
        assert_eq!(state.sources.len(), 1, "still connected");

        assert!(is_no(state.connect(None, source(1), now + 2 * MINUTE)));
        state.give_back(from);
        state.sweep(now + 4 * MINUTE);
        assert_eq!(state.sources.len(), 1, "a wrong ID is remembered");

        state.sweep(now + 2 * MINUTE + RelayConfig::default().failure_memory);
        assert_eq!(state.sources.len(), 0);
    }
}
