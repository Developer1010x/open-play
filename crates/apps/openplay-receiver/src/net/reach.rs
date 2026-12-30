//! Reach, the receiver's side: wait at a relay for a sender on another network.
//!
//! EXPERIMENTAL, off at every start. While it is on, this receiver holds one place at
//! the relay the user named, and shows the ID of that place. A sender which brings the
//! ID becomes one more connection of the signaling server, and from there on nothing
//! is different: Allow, then the code (`gate.rs`).
//!
//! An ID works for one sender. The next one is asked for only when that sender was let
//! in or is gone, and after a refusal we wait longer each time. The cooldown in
//! `gate.rs` cannot do this: each relayed sender has an address of its own. A relay can
//! hand out our ID to whom it likes, so without the wait it could keep the prompt on
//! the screen, and senders on this network would get `Busy`.
//!
//! The ID is never logged.

use super::*;

use openplay_reach::{ReachClient, ReachError, ReachId, RelayAddress, RelayStream};
use openplay_signaling::StreamFeed;
use std::io;
use std::pin::Pin;
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// How long a relayed sender may try to reach us directly. A little longer than the
/// sender's own limit, so that normally the sender ends it and says why.
pub(super) const DIRECT_LIMIT: Duration = Duration::from_secs(40);

/// Shown when the video found no direct way. The relay does not carry it.
pub(crate) const NO_DIRECT: &str =
    "Could not connect directly to the other computer, and the relay does not carry video. \
     Put both computers on the same VPN (such as Tailscale) and cast to this one by its \
     VPN address.";

/// Whether a failure is about the connection, as `WebRtcPeer` words it. The same event
/// also reports a broken encoder or decoder, where advice about a VPN is wrong.
pub(crate) fn no_way_found(reason: &str) -> bool {
    reason.starts_with("Peer connection")
}

/// What the user typed, checked.
#[derive(Debug, Clone)]
pub struct ReachSettings {
    relay: RelayAddress,
    stun: Option<String>,
}

impl ReachSettings {
    /// `relay` is needed. `stun` may be empty: then no STUN server is contacted.
    pub fn parse(relay: &str, stun: &str) -> Result<Self, String> {
        if relay.trim().is_empty() {
            return Err("Type the address of the relay".to_string());
        }
        Ok(Self {
            relay: relay.parse().map_err(|e: ReachError| e.to_string())?,
            stun: openplay_common::stun_uri(stun).map_err(|e| format!("STUN server {e}"))?,
        })
    }
}

/// What the window shows about Reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReachView {
    Off,
    /// Asking the relay for an ID.
    Connecting,
    /// Give this ID to the person who wants to cast.
    Ready {
        id: ReachId,
        until: Instant,
    },
    /// The ID was used, and that sender is not let in yet.
    Used,
    /// The next ID comes at `until`.
    Pause {
        why: String,
        until: Instant,
    },
    /// No more room on the screen.
    Full,
}

/// What the session loop and the Reach task tell each other.
#[derive(Default)]
pub(super) struct ReachShared(Mutex<SharedState>);

#[derive(Default)]
struct SharedState {
    /// Reach is on. While it is off, nothing from the relay gets a prompt.
    on: bool,
    stun: Option<String>,
    /// Casts on screen which came through a relay.
    casts: Vec<ConnectionId>,
}

pub(super) type SharedReach = Arc<ReachShared>;

impl ReachShared {
    fn lock(&self) -> std::sync::MutexGuard<'_, SharedState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The STUN server for one session. A cast on the local network never gets one:
    /// it would tell a third party that a cast is going on.
    pub(super) fn stun_for(&self, via_relay: bool) -> Option<String> {
        via_relay.then(|| self.lock().stun.clone()).flatten()
    }

    pub(super) fn is_on(&self) -> bool {
        self.lock().on
    }

    /// The STUN server goes with Reach: it is used only while Reach is on.
    pub(super) fn set_on(&self, on: bool, stun: Option<String>) {
        let mut state = self.lock();
        state.on = on;
        state.stun = stun.filter(|_| on);
    }

    pub(super) fn set_casts(&self, casts: Vec<ConnectionId>) {
        self.lock().casts = casts;
    }

    fn casts(&self) -> Vec<ConnectionId> {
        self.lock().casts.clone()
    }
}

/// The waits between two IDs.
#[derive(Debug, Clone, Copy)]
struct Timing {
    /// After a sender which was let in.
    after_cast: Duration,
    /// After the first refusal or fault. It doubles with each further one.
    first: Duration,
    max: Duration,
    /// How long to wait for the answer to a prompt before taking the next sender.
    settle: Duration,
    /// How often to look if a sender was let in, or a place got free.
    poll: Duration,
}

const TIMING: Timing = Timing {
    after_cast: Duration::from_secs(2),
    first: Duration::from_secs(10),
    max: Duration::from_secs(120),
    settle: Duration::from_secs(120),
    poll: Duration::from_millis(250),
};

/// Refusals and faults in a row.
#[derive(Debug, Default)]
struct Backoff(u32);

impl Backoff {
    fn next(&mut self, timing: &Timing) -> Duration {
        let delay = timing.first.saturating_mul(1 << self.0.min(10));
        self.0 = self.0.saturating_add(1);
        delay.min(timing.max)
    }

    fn reset(&mut self) {
        self.0 = 0;
    }
}

type SharedView = Arc<Mutex<ReachView>>;

/// Reach while it is on. Dropping it gives up the place at the relay.
struct Running {
    task: JoinHandle<()>,
    view: SharedView,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The switch.
pub(super) struct ReachControl {
    feed: StreamFeed,
    shared: SharedReach,
    max_screens: u32,
    tiles: SharedTiles,
    timing: Timing,
    running: Mutex<Option<Running>>,
}

impl ReachControl {
    pub(super) fn new(feed: StreamFeed, max_screens: u32, tiles: SharedTiles) -> Self {
        Self {
            feed,
            shared: SharedReach::default(),
            max_screens,
            tiles,
            timing: TIMING,
            running: Mutex::new(None),
        }
    }

    pub(super) fn shared(&self) -> SharedReach {
        Arc::clone(&self.shared)
    }

    fn running(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn turn_on(&self, runtime: &tokio::runtime::Handle, settings: ReachSettings) {
        info!("Reach on");
        self.shared.set_on(true, settings.stun);
        // A view of its own for each run, so a stopped task cannot write over it.
        let view = SharedView::new(Mutex::new(ReachView::Connecting));
        let place = Place {
            feed: self.feed.clone(),
            shared: Arc::clone(&self.shared),
            max_screens: self.max_screens as usize,
            tiles: Arc::clone(&self.tiles),
            timing: self.timing,
            view: Arc::clone(&view),
        };
        let task = runtime.spawn(place.keep(settings.relay));
        *self.running() = Some(Running { task, view });
    }

    pub(super) fn turn_off(&self) {
        self.shared.set_on(false, None);
        if self.running().take().is_some() {
            info!("Reach off");
        }
    }

    pub(super) fn view(&self) -> ReachView {
        self.running().as_ref().map_or(ReachView::Off, |running| {
            let view = running.view.lock().unwrap_or_else(|e| e.into_inner());
            view.clone()
        })
    }

    /// Shows `view` with nothing behind it.
    #[cfg(any(test, feature = "probe"))]
    pub(super) fn show_for_test(&self, runtime: &tokio::runtime::Handle, view: ReachView) {
        let task = runtime.spawn(async {});
        let view = SharedView::new(Mutex::new(view));
        *self.running() = Some(Running { task, view });
    }

    pub(super) fn has_cast(&self) -> bool {
        !self.shared.casts().is_empty()
    }
}

/// The task behind [`ReachControl`]: holds one place at the relay, again and again.
struct Place {
    feed: StreamFeed,
    shared: SharedReach,
    max_screens: usize,
    tiles: SharedTiles,
    timing: Timing,
    view: SharedView,
}

impl Place {
    fn show(&self, view: ReachView) {
        *self.view.lock().unwrap_or_else(|e| e.into_inner()) = view;
    }

    async fn pause(&self, why: impl Into<String>, delay: Duration) {
        self.show(ReachView::Pause {
            why: why.into(),
            until: Instant::now() + delay,
        });
        sleep(delay).await;
    }

    fn is_full(&self) -> bool {
        self.tiles
            .lock()
            .is_ok_and(|tiles| tiles.len() >= self.max_screens)
    }

    /// Runs till it is aborted, or the signaling server is gone.
    async fn keep(self, relay: RelayAddress) {
        let mut backoff = Backoff::default();
        loop {
            // An ID nobody can use would only cost its sender a try.
            while self.is_full() {
                self.show(ReachView::Full);
                sleep(self.timing.poll).await;
            }
            self.show(ReachView::Connecting);
            let started = Instant::now();
            match self.wait_for_sender(&relay).await {
                Ok(pipe) => {
                    self.show(ReachView::Used);
                    let before = self.shared.casts();
                    let (pipe, gone) = watch_end(pipe);
                    if self.feed.offer(pipe).is_err() {
                        warn!("The signaling server is gone, so Reach cannot go on");
                        self.show(ReachView::Off);
                        return;
                    }
                    if self.let_in(&before, gone).await {
                        backoff.reset();
                        self.pause("A sender came in", self.timing.after_cast).await;
                    } else {
                        let delay = backoff.next(&self.timing);
                        self.pause("The last request was not accepted", delay).await;
                    }
                }
                // Nobody came, which is normal. Not so if the relay says it at once.
                Err(ReachError::Expired) if started.elapsed() >= self.timing.first => {
                    backoff.reset();
                }
                Err(e) => {
                    warn!("Reach: {e}");
                    let delay = backoff.next(&self.timing);
                    self.pause(e.to_string(), delay).await;
                }
            }
        }
    }

    /// Parks, shows the ID and waits till somebody brings it.
    async fn wait_for_sender(&self, relay: &RelayAddress) -> Result<RelayStream, ReachError> {
        // Reads the computer's trusted certificates, from disk.
        let relay = relay.clone();
        let client = tokio::task::spawn_blocking(move || ReachClient::new(relay))
            .await
            .map_err(|_| ReachError::Closed)??;
        let parked = client.park().await?;
        // Bounded by `park`, but it comes from the relay, so add it with care.
        let ttl = parked.ttl();
        let until = Instant::now()
            .checked_add(ttl)
            .ok_or(ReachError::Protocol)?;
        self.show(ReachView::Ready {
            id: parked.id().clone(),
            until,
        });
        // The relay ends it at the TTL. Do not show a dead ID if it forgets to.
        const LATE: Duration = Duration::from_secs(5);
        timeout(ttl.saturating_add(LATE), parked.paired())
            .await
            .unwrap_or(Err(ReachError::Expired))
    }

    /// Waits for what becomes of the sender just handed over. `true` if it is on
    /// screen, `false` if it was refused or left, or the question is still open after
    /// a long time.
    async fn let_in(&self, before: &[ConnectionId], mut gone: oneshot::Receiver<()>) -> bool {
        let new_cast = || self.shared.casts().iter().any(|id| !before.contains(id));
        let waiting = async {
            loop {
                if new_cast() {
                    return true;
                }
                tokio::select! {
                    _ = &mut gone => return new_cast(),
                    () = sleep(self.timing.poll) => {}
                }
            }
        };
        timeout(self.timing.settle, waiting).await.unwrap_or(false)
    }
}

/// A pipe which tells when the signaling server is done with it.
struct Watched {
    pipe: RelayStream,
    _dropped: oneshot::Sender<()>,
}

fn watch_end(pipe: RelayStream) -> (Watched, oneshot::Receiver<()>) {
    let (_dropped, gone) = oneshot::channel();
    (Watched { pipe, _dropped }, gone)
}

impl AsyncRead for Watched {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_read(cx, buf)
    }
}

impl AsyncWrite for Watched {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.pipe).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests;
