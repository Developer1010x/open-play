//! The listener, and the app's handle on it.

use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openplay_abilities::quick_send::Limits;
use tokio::net::{TcpListener, TcpSocket};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use tracing::info;

use crate::connection;
use crate::spool::sweep_port;
use crate::state::{Arrived, Incoming, Peer, Question, Report, State, Ticket};
use crate::token::Token;

/// Most callers that have not proved the token yet, at one time.
pub(crate) const MAX_UNPROVEN: usize = 4;

/// How long a handshake may take from the first moment to the last.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(5);

/// Callers the system may hold until they are taken in.
const BACKLOG: u32 = 128;

/// How long to wait after the system refused to hand over a connection.
const ACCEPT_RETRY: Duration = Duration::from_millis(200);

/// The two times that only end something. Shorter in the tests.
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    pub(crate) handshake: Duration,
    pub(crate) stall: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            handshake: HANDSHAKE_LIMIT,
            stall: Duration::from_millis(Limits::default().stall_ms),
        }
    }
}

/// What the connections and the window share.
pub(crate) struct Shared<P> {
    state: Mutex<State<P>>,
    /// Asks the window to look again.
    wake: Box<dyn Fn() + Send + Sync>,
    /// The port listened on, which is part of every proof.
    pub(crate) port: u16,
    /// Where the folders of the sends are made.
    pub(crate) root: PathBuf,
    pub(crate) timing: Timing,
}

impl<P: Clone + Send + 'static> Shared<P> {
    fn read<T>(&self, look: impl FnOnce(&State<P>) -> T) -> T {
        look(&self.state.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Changes the state and wakes the window. Quick, and never waits.
    pub(crate) fn change<T>(&self, change: impl FnOnce(&mut State<P>, Instant) -> T) -> T {
        let result = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            change(&mut state, Instant::now())
        };
        (self.wake)();
        result
    }

    /// Counts bytes that came in. Wakes the window now and then, not for each
    /// piece: a client chooses how small those are.
    pub(crate) fn received(&self, ticket: Ticket, bytes: u64) {
        let news = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.received(ticket, bytes, Instant::now())
        };
        if news {
            (self.wake)();
        }
    }

    /// The token to prove, and which one it is in the row of tokens.
    pub(crate) fn token(&self) -> (Token, u64) {
        self.read(|state| (state.token.clone(), state.epoch))
    }
}

/// The endpoint while it is on. Dropping it closes the port, drops every
/// client and withdraws an open question.
///
/// `P` is what the app needs to send to a receiver.
pub struct Endpoint<P: Clone + Send + 'static> {
    shared: Arc<Shared<P>>,
    task: JoinHandle<()>,
}

impl<P: Clone + Send + 'static> Endpoint<P> {
    /// Listens on 127.0.0.1 and `port`, and on nothing else: if the port is
    /// taken this is an error, never another port. `root` is a private folder
    /// for the bytes of the sends; what an earlier run left there is deleted.
    /// `wake` is called, from any thread, when there is something to look at.
    pub fn start(
        runtime: &Handle,
        port: u16,
        token: Token,
        root: PathBuf,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::start_with(runtime, port, token, root, wake, Timing::default())
    }

    pub(crate) fn start_with(
        runtime: &Handle,
        port: u16,
        token: Token,
        root: PathBuf,
        wake: impl Fn() + Send + Sync + 'static,
        timing: Timing,
    ) -> io::Result<Self> {
        let listener = {
            let _inside = runtime.enter();
            listen(port)?
        };
        let port = listener.local_addr()?.port();
        // With the port ours, no other endpoint is using the folders for it.
        sweep_port(&root, port);
        let shared = Arc::new(Shared {
            state: Mutex::new(State::new(token, Instant::now())),
            wake: Box::new(wake),
            port,
            root,
            timing,
        });
        let task = runtime.spawn(accept(listener, Arc::clone(&shared)));
        info!("Quick Send from other programs on this computer is on");
        Ok(Self { shared, task })
    }

    /// Switches it off and waits until the port is free.
    pub async fn stop(mut self) {
        self.task.abort();
        // An error only says that it was aborted.
        let _ = (&mut self.task).await;
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.shared.port
    }

    /// Changes the token. Every client and any open send are dropped.
    pub fn set_token(&self, token: Token) {
        self.shared.change(|state, _| state.set_token(token));
    }

    /// The receivers clients may see. Give the whole list each time; only
    /// receivers found on this network, with names already cleaned.
    pub fn set_peers(&self, peers: Vec<Peer<P>>) {
        // Not `change`: the window calls this itself, on every frame.
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.set_peers(peers, Instant::now());
    }

    /// The send that waits for a person, if there is one.
    pub fn question(&self) -> Option<Question<P>> {
        self.shared.read(State::question)
    }

    /// A person clicked an answer. Call it for nothing else.
    pub fn answer(&self, ticket: Ticket, send: bool) {
        self.shared
            .change(|state, now| state.answer(ticket, send, now));
    }

    /// The allowed send whose bytes are still coming in.
    pub fn incoming(&self) -> Option<Incoming> {
        self.shared.read(State::incoming)
    }

    /// An allowed send with all its bytes, only once.
    pub fn take_arrived(&self) -> Option<Arrived<P>> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.take_arrived()
    }

    /// How to stop the session for this send. Called once, from any thread,
    /// as soon as the client cancels or leaves, or this endpoint is switched
    /// off or gets a new token; at once if that has happened already. Not
    /// called after the app itself reported an end. It must be quick and must
    /// not call this endpoint.
    pub fn stop_with(&self, ticket: Ticket, stop: impl FnOnce() + Send + 'static) {
        self.shared
            .change(|state, _| state.stop_with(ticket, Box::new(stop)));
    }

    /// Whether the client still wants this send. `false` once it cancelled,
    /// left or was dropped, and after the end was reported.
    pub fn is_wanted(&self, ticket: Ticket) -> bool {
        self.shared.read(|state| state.is_wanted(ticket))
    }

    /// Tells the client how its send goes. Anything but progress ends it.
    pub fn report(&self, ticket: Ticket, report: Report) {
        // Not `change`: see `set_peers`.
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.report(ticket, report, Instant::now());
    }
}

impl<P: Clone + Send + 'static> Drop for Endpoint<P> {
    fn drop(&mut self) {
        self.task.abort();
        self.shared.change(|state, _| state.drop_everyone());
        info!("Quick Send from other programs on this computer is off");
    }
}

/// The listener on 127.0.0.1 and `port`, which no other program can share.
/// Called inside the runtime.
fn listen(port: u16) -> io::Result<TcpListener> {
    let socket = TcpSocket::new_v4()?;
    // Here this only lets a port be used again at once after it was closed.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    #[cfg(target_os = "windows")]
    own_the_port(&socket)?;
    socket.bind((Ipv4Addr::LOCALHOST, port).into())?;
    socket.listen(BACKLOG)
}

/// On Windows another program of the same user could otherwise open the same
/// port with `SO_REUSEADDR`, get the callers, and pass the handshake on.
#[cfg(target_os = "windows")]
fn own_the_port(socket: &TcpSocket) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{
        setsockopt, SOCKET, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
    };
    let raw = SOCKET(socket.as_raw_socket() as usize);
    let on = 1i32.to_ne_bytes();
    // SAFETY: `socket` is open for the whole call, and `on` is the four bytes
    // of the BOOL this option takes.
    let result = unsafe { setsockopt(raw, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, Some(&on)) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Takes connections in. The connections live in this task, so ending it ends
/// all of them.
async fn accept<P: Clone + Send + 'static>(listener: TcpListener, shared: Arc<Shared<P>>) {
    let unproven = Arc::new(Semaphore::new(MAX_UNPROVEN));
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                // With no place free the socket is closed right here.
                Ok((stream, _)) => if let Ok(place) = Arc::clone(&unproven).try_acquire_owned() {
                    connections.spawn(connection::run(stream, Arc::clone(&shared), place));
                },
                Err(_) => tokio::time::sleep(ACCEPT_RETRY).await,
            },
            Some(_) = connections.join_next() => {}
        }
    }
}
