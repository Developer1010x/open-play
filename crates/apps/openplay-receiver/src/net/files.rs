//! Quick Send, receiving side: the "may this device send you files?" prompt,
//! the `files` data channel, and one transfer at a time into Downloads.
//!
//! Nothing here lets a sender in. A device reaches this code only after
//! Allow and the code (`gate.rs`), over the session it was approved for. Then
//! there are two more questions, each answered by a person, never by a
//! timeout:
//!
//! 1. "Allow this device to send you files?" for the rest of the cast. Until
//!    the answer is yes, a `files` channel the sender opens is closed.
//! 2. "Accept these files?" for each transfer, with the names and sizes.
//!    Until the answer is yes, nothing is written.
//!
//! A grant belongs to one approved connection and ends with it. It is keyed
//! by the connection, not by the device id the sender states about itself.
//!
//! No file name and no file content is logged here.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use openplay_abilities::clipboard::CLIPBOARD_CHANNEL_LABEL;
use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{
    remove_stale_temps, Channel, FailCode, Flush, IncomingOffer, Limits, Outbox, QuickSend,
    Receiver, ReceiverEvent, BLOCK_FRAME_TYPE, FILES_CHANNEL_LABEL, STALE_TEMP_AGE,
};
use openplay_abilities::{Abilities, Ability, Outcome, PromptId, RequestError, Scope};
use openplay_pipeline::{DataChannelEvent, DataChannelEvents, OpenedChannel};
use openplay_protocol::{AbilityAction, AbilityDenyReason, AbilityMessage};

use super::*;

/// How many file names the prompt lists before "and N more".
const NAMES_SHOWN: usize = 8;

/// How long a finished transfer waits for the sender to close the channel
/// before closing it itself.
const CLOSE_AFTER: Duration = Duration::from_secs(5);

/// The first byte of a frame that holds file bytes (`quick_send/frame.rs`).
const DATA_FRAME: u8 = 0x02;

/// How often a running transfer checks the clock and updates the progress.
const TICK: Duration = Duration::from_millis(200);

/// Questions of one kind a device may take back unanswered in one cast. After
/// that its next request is denied: asking and stopping in turns must not put
/// the question on screen for ever, until someone presses Allow by mistake.
pub(super) const MAX_WITHDRAWN_QUESTIONS: u32 = 3;

/// Numbers every offer of every transfer, so that an Accept or Decline names
/// the offer the person read.
static NEXT_OFFER: AtomicU64 = AtomicU64::new(1);

/// What the window shows about files. Separate from [`Status`], so a cast
/// prompt and a files prompt never overwrite each other.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilesView {
    /// A device asks to be allowed to send files during this cast.
    pub ask: Option<FilesAsk>,
    /// The transfer that is offered, running or just over.
    pub transfer: Option<TransferView>,
}

/// "Allow this device to send you files?"
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesAsk {
    pub connection: ConnectionId,
    pub sender_name: String,
    /// The answer must name this question.
    pub prompt: PromptId,
}

/// The transfer on screen: whose it is and the step it is at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferView {
    pub connection: ConnectionId,
    pub sender_name: String,
    pub stage: TransferStage,
}

/// The step a transfer is at.
#[derive(Clone, PartialEq, Eq)]
pub enum TransferStage {
    /// Waiting for Accept or Decline.
    Offered {
        /// The answer must name this offer.
        offer: u64,
        /// The first few paths and sizes, as they will be saved.
        names: Vec<(String, u64)>,
        count: usize,
        total: u64,
    },
    Receiving {
        written: u64,
        total: u64,
    },
    /// Every file is saved. `folder` is where; nothing is opened.
    Saved {
        count: usize,
        folder: String,
    },
    /// Over without all files, with a sentence for the person.
    Ended {
        text: String,
    },
}

// By hand: the offer holds file names, which stay out of logs.
impl std::fmt::Debug for TransferStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Offered { .. } => "Offered",
            Self::Receiving { .. } => "Receiving",
            Self::Saved { .. } => "Saved",
            Self::Ended { .. } => "Ended",
        })
    }
}

pub type SharedFiles = Arc<Mutex<FilesView>>;

/// The grants and the one-transfer-at-a-time rules. The session loop and the
/// transfer tasks share them.
///
/// Two locks, on purpose. A transfer task holds `transfers` while it writes
/// to disk, which can take seconds when a large file is synced. The session
/// loop never takes that lock: it uses only `abilities`, which nobody holds
/// for longer than one short call. So saving a file cannot make the session
/// loop wait, and with it every cast's Stop, prompts and liveness checks.
pub(super) struct Rules {
    pub(super) abilities: Mutex<Abilities>,
    pub(super) transfers: Mutex<QuickSend>,
}

/// What the session loop tells a running transfer.
#[derive(Debug, Clone, Copy)]
pub(super) enum TransferCommand {
    /// The person answered the offer with this number.
    Decide { offer: u64, allow: bool },
    /// The person pressed Cancel.
    Cancel,
}

/// What the session loop keeps for one approved connection.
#[derive(Default)]
pub(super) struct FilesLink {
    /// Read by the data channel accept rule, on a GStreamer thread.
    pub(super) allowed: Arc<AtomicBool>,
    /// The person said no to files from this device. It is not asked again
    /// in this cast: a device must not be able to put the question back on
    /// screen until someone presses Allow by mistake.
    denied: bool,
    prompt: Option<PromptId>,
    /// Questions the device took back before a person answered.
    withdrawn: u32,
    transfer: Option<mpsc::UnboundedSender<TransferCommand>>,
}

/// Everything the session loop holds for Quick Send.
pub(super) struct FilesHub {
    pub(super) rules: Arc<Rules>,
    pub(super) view: SharedFiles,
    pub(super) links: HashMap<ConnectionId, FilesLink>,
    /// Where files are saved.
    pub(super) folder: PathBuf,
    /// The clock of the transfer rules starts here.
    started: Instant,
}

impl FilesHub {
    pub(super) fn new(paired: PairedStore, folder: PathBuf) -> Self {
        // Not in unit tests: they would sweep the real Downloads folder.
        if !cfg!(test) {
            clean_up_half_files(folder.clone());
        }
        Self {
            rules: Arc::new(Rules {
                abilities: Mutex::new(Abilities::new(paired)),
                transfers: Mutex::new(QuickSend::new(Limits::default())),
            }),
            view: SharedFiles::default(),
            links: HashMap::new(),
            folder,
            started: Instant::now(),
        }
    }
}

/// Removes, off this thread, the half files a run killed mid-transfer left
/// in `folder`. Only OpenPlay's own and only old ones: see
/// `remove_stale_temps`. Logs a count, never a name or a path.
fn clean_up_half_files(folder: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("quick-send-cleanup".into())
        .spawn(move || {
            let removed = remove_stale_temps(&folder, STALE_TEMP_AGE);
            if removed > 0 {
                info!(
                    removed,
                    "Removed half-received files left by an earlier run"
                );
            }
        });
    if let Err(e) = spawned {
        warn!("Could not start the clean-up of half-received files: {e}");
    }
}

/// The name a connection's grant is kept under.
fn grant_key(connection: ConnectionId) -> String {
    connection.to_string()
}

fn answer(reply: &ConnectionHandle, action: AbilityAction) {
    reply.send(SignalingMessage::Ability(AbilityMessage::new(
        FILES_CHANNEL_LABEL,
        action,
    )));
}

fn deny(reply: &ConnectionHandle, reason: AbilityDenyReason) {
    answer(reply, AbilityAction::Deny { reason });
}

fn edit_view(view: &SharedFiles, edit: impl FnOnce(&mut FilesView)) {
    match view.lock() {
        Ok(mut guard) => edit(&mut guard),
        Err(e) => warn!("Files view lock poisoned, dropping update: {e}"),
    }
}

impl SessionLoop {
    /// An ability message from a connection. Only an approved session gets an
    /// answer: a stranger must not learn what this build does.
    pub(super) fn handle_ability(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        ability: AbilityMessage,
    ) {
        let Some(active) = self.active.iter().find(|a| a.connection == connection) else {
            debug!(%connection, "Ignoring an ability message with no approved session");
            return;
        };
        let name = active.display_name.clone();
        // The person let this device in to send files. It gets no question
        // about the clipboard, control, the camera, notices or links on that
        // yes.
        if active.files_only && ability.kind != FILES_CHANNEL_LABEL {
            if let Some(answer) = ability.unsupported_reply() {
                debug!(%connection, kind = %ability.kind, "Ability asked for on a files-only session");
                reply.send(answer);
            }
            return;
        }
        if ability.kind == CLIPBOARD_CHANNEL_LABEL {
            self.handle_clipboard_ability(connection, reply, &name, ability.action);
            return;
        }
        // Touch control, Camera Link, Notice Sync and Pick Up (`abilities.rs`).
        if self.handle_phone_ability(connection, reply, &name, &ability) {
            return;
        }
        if ability.kind != FILES_CHANNEL_LABEL {
            if let Some(answer) = ability.unsupported_reply() {
                debug!(%connection, kind = %ability.kind, "Ability asked for; not supported");
                reply.send(answer);
            }
            return;
        }
        match ability.action {
            AbilityAction::Request => {
                self.files_requested(connection, reply, &name);
            }
            AbilityAction::Stop => {
                info!(%connection, "Sender stopped sending files");
                if let Some(link) = self.files.links.get_mut(&connection) {
                    if link.prompt.is_some() {
                        link.withdrawn += 1;
                        link.denied |= link.withdrawn >= MAX_WITHDRAWN_QUESTIONS;
                    }
                }
                self.stop_files(connection);
            }
            // Only a receiver grants or denies; and an action this build does
            // not know is ignored.
            AbilityAction::Grant | AbilityAction::Deny { .. } | AbilityAction::Unknown => {}
        }
    }

    fn files_requested(&mut self, connection: ConnectionId, reply: &ConnectionHandle, name: &str) {
        if self
            .files
            .links
            .get(&connection)
            .is_some_and(|link| link.denied)
        {
            deny(reply, AbilityDenyReason::Denied);
            return;
        }
        let Ok(mut abilities) = self.files.rules.abilities.lock() else {
            deny(reply, AbilityDenyReason::Other);
            return;
        };
        let asked = abilities
            .request(&grant_key(connection), name, Ability::Files, Scope::Session)
            .map(|prompt| prompt.id());
        drop(abilities);
        match asked {
            Ok(prompt) => {
                info!(%connection, "Sender asks to send files; asking the user");
                self.files.links.entry(connection).or_default().prompt = Some(prompt);
                edit_view(&self.files.view, |view| {
                    view.ask = Some(FilesAsk {
                        connection,
                        sender_name: name.to_string(),
                        prompt,
                    });
                });
            }
            // It asked again after a yes: say yes again, ask nobody.
            Err(RequestError::AlreadyGranted) => answer(reply, AbilityAction::Grant),
            // Another device's question is on screen, or its own, asked twice.
            Err(RequestError::Busy) => {
                let own = self
                    .files
                    .links
                    .get(&connection)
                    .is_some_and(|link| link.prompt.is_some());
                if !own {
                    deny(reply, AbilityDenyReason::Busy);
                }
            }
            Err(_) => deny(reply, AbilityDenyReason::Other),
        }
    }

    /// The person answered "Allow this device to send you files?".
    pub(super) fn handle_files_decision(
        &mut self,
        connection: ConnectionId,
        prompt: PromptId,
        allow: bool,
    ) {
        let open = self
            .files
            .links
            .get_mut(&connection)
            .filter(|link| link.prompt == Some(prompt));
        let Some(link) = open else {
            debug!(%connection, "Files answer for a question that is no longer open");
            return;
        };
        link.prompt = None;
        edit_view(&self.files.view, |view| {
            if view
                .ask
                .as_ref()
                .is_some_and(|a| a.connection == connection)
            {
                view.ask = None;
            }
        });
        let outcome = match self.files.rules.abilities.lock() {
            Ok(mut abilities) => abilities.decide(prompt, allow),
            Err(_) => Outcome::Stale,
        };
        let Some(active) = self.active.iter().find(|a| a.connection == connection) else {
            return;
        };
        match outcome {
            Outcome::Granted(_) => {
                info!(sender = %active.display_name, "User allowed this device to send files");
                if let Some(link) = self.files.links.get(&connection) {
                    link.allowed.store(true, Ordering::SeqCst);
                }
                answer(&active.reply, AbilityAction::Grant);
            }
            Outcome::Denied { .. } => {
                if let Some(link) = self.files.links.get_mut(&connection) {
                    link.denied = true;
                }
                info!(sender = %active.display_name, "User did not allow this device to send files");
                deny(&active.reply, AbilityDenyReason::Denied);
            }
            Outcome::Stale => deny(&active.reply, AbilityDenyReason::Other),
        }
    }

    /// The flag the data channel accept rule of `connection` reads: true only
    /// while a person's yes to "send you files" stands.
    pub(super) fn files_allowed_flag(&mut self, connection: ConnectionId) -> Arc<AtomicBool> {
        Arc::clone(&self.files.links.entry(connection).or_default().allowed)
    }

    /// A data channel the sender opened and the accept rule let through.
    pub(super) fn handle_channel(&mut self, connection: ConnectionId, opened: OpenedChannel) {
        if opened.0.label() == CLIPBOARD_CHANNEL_LABEL {
            self.handle_clipboard_channel(connection, opened);
            return;
        }
        let opened = match self.handle_phone_channel(connection, opened) {
            Ok(()) => return,
            Err(opened) => opened,
        };
        let (channel, events) = opened;
        if channel.label() != FILES_CHANNEL_LABEL {
            // The base channel. Nothing uses it; it only keeps the data
            // section in the offer. Dropping our handle does not close it.
            return;
        }
        let Some(active) = self.active.iter().find(|a| a.connection == connection) else {
            channel.close();
            return;
        };
        let granted =
            self.files.rules.abilities.lock().is_ok_and(|abilities| {
                abilities.is_granted(&grant_key(connection), Ability::Files)
            });
        if !granted {
            // The accept rule already refuses this; checked again here because
            // the grant may have ended while the channel was opening.
            channel.close();
            return;
        }
        let (commands_tx, commands) = mpsc::unbounded_channel();
        // One `files` channel is open at a time per connection, so this
        // replaces only a transfer that is over.
        self.files.links.entry(connection).or_default().transfer = Some(commands_tx);
        let job = Transfer {
            connection,
            sender_name: active.display_name.clone(),
            folder: self.files.folder.clone(),
            rules: Arc::clone(&self.files.rules),
            view: Arc::clone(&self.files.view),
            started: self.files.started,
        };
        let closer = channel.clone();
        tokio::spawn(job.run(channel, events, commands, move || closer.close()));
    }

    /// The person answered an offer, or pressed Cancel.
    pub(super) fn handle_transfer_command(
        &mut self,
        connection: ConnectionId,
        command: TransferCommand,
    ) {
        let sent = self
            .files
            .links
            .get(&connection)
            .and_then(|link| link.transfer.as_ref())
            .is_some_and(|transfer| transfer.send(command).is_ok());
        if !sent {
            debug!(%connection, "Files answer for a transfer that is over");
        }
    }

    /// Stop for this device's files: the grant goes, its question goes, and a
    /// running transfer ends. The cast itself carries on.
    pub(super) fn stop_files(&mut self, connection: ConnectionId) {
        if let Some(link) = self.files.links.get_mut(&connection) {
            link.allowed.store(false, Ordering::SeqCst);
            link.prompt = None;
            // Dropping the command queue ends the transfer task, which then
            // removes its half file and frees the slot.
            link.transfer = None;
        }
        // Only the files grant and a files question. This connection may
        // also share clipboards, and that is not ours to end.
        if let Ok(mut abilities) = self.files.rules.abilities.lock() {
            let key = grant_key(connection);
            abilities.stop(&key, Ability::Files);
            if abilities
                .prompt()
                .is_some_and(|p| p.device_id() == key && p.ability() == Ability::Files)
            {
                abilities.withdraw(&key);
            }
        }
        edit_view(&self.files.view, |view| {
            if view
                .ask
                .as_ref()
                .is_some_and(|a| a.connection == connection)
            {
                view.ask = None;
            }
        });
    }

    /// Stop pressed on this device: the same, and the sender is told.
    pub(super) fn stop_files_and_tell(&mut self, connection: ConnectionId) {
        self.stop_files(connection);
        // The person said stop: the sender may not ask again until a new
        // session, or this would be a prompt that comes straight back.
        if let Some(link) = self.files.links.get_mut(&connection) {
            link.denied = true;
        }
        if let Some(active) = self.active.iter().find(|a| a.connection == connection) {
            answer(&active.reply, AbilityAction::Stop);
        }
    }

    /// The session of `connection` is over.
    pub(super) fn end_files(&mut self, connection: ConnectionId) {
        self.stop_files(connection);
        self.files.links.remove(&connection);
    }
}

/// Where the frames of one `files` channel come from.
pub(super) trait Frames {
    /// The next frame, or `None` once the channel is closed.
    fn next(&mut self) -> impl std::future::Future<Output = Option<Vec<u8>>> + Send;
}

impl Frames for DataChannelEvents {
    async fn next(&mut self) -> Option<Vec<u8>> {
        loop {
            match self.recv().await? {
                DataChannelEvent::Message(frame) => return Some(frame),
                DataChannelEvent::Closed => return None,
                DataChannelEvent::Open | DataChannelEvent::Error(_) => {}
            }
        }
    }
}

/// One transfer on one `files` channel, from the first offer frame until the
/// channel is closed.
pub(super) struct Transfer {
    pub(super) connection: ConnectionId,
    pub(super) sender_name: String,
    pub(super) folder: PathBuf,
    pub(super) rules: Arc<Rules>,
    pub(super) view: SharedFiles,
    pub(super) started: Instant,
}

impl Transfer {
    fn now(&self) -> Millis {
        Millis(self.started.elapsed().as_millis() as u64)
    }

    /// Puts this transfer on screen. Never over another device's transfer
    /// that is waiting for an answer or running: what the person is looking
    /// at must not change under them, and its Accept must stay reachable.
    pub(super) fn show(&self, stage: TransferStage) {
        edit_view(&self.view, |view| {
            let taken_by_another = view.transfer.as_ref().is_some_and(|t| {
                t.connection != self.connection
                    && matches!(
                        t.stage,
                        TransferStage::Offered { .. } | TransferStage::Receiving { .. }
                    )
            });
            if taken_by_another {
                return;
            }
            view.transfer = Some(TransferView {
                connection: self.connection,
                sender_name: self.sender_name.clone(),
                stage,
            });
        });
    }

    /// Removes this transfer's page if it never got past the offer. A result
    /// (saved, or why not) stays until the person dismisses it.
    fn clear_offer(&self) {
        edit_view(&self.view, |view| {
            if view.transfer.as_ref().is_some_and(|t| {
                t.connection == self.connection
                    && matches!(
                        t.stage,
                        TransferStage::Offered { .. } | TransferStage::Receiving { .. }
                    )
            }) {
                view.transfer = None;
            }
        });
    }

    fn show_offer(&self, id: u64, offer: IncomingOffer) {
        let count = offer.files.len();
        let total = offer.total_bytes;
        let mut names = offer.files;
        names.truncate(NAMES_SHOWN);
        self.show(TransferStage::Offered {
            offer: id,
            names,
            count,
            total,
        });
    }

    /// Runs the transfer. `close` closes the channel.
    pub(super) async fn run<C, F>(
        self,
        channel: C,
        mut frames: F,
        mut commands: mpsc::UnboundedReceiver<TransferCommand>,
        close: impl Fn(),
    ) where
        C: Channel,
        F: Frames,
    {
        // The folder must exist before the first file; a transfer that cannot
        // have one fails at its first file with "disk", and says so.
        if let Err(e) = std::fs::create_dir_all(&self.folder) {
            warn!("Could not create the folder for received files: {e}");
        }
        let key = grant_key(self.connection);
        let mut receiver = Receiver::new(&self.folder, &key, &self.sender_name);
        // A copy of the grants, renewed whenever the engine reads them.
        let mut grants = Abilities::new(PairedStore::new(PathBuf::new()));
        self.refresh(&mut grants);
        let mut outbox = Outbox::new();
        let mut total = 0u64;
        // The number of the offer on screen. No answer matches 0.
        let mut offered = 0u64;
        let mut over_since: Option<Instant> = None;
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            // Whether this end, and not the sender, is ending the transfer now.
            let mut ended_here = false;
            let event = tokio::select! {
                frame = frames.next() => match frame {
                    // The transfer is over and the sender is about to close
                    // the channel. A frame that crossed with our last answer
                    // (its Cancel against our Decline) is dropped, not
                    // answered with a close of our own: two closes that
                    // cross can leave the channel half closed.
                    Some(_) if receiver.is_over() => None,
                    Some(frame) => {
                        let now = self.now();
                        // Writing to disk: let the other tasks of the runtime
                        // carry on meanwhile.
                        tokio::task::block_in_place(|| {
                            // The grants are read when a control frame comes
                            // (an offer is checked against them). File bytes
                            // never need them.
                            if !matches!(
                                frame.first(),
                                Some(&DATA_FRAME | &BLOCK_FRAME_TYPE)
                            ) {
                                self.refresh(&mut grants);
                            }
                            self.with_transfers(|transfers| {
                                receiver.on_frame(transfers, &grants, &frame, now)
                            })
                        })
                    }
                    None => {
                        self.end(&mut receiver, "The connection closed before all files arrived.");
                        return;
                    }
                },
                command = commands.recv() => match command {
                    // An answer to an offer this channel is not showing.
                    Some(TransferCommand::Decide { offer, .. }) if offer != offered => None,
                    Some(TransferCommand::Decide { allow, .. }) => {
                        let now = self.now();
                        // Accept counts only if the grant still stands now.
                        self.refresh(&mut grants);
                        let event = self.with_transfers(|transfers| {
                            receiver.decide(transfers, &grants, allow, now)
                        });
                        if allow && !receiver.is_over() {
                            info!(
                                compression_agreed = receiver.compression_agreed(),
                                "The files were accepted"
                            );
                            self.show(TransferStage::Receiving { written: 0, total });
                        } else if !allow {
                            info!("{}", Unfinished::DeclinedHere.words());
                            ended_here = true;
                        }
                        event
                    }
                    // Cancel on a transfer that is already over changes nothing.
                    Some(TransferCommand::Cancel) if receiver.is_over() => None,
                    Some(TransferCommand::Cancel) => {
                        info!("{}", Unfinished::CancelledHere.words());
                        ended_here = true;
                        self.with_transfers(|transfers| receiver.cancel(transfers));
                        Some(ReceiverEvent::Cancelled)
                    }
                    // Stop for this device, or its session ended.
                    None => {
                        self.end(&mut receiver, "Stopped before all files arrived.");
                        close();
                        return;
                    }
                },
                _ = tick.tick() => {
                    if over_since.is_some_and(|since| since.elapsed() >= CLOSE_AFTER) {
                        close();
                        return;
                    }
                    let now = self.now();
                    self.with_transfers(|transfers| receiver.tick(transfers, now))
                }
            };

            match event {
                None | Some(ReceiverEvent::Nothing) | Some(ReceiverEvent::FileSaved { .. }) => {
                    if !receiver.is_over() && receiver.written() > 0 {
                        self.show(TransferStage::Receiving {
                            written: receiver.written(),
                            total,
                        });
                    }
                }
                Some(ReceiverEvent::Offer(offer)) => {
                    total = offer.total_bytes;
                    offered = NEXT_OFFER.fetch_add(1, Ordering::Relaxed);
                    self.show_offer(offered, offer);
                }
                Some(ReceiverEvent::Done { files }) => {
                    info!(files, "Files received and saved");
                    self.show(TransferStage::Saved {
                        count: files,
                        folder: self.folder.display().to_string(),
                    });
                }
                Some(ReceiverEvent::Cancelled) => {
                    // Declined here, or cancelled on either device.
                    if !ended_here {
                        info!("{}", Unfinished::CancelledBySender.words());
                    }
                    if receiver.written() > 0 {
                        self.show(TransferStage::Ended {
                            text: "Cancelled. Files that had fully arrived are kept.".into(),
                        });
                    } else {
                        self.clear_offer();
                    }
                }
                Some(ReceiverEvent::Failed(code)) => {
                    info!(?code, "A file transfer failed");
                    self.show(TransferStage::Ended {
                        text: failure_text(code).to_string(),
                    });
                }
                Some(ReceiverEvent::CloseChannel) => {
                    info!("The sender broke the file transfer rules; closing the channel");
                    self.clear_offer();
                    close();
                    return;
                }
            }

            if outbox.flush_receiver(&mut receiver, &channel) == Flush::Closed {
                self.end(
                    &mut receiver,
                    "The connection closed before all files arrived.",
                );
                return;
            }
            if receiver.is_over() && outbox.is_empty() && over_since.is_none() {
                // The sender closes the channel when it has read the last
                // answer. If it does not, the tick above does.
                over_since = Some(Instant::now());
            }
        }
    }

    /// Runs `f` with the transfer rules. This is the lock held while a file
    /// is written; see [`Rules`]. `None` if the lock is poisoned: then
    /// nothing is decided and nothing is written.
    fn with_transfers<T>(&self, f: impl FnOnce(&mut QuickSend) -> T) -> Option<T> {
        match self.rules.transfers.lock() {
            Ok(mut transfers) => Some(f(&mut transfers)),
            Err(e) => {
                warn!("Files rules lock poisoned: {e}");
                None
            }
        }
    }

    /// Copies the grants as they are now into `grants`, holding their lock
    /// only for the copy. With a poisoned lock the grants become empty, so
    /// nothing new is accepted.
    fn refresh(&self, grants: &mut Abilities) {
        *grants = match self.rules.abilities.lock() {
            Ok(abilities) => abilities.clone(),
            Err(e) => {
                warn!("Files grants lock poisoned: {e}");
                Abilities::new(PairedStore::new(PathBuf::new()))
            }
        };
    }

    /// The channel is gone or the transfer was stopped: remove the half file,
    /// free the slot, and say so if a transfer was really running.
    fn end(&self, receiver: &mut Receiver, text: &str) {
        let was_running = !receiver.is_over();
        let had_bytes = receiver.written() > 0;
        if was_running {
            // `text` is a fixed sentence of this file: no file name.
            info!(why = text, had_bytes, "{}", Unfinished::Interrupted.words());
        }
        self.with_transfers(|transfers| receiver.end(transfers));
        if was_running && had_bytes {
            self.show(TransferStage::Ended { text: text.into() });
        } else {
            self.clear_offer();
        }
    }
}

/// A transfer that did not finish, for the log. A failed one is logged with
/// its code where it fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unfinished {
    /// The person here said no to the offered files.
    DeclinedHere,
    /// The person here pressed Cancel while files were arriving or offered.
    CancelledHere,
    /// The sender withdrew its files.
    CancelledBySender,
    /// The connection closed or the session was stopped before the end.
    Interrupted,
}

impl Unfinished {
    /// The log line. It never holds a file name or anything from a file.
    pub(super) fn words(self) -> &'static str {
        match self {
            Self::DeclinedHere => "The offered files were declined here",
            Self::CancelledHere => "The file transfer was cancelled here",
            Self::CancelledBySender => "The sender cancelled the file transfer",
            Self::Interrupted => "The file transfer was interrupted before all files arrived",
        }
    }
}

/// The sentence shown for a failed transfer. No file name in it.
fn failure_text(code: FailCode) -> &'static str {
    match code {
        FailCode::Offer => {
            "The files were refused: too many, too large, or a name that is not allowed."
        }
        FailCode::Busy => "Another transfer is running. Try again when it is over.",
        FailCode::Overrun | FailCode::Short | FailCode::BadChecksum => {
            "A file did not arrive as announced, so it was not kept."
        }
        FailCode::BadCompressedBlock => {
            "A compressed file could not be unpacked, so it was not kept."
        }
        FailCode::Stalled => "The sender went quiet, so the transfer was stopped.",
        FailCode::Disk => {
            "A file could not be saved in Downloads. The disk may be full, or it may be \
             a kind of disk (such as a USB stick) that OpenPlay cannot save to safely."
        }
        FailCode::Protocol | FailCode::Other => "The transfer was stopped because of an error.",
    }
}
