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

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

#[derive(Default)]
struct State {
    /// The connection holding the prompt, the code or the cast.
    owner: Option<u64>,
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
        if s.owner == Some(conn) {
            s.owner = None;
            self.admission.clear(conn);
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
                self.admission.clear(from);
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
