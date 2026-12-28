//! Who may cast: OpenPlay's Allow screen, then a code, for Apple devices.
//!
//! The app implements [`Admission`] (its Allow prompt, its code display, its
//! list of remembered devices). This crate never decides on its own that a
//! device may cast:
//!
//! - every cast asks [`Admission::ask`] first, remembered device or not;
//! - a new device then has to type the 4-digit code shown after Allow (the
//!   field an iPhone shows takes four digits), one guess per Allow;
//! - a remembered device proves it holds the key it paired with
//!   (pair-verify) before it is asked about;
//! - only one device at a time: a second gets 409 while a prompt, a code or a
//!   cast is up;
//! - there is no timeout that accepts. Dropping the reply is Deny.
//!
//! A new device's prompt and code belong to the **device**, not to the
//! connection that asked. A real Apple device asks for a code
//! (`/pair-pin-start`) and closes that connection a few milliseconds later;
//! it sends what the person typed on a new one (seen with a real device on
//! 25 December 2026: prompt up, connection closed 5 ms later). So the attempt
//! stays while the person decides and reads the code, and the next connection
//! from the same address takes it over. It still ends on Deny, on a wrong
//! code, when the device asks again, or after [`ATTEMPT_LIFE`] unanswered or
//! unused: a timer here only ever takes a prompt down.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::Rng;
use tokio::sync::oneshot;

/// What the Allow prompt is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// Which request this is: pass it back to `show_code` and `clear`, and
    /// a `clear` for another ticket must leave this prompt up.
    pub ticket: u64,
    /// The address the request came from.
    pub peer: String,
    /// The name stored for a remembered device; `None` for a new one (an
    /// iPhone sends its name only later, in SETUP).
    pub remembered_name: Option<String>,
}

/// The app's side of the gate. Called from the server's tasks, so keep each
/// call quick (post to the UI thread).
pub trait Admission: Send + Sync + 'static {
    /// Show Allow and Deny. Send `true` on Allow. Dropping `reply` is Deny;
    /// never answer on a timer.
    fn ask(&self, ask: Ask, reply: oneshot::Sender<bool>);
    /// Show the code (new devices, after Allow) for request `ticket`.
    fn show_code(&self, ticket: u64, code: &str);
    /// Take down the prompt or code of request `ticket` (the attempt ended or
    /// the cast started). Leave anything shown for another ticket.
    fn clear(&self, ticket: u64);
    /// The stored name if this Ed25519 key paired with the code before.
    fn remembered(&self, device_key: &[u8; 32]) -> Option<String>;
    /// A device paired with the code and started a cast: remember its key.
    fn remember(&self, device_key: &[u8; 32], name: &str);
    /// The cast of request `ticket` started (video may follow) or ended.
    /// `cast_ended` names the ticket, so it ends only that device's cast.
    fn cast_started(&self, ticket: u64, name: &str);
    fn cast_ended(&self, ticket: u64);
}

/// How long a key that has just paired with the code may skip a second
/// Allow at pair-verify (an iPhone verifies straight after pairing).
const FRESH_PAIRING: Duration = Duration::from_secs(30);

/// How long a prompt or code waits for the device to come back with the code
/// before it is taken down.
pub const ATTEMPT_LIFE: Duration = Duration::from_secs(120);

/// A new device between asking for a code and typing it.
struct Attempt {
    /// The connection that asked: the ticket of its prompt and code.
    ticket: u64,
    /// Told apart from an earlier attempt with the same ticket.
    serial: u64,
    /// The address that asked: only it may go on.
    peer: String,
    /// Shown after Allow.
    code: Option<String>,
    /// The connection carrying the attempt; `None` once the asking
    /// connection has closed and none has taken it over.
    holder: Option<u64>,
}

#[derive(Default)]
struct State {
    /// The connection holding the prompt, the code or the cast. While an
    /// attempt waits with no connection, the (closed) one that asked.
    owner: Option<u64>,
    attempt: Option<Attempt>,
    serials: u64,
    /// A key that has just paired, when, and on which connection.
    fresh: Option<([u8; 32], Instant, u64)>,
}

/// Shared by all connections of one server.
#[derive(Clone)]
pub struct Gate {
    admission: Arc<dyn Admission>,
    state: Arc<Mutex<State>>,
}

impl Gate {
    pub fn new(admission: Arc<dyn Admission>) -> Self {
        Self {
            admission,
            state: Arc::default(),
        }
    }

    pub fn admission(&self) -> &dyn Admission {
        &*self.admission
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // A panic while holding this lock leaves plain data; carry on.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Take the gate for `conn`; false if another connection holds it.
    pub fn claim(&self, conn: u64) -> bool {
        let mut s = self.lock();
        match s.owner {
            Some(o) if o != conn => false,
            _ => {
                s.owner = Some(conn);
                true
            }
        }
    }

    /// Some connection holds the gate: a prompt, a code, a pairing on its
    /// way to SETUP, or a cast.
    pub fn held(&self) -> bool {
        self.lock().owner.is_some()
    }

    /// Whether `conn` is the connection that holds the gate.
    pub fn owns(&self, conn: u64) -> bool {
        self.lock().owner == Some(conn)
    }

    /// Nobody else holds the gate (a check only; claim after proof).
    pub fn free_for(&self, conn: u64) -> bool {
        let o = self.lock().owner;
        o.is_none() || o == Some(conn)
    }

    /// `conn` is done (attempt failed, cast over, connection closed). Takes
    /// down anything it showed, and its fresh pairing is used up. Another
    /// connection's prompt is untouched: the clear runs under the lock, so
    /// no other connection can have claimed the gate and raised a prompt in
    /// between, and it names this connection's ticket.
    pub fn release(&self, conn: u64) {
        let mut s = self.lock();
        if matches!(s.fresh, Some((_, _, c)) if c == conn) {
            s.fresh = None;
        }
        if matches!(&s.attempt, Some(a) if a.holder == Some(conn)) {
            self.end_attempt(&mut s);
        } else if s.owner == Some(conn) {
            s.owner = None;
            self.admission.clear(conn);
        }
    }

    /// Take the attempt's prompt or code down and free the gate. Called with
    /// the lock held, like the clear in [`Gate::release`].
    fn end_attempt(&self, s: &mut State) {
        if let Some(a) = s.attempt.take() {
            if s.owner == Some(a.ticket) || (a.holder.is_some() && s.owner == a.holder) {
                s.owner = None;
            }
            self.admission.clear(a.ticket);
        }
    }

    /// `conn` closed. As [`Gate::release`], except that an attempt it asked
    /// for stays, waiting for the device's next connection: Apple devices
    /// close the asking connection at once.
    pub fn conn_closed(&self, conn: u64) {
        {
            let mut s = self.lock();
            if matches!(&s.attempt, Some(a) if a.ticket == conn && a.holder.is_none_or(|h| h == conn))
            {
                // It asked and has not been taken over: the attempt waits.
                // (Also reached a second time, from `Conn`'s drop.)
                if matches!(s.fresh, Some((_, _, c)) if c == conn) {
                    s.fresh = None;
                }
                if let Some(a) = s.attempt.as_mut() {
                    a.holder = None;
                }
                return;
            }
        }
        self.release(conn);
    }

    /// A new device on `conn` asks for a code. False: another device holds
    /// the gate. An attempt of the same address that no connection carries
    /// (the person cancelled on the device and tried again) is replaced.
    /// Returns the attempt's serial for [`Gate::attempt_decided`].
    pub(crate) fn begin_attempt(&self, conn: u64, peer: &str) -> Option<u64> {
        let mut s = self.lock();
        let own_parked = matches!(&s.attempt, Some(a) if a.holder.is_none() && a.peer == peer);
        if matches!(s.owner, Some(o) if o != conn) && !own_parked {
            return None;
        }
        if let Some(old) = s.attempt.take() {
            if old.ticket != conn {
                self.admission.clear(old.ticket);
            }
        }
        s.serials += 1;
        let serial = s.serials;
        s.owner = Some(conn);
        s.attempt = Some(Attempt {
            ticket: conn,
            serial,
            peer: peer.to_string(),
            code: None,
            holder: Some(conn),
        });
        Some(serial)
    }

    /// The serial of the attempt `ticket` asked for, while it awaits Allow.
    pub fn attempt_undecided(&self, ticket: u64) -> Option<u64> {
        match &self.lock().attempt {
            Some(a) if a.ticket == ticket && a.code.is_none() => Some(a.serial),
            _ => None,
        }
    }

    /// The person answered the prompt of attempt `ticket`/`serial`. On Allow
    /// the code is made and shown; on Deny the attempt is over. False if
    /// that attempt is gone or was answered already: an answer never
    /// applies to another attempt.
    pub fn attempt_decided(&self, ticket: u64, serial: u64, allowed: bool) -> bool {
        let mut s = self.lock();
        match s.attempt.as_mut() {
            Some(a) if a.ticket == ticket && a.serial == serial && a.code.is_none() => {
                if allowed {
                    let code = format!("{:04}", rand::rngs::OsRng.gen_range(0..10_000u32));
                    self.admission.show_code(ticket, &code);
                    a.code = Some(code);
                } else {
                    self.end_attempt(&mut s);
                }
                true
            }
            _ => false,
        }
    }

    /// The code `conn` (from address `peer`) has to match, if it may try:
    /// Allow was given, and `conn` is the connection that asked or the first
    /// one from the same address after that one closed. It then carries the
    /// attempt and holds the gate.
    pub(crate) fn attempt_code(&self, conn: u64, peer: &str) -> Option<String> {
        let mut s = self.lock();
        let a = s.attempt.as_mut()?;
        let code = a.code.clone()?;
        match a.holder {
            Some(h) if h == conn => {}
            None if a.peer == peer => a.holder = Some(conn),
            _ => return None,
        }
        s.owner = Some(conn);
        Some(code)
    }

    /// `conn` paired with the code: the code leaves the screen, the gate
    /// stays with `conn`.
    pub(crate) fn finish_attempt(&self, conn: u64) {
        let mut s = self.lock();
        if matches!(&s.attempt, Some(a) if a.holder == Some(conn)) {
            if let Some(a) = s.attempt.take() {
                self.admission.clear(a.ticket);
            }
        }
    }

    /// [`ATTEMPT_LIFE`] passed: if no connection carries attempt
    /// `ticket`/`serial`, it is over.
    pub fn expire_attempt(&self, ticket: u64, serial: u64) {
        let mut s = self.lock();
        if matches!(&s.attempt, Some(a) if a.ticket == ticket && a.serial == serial && a.holder.is_none())
        {
            self.end_attempt(&mut s);
        }
    }

    /// Hand the gate from one connection to another (pairing on one,
    /// verifying on the next). Anything `from` still shows (it may have asked
    /// again with `/pair-pin-start`) comes down: once `from` no longer owns
    /// the gate, its own `release` would never clear it.
    fn transfer(&self, from: u64, to: u64) -> bool {
        let mut s = self.lock();
        match s.owner {
            None => {
                s.owner = Some(to);
                true
            }
            Some(o) if o == to => true,
            Some(o) if o == from => {
                s.owner = Some(to);
                // Under the lock, as in `release`: names `from`'s ticket only.
                // An attempt `from` asked for or carried goes with it.
                match s.attempt.take() {
                    Some(a) if a.ticket == from || a.holder == Some(from) => {
                        self.admission.clear(a.ticket);
                        if a.ticket != from {
                            self.admission.clear(from);
                        }
                    }
                    other => {
                        s.attempt = other;
                        self.admission.clear(from);
                    }
                }
                true
            }
            Some(_) => false,
        }
    }

    pub(crate) fn note_fresh(&self, key: [u8; 32], conn: u64) {
        self.lock().fresh = Some((key, Instant::now(), conn));
    }

    /// Use up `conn`'s fresh pairing without moving anything (the device
    /// verified on the connection it paired on).
    pub(crate) fn use_up_fresh(&self, conn: u64) {
        let mut s = self.lock();
        if matches!(s.fresh, Some((_, _, c)) if c == conn) {
            s.fresh = None;
        }
    }

    /// `key` paired with the code within [`FRESH_PAIRING`] (a check only).
    pub(crate) fn is_fresh(&self, key: &[u8; 32]) -> bool {
        matches!(self.lock().fresh, Some((k, t, _)) if &k == key && t.elapsed() < FRESH_PAIRING)
    }

    /// The key has just paired with the code (within [`FRESH_PAIRING`]):
    /// take it, once, and the gate with it. Call only after pair-verify has
    /// proved the key: the key itself travels in clear.
    pub(crate) fn take_fresh(&self, key: &[u8; 32], conn: u64) -> bool {
        let mut s = self.lock();
        let Some((k, t, from)) = s.fresh else {
            return false;
        };
        if &k != key || t.elapsed() >= FRESH_PAIRING {
            return false;
        }
        s.fresh = None;
        drop(s);
        // Only from the connection that paired, or a free gate: never from
        // another device that claimed it meanwhile.
        self.transfer(from, conn)
    }
}
