//! Quick Send, sending side: files the user picked go to the receiver of a
//! live OpenPlay cast.
//!
//! The order is the receiver's, not ours: ask for the `files` ability on
//! signaling, and only after its user allowed it open the `files` data
//! channel; then offer the files there, and send only after its user
//! accepted that offer. One set of files at a time per cast.
//!
//! The work is driven from the session loop: [`FileSender::step`] every time
//! round, [`FileSender::next`] as one arm of its `select!`, and
//! [`FileSender::on_ability`] for the receiver's answers.
//!
//! No file name and no file content is logged here.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openplay_abilities::quick_send::{
    BadName, FailCode, Flush, Limits, NameError, NameProblem, Outbox, PackedBlock, PlanError,
    SendPlan, Sender, SenderEvent, FILES_CHANNEL_LABEL,
};
use openplay_pipeline::{DataChannel, DataChannelEvent, DataChannelEvents};
use openplay_protocol::{AbilityAction, AbilityDenyReason, AbilityMessage, SignalingMessage};
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinHandle};
use tracing::{info, warn};

use crate::control::{CastControl, FileSend};

/// How soon to look again while frames wait for a busy channel.
const BUSY_RETRY: Duration = Duration::from_millis(10);

/// How soon to look again otherwise: for a new request, or Cancel.
const IDLE_RETRY: Duration = Duration::from_millis(250);

/// How long to keep trying to open a `files` channel while the label of the
/// last one is not free yet, here or at the receiver. The receiver's end can
/// hold it for up to 7 s after a transfer (5 s waiting for our close, then
/// the 2 s grace of `data_channel.rs`).
const LABEL_WAIT: Duration = Duration::from_secs(8);

/// How long the receiver's close is waited for after it stopped files.
const ENDING_WAIT: Duration = Duration::from_secs(3);

/// How long a new `files` channel may take to open.
const OPEN_WAIT: Duration = Duration::from_secs(15);

enum Stage {
    Idle,
    /// Listing and hashing the files, off this thread. Setting `stop` ends
    /// the reading: aborting a blocking task does not stop it once it runs.
    Planning {
        task: JoinHandle<Result<SendPlan, PlanError>>,
        /// Held only to be dropped: see [`StopOnDrop`].
        _stop: StopOnDrop,
    },
    /// The receiver's user has been asked to allow files from this device.
    /// Also, once allowed, waiting for the label of the last `files` channel
    /// to come free: closing a channel takes a moment.
    AwaitingGrant(SendPlan),
    /// The `files` channel is being opened.
    Opening {
        plan: SendPlan,
        channel: DataChannel,
        events: DataChannelEvents,
        since: Instant,
    },
    Running {
        sender: Sender,
        outbox: Outbox,
        channel: DataChannel,
        events: DataChannelEvents,
        files: usize,
        busy: bool,
        /// The block being compressed, one at a time. Dropped with the
        /// stage, so a result never reaches another transfer.
        job: Option<JoinHandle<PackedBlock>>,
    },
    /// The receiver stopped files and is closing the channel. Only one end
    /// may start a close: two closes that cross can leave the channel half
    /// closed for good, and then no new `files` channel gets through. So
    /// here we wait for the receiver's close, and close ourselves only if it
    /// does not come.
    Ending {
        channel: DataChannel,
        events: DataChannelEvents,
        since: Instant,
    },
}

/// Tells a reading of the files to stop when it is dropped, so that the
/// stage ending on any path, not only through `close`, stops a running hash.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// What [`FileSender::next`] woke up for.
pub(super) enum FileEvent {
    Planned(Result<SendPlan, PlanError>),
    Channel(Option<DataChannelEvent>),
    Compressed(Result<PackedBlock, JoinError>),
}

/// Waits for the compression job, if there is one.
async fn compressed(job: &mut Option<JoinHandle<PackedBlock>>) -> Result<PackedBlock, JoinError> {
    let Some(task) = job else {
        return std::future::pending().await;
    };
    let done = task.await;
    *job = None;
    done
}

/// The sending side of Quick Send for one session.
pub(super) struct FileSender {
    stage: Stage,
    /// The receiver's user allowed files from this device, for this session.
    granted: bool,
    /// Both ends carry data channels and the base channel was made.
    can_carry: bool,
    /// Since when the label of the last channel is being waited for.
    label_wait: Option<Instant>,
}

impl FileSender {
    pub(super) fn new(can_carry: bool, control: &CastControl) -> Self {
        control.set_files_possible(can_carry);
        Self {
            stage: Stage::Idle,
            granted: false,
            can_carry,
            label_wait: None,
        }
    }

    /// How long the session loop may sleep before calling [`Self::step`].
    pub(super) fn retry_after(&self) -> Duration {
        match &self.stage {
            Stage::Running { busy: true, .. } => BUSY_RETRY,
            _ => IDLE_RETRY,
        }
    }

    /// Waits for the next thing that concerns the transfer. Never finishes
    /// while there is nothing to wait for.
    pub(super) async fn next(&mut self) -> FileEvent {
        match &mut self.stage {
            Stage::Planning { task, .. } => {
                let planned = task.await.unwrap_or(Err(PlanError::Empty));
                FileEvent::Planned(planned)
            }
            Stage::Running { events, job, .. } => tokio::select! {
                event = events.recv() => FileEvent::Channel(event),
                done = compressed(job) => FileEvent::Compressed(done),
            },
            Stage::Opening { events, .. } | Stage::Ending { events, .. } => {
                FileEvent::Channel(events.recv().await)
            }
            Stage::Idle | Stage::AwaitingGrant(_) => std::future::pending().await,
        }
    }

    /// Takes a new request from the window, acts on Cancel, and sends what
    /// can be sent now. Call it every time round the session loop.
    pub(super) fn step(
        &mut self,
        control: &CastControl,
        outgoing: &mpsc::Sender<SignalingMessage>,
        webrtcbin: &gstreamer::Element,
    ) {
        if control.take_files_cancel() {
            // Also a choice the cast has not taken yet.
            control.take_file_request();
            self.cancel(control, outgoing);
        }
        self.give_up_if_not_opening(control);
        self.close_if_the_receiver_did_not();
        if matches!(self.stage, Stage::Idle) {
            if let Some(paths) = control.take_file_request() {
                self.start(paths, control);
            }
        }
        // A plan that was waiting only for the grant can go on once it is here.
        if self.granted {
            if let Stage::AwaitingGrant(_) = self.stage {
                self.open_channel(control, webrtcbin);
            }
        }
        self.pump(control);
    }

    fn start(&mut self, paths: Vec<PathBuf>, control: &CastControl) {
        if !self.can_carry {
            control.set_file_send(FileSend::NotSent(
                "This receiver cannot take files in this cast.".into(),
            ));
            return;
        }
        info!(chosen = paths.len(), "Preparing files to send");
        control.set_file_send(FileSend::Preparing);
        // Reads every file once to hash it: not on this thread. Checked
        // against the receiver's default limits before a byte is read.
        let stop = Arc::new(AtomicBool::new(false));
        let reading = Arc::clone(&stop);
        let task = tokio::task::spawn_blocking(move || {
            SendPlan::from_paths_with(&paths, &Limits::default(), &reading)
        });
        self.stage = Stage::Planning {
            task,
            _stop: StopOnDrop(stop),
        };
    }

    /// One event from [`Self::next`].
    pub(super) fn on_event(
        &mut self,
        event: FileEvent,
        control: &CastControl,
        outgoing: &mpsc::Sender<SignalingMessage>,
        webrtcbin: &gstreamer::Element,
    ) {
        match event {
            FileEvent::Compressed(Ok(block)) => {
                if let Stage::Running { sender, .. } = &mut self.stage {
                    sender.block_ready(block);
                    self.pump(control);
                }
            }
            FileEvent::Compressed(Err(_)) => {
                self.finish(
                    control,
                    "Compressing the files failed. Nothing more was sent.",
                );
            }
            FileEvent::Planned(Ok(plan)) => {
                if self.granted {
                    self.stage = Stage::AwaitingGrant(plan);
                    self.open_channel(control, webrtcbin);
                    return;
                }
                let request = SignalingMessage::Ability(AbilityMessage::new(
                    FILES_CHANNEL_LABEL,
                    AbilityAction::Request,
                ));
                // Never wait on signaling here; see the ability arm of the
                // session loop for why.
                if outgoing.try_send(request).is_err() {
                    self.finish(control, "Could not reach the receiver. Try again.");
                    return;
                }
                control.set_file_send(FileSend::AskingReceiver);
                self.stage = Stage::AwaitingGrant(plan);
            }
            FileEvent::Planned(Err(error)) => {
                // The text may name a file, so the log gets the error's own
                // words, which never do.
                info!(why = %error, "Files not sent");
                self.end_quietly(control, &plan_error_text(&error));
            }
            FileEvent::Channel(Some(DataChannelEvent::Open)) => self.channel_opened(control),
            FileEvent::Channel(Some(DataChannelEvent::Message(frame))) => {
                self.on_frame(&frame, control);
            }
            FileEvent::Channel(Some(DataChannelEvent::Error(_))) => {}
            // The close we were waiting for. What to show was set already.
            FileEvent::Channel(Some(DataChannelEvent::Closed) | None)
                if matches!(self.stage, Stage::Ending { .. }) =>
            {
                self.stage = Stage::Idle;
            }
            // The receiver closed a channel that had not opened yet. It does
            // that while it still holds the label of the last `files` channel
            // (its end can take some seconds longer to finish closing than
            // ours). Try again for a while before calling it a failure.
            FileEvent::Channel(Some(DataChannelEvent::Closed) | None)
                if self.granted
                    && matches!(self.stage, Stage::Opening { .. })
                    && self.label_wait.get_or_insert_with(Instant::now).elapsed() < LABEL_WAIT =>
            {
                if let Stage::Opening { plan, .. } = std::mem::replace(&mut self.stage, Stage::Idle)
                {
                    tracing::debug!("The receiver closed the new files channel; trying again");
                    self.stage = Stage::AwaitingGrant(plan);
                }
            }
            FileEvent::Channel(Some(DataChannelEvent::Closed) | None) => {
                self.finish(
                    control,
                    "The connection for files closed before all were sent.",
                );
            }
        }
    }

    /// The receiver's answer to our request, or its Stop.
    pub(super) fn on_ability(&mut self, action: &AbilityAction, control: &CastControl) {
        match action {
            AbilityAction::Grant => {
                // Counted only if we asked: a grant nobody requested is ignored.
                if matches!(self.stage, Stage::AwaitingGrant(_)) {
                    info!("The receiver allowed files from this device");
                    self.granted = true;
                }
            }
            AbilityAction::Deny { reason } => {
                if matches!(self.stage, Stage::AwaitingGrant(_)) && !self.granted {
                    self.finish(control, deny_text(*reason));
                }
            }
            AbilityAction::Stop => {
                info!("The receiver stopped files from this device");
                self.granted = false;
                let text = "The receiver stopped files from this device.";
                match std::mem::replace(&mut self.stage, Stage::Idle) {
                    Stage::Idle => {}
                    // The receiver closes this channel; see `Stage::Ending`.
                    Stage::Opening {
                        channel, events, ..
                    }
                    | Stage::Running {
                        channel, events, ..
                    } => {
                        self.stage = Stage::Ending {
                            channel,
                            events,
                            since: Instant::now(),
                        };
                        control.set_file_send(FileSend::NotSent(text.to_string()));
                    }
                    ending @ Stage::Ending { .. } => self.stage = ending,
                    other => {
                        self.stage = other;
                        self.finish(control, text);
                    }
                }
            }
            // We never grant: files go one way in this version.
            AbilityAction::Request | AbilityAction::Unknown => {}
        }
    }

    /// Whether `action` is one this module answers or acts on.
    pub(super) fn handles(kind: &str, action: &AbilityAction) -> bool {
        kind == FILES_CHANNEL_LABEL && !matches!(action, AbilityAction::Request)
    }

    fn open_channel(&mut self, control: &CastControl, webrtcbin: &gstreamer::Element) {
        let Stage::AwaitingGrant(plan) = std::mem::replace(&mut self.stage, Stage::Idle) else {
            return;
        };
        match openplay_pipeline::create_data_channel(webrtcbin, FILES_CHANNEL_LABEL) {
            Ok((channel, events)) => {
                self.stage = Stage::Opening {
                    plan,
                    channel,
                    events,
                    since: Instant::now(),
                };
            }
            // The last `files` channel has not finished closing (about 200 ms
            // after a transfer). Try again on the next rounds, for a while.
            Err(e) if self.label_wait.get_or_insert_with(Instant::now).elapsed() < LABEL_WAIT => {
                tracing::debug!(%e, "The files channel cannot be opened yet; trying again");
                self.stage = Stage::AwaitingGrant(plan);
            }
            Err(e) => {
                warn!(%e, "Could not open the files channel");
                self.label_wait = None;
                self.finish(
                    control,
                    "Could not open a connection for files. Stop and start again.",
                );
            }
        }
    }

    /// The receiver said stop and its close has not come: close our end.
    fn close_if_the_receiver_did_not(&mut self) {
        if let Stage::Ending { since, .. } = &self.stage {
            if since.elapsed() >= ENDING_WAIT {
                warn!("The receiver did not close the files channel; closing it here");
                self.close();
            }
        }
    }

    /// A channel that does not open is not waited for without end.
    fn give_up_if_not_opening(&mut self, control: &CastControl) {
        if let Stage::Opening { since, .. } = &self.stage {
            if since.elapsed() >= OPEN_WAIT {
                warn!("The files channel did not open in time");
                self.finish(control, "The connection for files did not open. Try again.");
            }
        }
    }

    fn channel_opened(&mut self, control: &CastControl) {
        match std::mem::replace(&mut self.stage, Stage::Idle) {
            Stage::Opening {
                plan,
                channel,
                events,
                ..
            } => {
                let files = plan.file_count();
                self.label_wait = None;
                let compression_offered = control.compresses_files();
                info!(
                    files,
                    compression_offered, "The files channel is open; offering the files"
                );
                control.set_file_send(FileSend::WaitingForAccept);
                let sender = if compression_offered {
                    Sender::compressing(plan)
                } else {
                    Sender::new(plan)
                };
                self.stage = Stage::Running {
                    sender,
                    outbox: Outbox::new(),
                    channel,
                    events,
                    files,
                    busy: false,
                    job: None,
                };
                self.pump(control);
            }
            other => self.stage = other,
        }
    }

    fn on_frame(&mut self, frame: &[u8], control: &CastControl) {
        let Stage::Running { sender, files, .. } = &mut self.stage else {
            return;
        };
        let files = *files;
        match sender.on_frame(frame) {
            SenderEvent::Nothing => {}
            SenderEvent::Accepted => {
                info!(
                    files,
                    compression_agreed = sender.compression_agreed(),
                    "The receiver accepted the files"
                );
                let (sent, total) = sender.progress();
                control.set_file_send(FileSend::Sending { sent, total });
            }
            SenderEvent::Done => {
                info!(files, "Files sent");
                self.close();
                control.set_file_send(FileSend::Sent { files });
            }
            SenderEvent::Declined => {
                self.finish(control, "The files were declined on the receiver.")
            }
            SenderEvent::Cancelled => self.finish(control, "Cancelled on the receiver."),
            SenderEvent::Failed(code) => self.finish(control, failure_text(code)),
            SenderEvent::CloseChannel => {
                self.finish(
                    control,
                    "The receiver answered in a way that is not understood.",
                );
            }
        }
    }

    /// Sends what the transfer has to send now, and updates the progress.
    fn pump(&mut self, control: &CastControl) {
        let Stage::Running {
            sender,
            outbox,
            channel,
            busy,
            job,
            ..
        } = &mut self.stage
        else {
            return;
        };
        let flushed = outbox.pump_sender(sender, channel);
        // Compression is CPU work: never on the task that pumps the channel.
        if job.is_none() {
            *job = sender
                .take_block()
                .map(|block| tokio::task::spawn_blocking(move || block.compress()));
        }
        *busy = matches!(flushed, Ok(Flush::Busy));
        let (sent, total) = sender.progress();
        match flushed {
            Ok(Flush::Sent | Flush::Busy) => {
                if matches!(control.file_send(), FileSend::Sending { .. }) {
                    control.set_file_send(FileSend::Sending { sent, total });
                }
            }
            Ok(Flush::Closed) => {
                self.finish(
                    control,
                    "The connection for files closed before all were sent.",
                );
            }
            Err(_) => {
                // The cancel frame has been handed over or waits in the
                // outbox; either way the receiver also sees the channel close.
                self.finish(
                    control,
                    "A file changed while it was being sent, so sending stopped.",
                );
            }
        }
    }

    /// Cancel pressed here.
    fn cancel(&mut self, control: &CastControl, outgoing: &mpsc::Sender<SignalingMessage>) {
        // The last transfer is already over on the receiver's word and its
        // channel is left for the receiver to close. What can still be
        // cancelled is a new choice of files made in the meantime.
        if matches!(self.stage, Stage::Ending { .. }) {
            if control.file_send().is_active() {
                control.set_file_send(FileSend::NotSent("Cancelled.".to_string()));
            }
            return;
        }
        // The receiver's user may still be looking at "Allow this device to
        // send you files?" for the request we are giving up. Withdraw it, or
        // the question stays up, and an Allow would grant a send nobody wants.
        if matches!(self.stage, Stage::AwaitingGrant(_)) && !self.granted {
            let withdraw = SignalingMessage::Ability(AbilityMessage::new(
                FILES_CHANNEL_LABEL,
                AbilityAction::Stop,
            ));
            // Never wait on signaling; the receiver's prompt also goes when
            // the cast ends.
            let _ = outgoing.try_send(withdraw);
        }
        if let Stage::Running {
            sender,
            outbox,
            channel,
            ..
        } = &mut self.stage
        {
            sender.cancel();
            // Best effort: the receiver cleans up on the close as well.
            let _ = outbox.pump_sender(sender, channel);
        }
        if !matches!(self.stage, Stage::Idle) || control.file_send().is_active() {
            self.finish(control, "Cancelled.");
        }
    }

    /// Ends the current transfer, if any, and shows `text`.
    fn finish(&mut self, control: &CastControl, text: &str) {
        // `text` is one of the fixed sentences of this file: no file name.
        info!(why = text, "Files not sent");
        self.end_quietly(control, text);
    }

    /// [`Self::finish`] without the log line, for a text with a file name.
    fn end_quietly(&mut self, control: &CastControl, text: &str) {
        self.label_wait = None;
        self.close();
        control.set_file_send(FileSend::NotSent(text.to_string()));
    }

    fn close(&mut self) {
        match std::mem::replace(&mut self.stage, Stage::Idle) {
            Stage::Opening { channel, .. }
            | Stage::Running { channel, .. }
            | Stage::Ending { channel, .. } => channel.close(),
            // Dropping `stop` here stops the reading as well.
            Stage::Planning { task, .. } => task.abort(),
            Stage::Idle | Stage::AwaitingGrant(_) => {}
        }
    }

    /// The session is over: nothing more can be sent on it.
    pub(super) fn session_ended(&mut self, control: &CastControl) {
        // The window may show a transfer the cast never took: the status is
        // set when files are chosen, before this loop sees them.
        let ending = matches!(self.stage, Stage::Ending { .. });
        if ending && !control.file_send().is_active() {
            // What happened to that transfer is on screen already.
            self.close();
        } else if !matches!(self.stage, Stage::Idle) || control.file_send().is_active() {
            self.finish(control, "The connection ended before all files were sent.");
        }
        control.set_files_possible(false);
    }
}

/// Whether the files queued for a files-only session can be sent at all, as
/// far as their listing tells, or a sentence saying why not. Asked before the
/// receiver is: nobody should press Allow for files that will not come.
///
/// The sentence may name a file, so it is for the person and never for the
/// log: what is logged here is the error's own text, which names nothing.
pub(super) async fn check_queued(control: &CastControl) -> Result<(), String> {
    let refused = |error: PlanError| {
        info!(why = %error, "Quick Send did not start");
        plan_error_text(&error)
    };
    let Some(paths) = control.queued_files() else {
        return Err(refused(PlanError::Empty));
    };
    let stop = Arc::new(AtomicBool::new(false));
    // A large folder on a slow disk can take a while; Stop ends the listing.
    let listing = Arc::clone(&stop);
    let _stop = StopOnDrop(stop);
    let mut task =
        tokio::task::spawn_blocking(move || SendPlan::check(&paths, &Limits::default(), &listing));
    loop {
        match tokio::time::timeout(IDLE_RETRY, &mut task).await {
            Ok(Ok(checked)) => return checked.map_err(refused),
            Ok(Err(_)) => return Err("The files could not be read.".to_string()),
            Err(_) if control.is_stopped() => return Err(refused(PlanError::Cancelled)),
            Err(_) => {}
        }
    }
}

/// The sentence for files that cannot be sent. One bad name stops them all,
/// so that sentence names the file, says why, and says that nothing went.
fn plan_error_text(error: &PlanError) -> String {
    let fixed = match error {
        PlanError::Empty => "There is no file to send in what was chosen.",
        PlanError::OnlySkipped => {
            "There is no file to send in what was chosen (links and special files are skipped)."
        }
        PlanError::BadName(bad) => {
            return format!(
                "{} has a name that cannot be sent: {}. Nothing was sent. Rename it and try again.",
                shown_name(&bad.name),
                name_problem_text(bad),
            )
        }
        PlanError::TooDeep => "The folder has too many folders inside each other.",
        PlanError::TooMany => "Too many files to send at once.",
        PlanError::TooBig => "The files are too large to send at once.",
        PlanError::PathTooLong => "A file is inside folders whose names are too long together.",
        PlanError::Cancelled => "Cancelled.",
        PlanError::Io(_) => "A file could not be read.",
    };
    fixed.to_string()
}

/// Most characters of a file name shown in a sentence.
const SHOWN_NAME_CHARS: usize = 60;

/// A file name for a sentence: in quotes, cut if long, and with `?` for
/// every character that draws nothing or changes how the text around it is
/// drawn (a line break, a direction mark).
fn shown_name(name: &str) -> String {
    let mut shown: String = name
        .chars()
        .take(SHOWN_NAME_CHARS)
        .map(|c| match c {
            c if openplay_protocol::is_hidden_or_misleading(c) => '?',
            c => c,
        })
        .collect();
    if name.chars().count() > SHOWN_NAME_CHARS {
        shown.push_str("...");
    }
    format!("\"{shown}\"")
}

/// What is wrong with the name, one short reason for each rule of
/// `sanitize_file_name` and of the listing.
fn name_problem_text(bad: &BadName) -> String {
    let name = bad.name.as_str();
    let fixed = match bad.problem {
        NameProblem::NotText => "it has letters that are not proper text",
        NameProblem::Ends if name.starts_with(' ') => "it starts with a space",
        NameProblem::Ends if name.ends_with('.') => "it ends with a dot",
        NameProblem::Ends => "it ends with a space",
        NameProblem::Rule(NameError::Empty) => "it is only spaces or dots",
        NameProblem::Rule(NameError::TooLong) => "it is too long",
        NameProblem::Rule(NameError::PathLike) if name.contains('\\') => {
            "it has a backslash (\\) in it"
        }
        NameProblem::Rule(NameError::PathLike) if name.contains(':') => "it has ':' in it",
        NameProblem::Rule(NameError::PathLike) if name.contains('/') => "it has '/' in it",
        NameProblem::Rule(NameError::PathLike) => "it is only dots",
        NameProblem::Rule(NameError::HiddenCharacter) if name.contains(['\n', '\r']) => {
            "it has a line break in it"
        }
        NameProblem::Rule(NameError::HiddenCharacter) => {
            "it has a character in it that cannot be seen"
        }
        NameProblem::Rule(NameError::BadCharacter) => {
            return match name.chars().find(|c| "<>\"|?*".contains(*c)) {
                Some(c) => format!("it has '{c}' in it, which Windows does not allow"),
                None => "it starts with '.openplay-', which OpenPlay keeps for itself".to_string(),
            }
        }
        NameProblem::Rule(NameError::Reserved) => {
            "Windows keeps this name for itself (like CON or NUL)"
        }
    };
    fixed.to_string()
}

fn deny_text(reason: AbilityDenyReason) -> &'static str {
    match reason {
        AbilityDenyReason::Denied => "Sending files was not allowed on the receiver.",
        AbilityDenyReason::Busy => "The receiver is busy with another question. Try again.",
        AbilityDenyReason::Unsupported => "This receiver cannot take files.",
        AbilityDenyReason::Other => "The receiver did not allow files.",
    }
}

fn failure_text(code: FailCode) -> &'static str {
    match code {
        FailCode::Offer => {
            "The receiver refused the files: too many, too large, or a name it does not allow."
        }
        FailCode::Busy => "The receiver is busy with another transfer. Try again.",
        FailCode::Overrun | FailCode::Short | FailCode::BadChecksum => {
            "A file did not arrive as it was sent, so the receiver did not keep it."
        }
        FailCode::Stalled => "The receiver stopped waiting for the files.",
        FailCode::Disk => "The receiver could not save a file. Its disk may be full.",
        FailCode::BadCompressedBlock => "The receiver could not unpack a file.",
        FailCode::Protocol | FailCode::Other => {
            "The receiver stopped the transfer because of an error."
        }
    }
}

#[cfg(test)]
mod tests {
    //! The sending glue against a real data channel: two `webrtcbin`s in one
    //! process (as in `openplay-pipeline/tests/quick_send_loopback.rs`), with
    //! this module on the sending end and the receiving engine of
    //! `openplay-abilities` on the other. The test plays the receiver's two
    //! people: it answers the ability request and accepts the offer.

    use super::*;
    use gstreamer as gst;
    use gstreamer::prelude::*;
    use openplay_abilities::input::Millis;
    use openplay_abilities::quick_send::{
        Control, Frame, Limits, QuickSend, Receiver, ReceiverEvent,
    };
    use openplay_abilities::{Abilities, Ability, Scope};
    use openplay_crypto::pairing::PairedStore;
    use openplay_pipeline::{
        accept_data_channels, create_data_channel, OpenedChannel, ReceiverPipeline, Role, SdpKind,
        SoundSenderPipeline, WebRtcEvent, WebRtcPeer, BASE_CHANNEL_LABEL,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use tokio::time::timeout;

    const DEADLINE: Duration = Duration::from_secs(60);

    struct Cast {
        sender: SoundSenderPipeline,
        receiver: ReceiverPipeline,
        /// The receiver's accept rule: `files` only once this is set.
        files_allowed: Arc<AtomicBool>,
        incoming: mpsc::UnboundedReceiver<OpenedChannel>,
        _peers: (WebRtcPeer, WebRtcPeer),
        _base: Vec<OpenedChannel>,
    }

    async fn connect() -> Cast {
        gst::init().expect("GStreamer init");
        for element in ["nicesrc", "sctpenc", "sctpdec"] {
            assert!(
                gst::ElementFactory::find(element).is_some(),
                "the `{element}` GStreamer element is missing"
            );
        }
        let receiver = ReceiverPipeline::new().expect("receiver pipeline");
        let files_allowed = Arc::new(AtomicBool::new(false));
        let allowed = Arc::clone(&files_allowed);
        let (incoming_tx, mut incoming) = mpsc::unbounded_channel::<OpenedChannel>();
        accept_data_channels(
            receiver.webrtcbin(),
            move |label| {
                label == BASE_CHANNEL_LABEL
                    || (label == FILES_CHANNEL_LABEL && allowed.load(Ordering::SeqCst))
            },
            incoming_tx,
        );
        let (rx_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
        let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_tx);

        let tone = gst::ElementFactory::make("audiotestsrc")
            .property("is-live", true)
            .property("volume", 0.0f64)
            .build()
            .expect("audiotestsrc");
        let sender = SoundSenderPipeline::new(tone).expect("sound sender");
        let (tx_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
        let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_tx);
        sender
            .webrtcbin()
            .set_state(gst::State::Ready)
            .expect("webrtcbin to READY");
        let (base, mut base_events) =
            create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL).expect("base channel");
        receiver.start().expect("start receiver");
        sender.start().expect("start sender");

        let negotiate = async {
            loop {
                tokio::select! {
                    Some(event) = tx_events.recv() => match event {
                        WebRtcEvent::LocalDescription { sdp, .. } => receiver_peer
                            .set_remote_description(SdpKind::Offer, &sdp)
                            .expect("offer accepted"),
                        WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                            receiver_peer.add_ice_candidate(sdp_mline_index, &candidate);
                        }
                        WebRtcEvent::Failed(reason) => panic!("sender failed: {reason}"),
                        _ => {}
                    },
                    Some(event) = rx_events.recv() => match event {
                        WebRtcEvent::LocalDescription { sdp, .. } => sender_peer
                            .set_remote_description(SdpKind::Answer, &sdp)
                            .expect("answer accepted"),
                        WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                            sender_peer.add_ice_candidate(sdp_mline_index, &candidate);
                        }
                        WebRtcEvent::Failed(reason) => panic!("receiver failed: {reason}"),
                        _ => {}
                    },
                    Some(event) = base_events.recv() => {
                        assert_eq!(event, DataChannelEvent::Open);
                        break;
                    }
                }
            }
        };
        timeout(DEADLINE, negotiate).await.expect("never connected");
        let receiver_base = timeout(DEADLINE, incoming.recv())
            .await
            .expect("no base channel at the receiver")
            .expect("incoming ended");
        Cast {
            sender,
            receiver,
            files_allowed,
            incoming,
            _peers: (sender_peer, receiver_peer),
            _base: vec![(base, base_events), receiver_base],
        }
    }

    /// A `webrtcbin` with no peer, able to make a channel that never opens.
    fn webrtcbin_ready() -> gst::Element {
        let webrtcbin = gst::ElementFactory::make("webrtcbin")
            .build()
            .expect("webrtcbin");
        webrtcbin
            .set_state(gst::State::Ready)
            .expect("webrtcbin to READY");
        webrtcbin
    }

    fn files_to_send() -> (tempfile::TempDir, Vec<PathBuf>, Vec<u8>) {
        files_holding((0..1_500_000u32).map(|i| (i % 249) as u8).collect())
    }

    /// A small file and a folder with one large file of these bytes.
    fn files_holding(big: Vec<u8>) -> (tempfile::TempDir, Vec<PathBuf>, Vec<u8>) {
        let source = tempfile::tempdir().unwrap();
        let folder = source.path().join("Trip");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("big.bin"), &big).unwrap();
        std::fs::write(source.path().join("note.txt"), b"hello").unwrap();
        let paths = vec![source.path().join("note.txt"), folder];
        (source, paths, big)
    }

    /// Drives the sending side as the session loop does, until `done`.
    async fn drive(
        files: &mut FileSender,
        control: &CastControl,
        outgoing: &mpsc::Sender<SignalingMessage>,
        webrtcbin: &gst::Element,
        mut side: impl FnMut(&mut FileSender) -> bool,
    ) {
        let run = async {
            loop {
                files.step(control, outgoing, webrtcbin);
                if side(files) {
                    return;
                }
                let look_again = files.retry_after().min(Duration::from_millis(5));
                tokio::select! {
                    event = files.next() => files.on_event(event, control, outgoing, webrtcbin),
                    _ = tokio::time::sleep(look_again) => {}
                }
            }
        };
        timeout(DEADLINE, run)
            .await
            .unwrap_or_else(|_| panic!("timed out at {:?}", control.file_send()));
    }

    /// Waits for the receiver's end of a `files` channel to finish closing.
    /// The next channel must wait for it, not only for ours: our `webrtcbin`
    /// gives it the same SCTP stream id, and a receiver still closing its old
    /// channel on that id feeds the new one into the old one and never reports
    /// it (GStreamer 1.28, `_on_sctpdec_pad_added`). In use a person chooses
    /// the next files, which takes far longer; the test does it at once.
    async fn closed_at_the_receiver(events: &mut DataChannelEvents) {
        let closing = async {
            while !matches!(events.recv().await, Some(DataChannelEvent::Closed) | None) {}
        };
        timeout(DEADLINE, closing)
            .await
            .expect("the receiver's end of `files` never closed");
    }

    /// The same road with "Compress files while sending" on. With
    /// `cancel_mid_block`, Cancel is pressed while a block is being
    /// compressed. Returns how many `0x03` frames reached the receiver.
    async fn send_compressed(cancel_mid_block: bool) -> usize {
        let (_source, paths, big) = files_to_send();
        send_these_compressed(paths, big, cancel_mid_block).await.0
    }

    /// Returns how many `0x03` frames reached the receiver, and how many
    /// bytes all the frames it got held.
    async fn send_these_compressed(
        paths: Vec<PathBuf>,
        big: Vec<u8>,
        cancel_mid_block: bool,
    ) -> (usize, usize) {
        let mut cast = connect().await;
        let control = CastControl::new(None);
        control.set_compress_files(true);
        let (outgoing, _signaling) = mpsc::channel::<SignalingMessage>(8);
        let mut files = FileSender::new(true, &control);
        control.send_files(paths);
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |_| control.file_send() == FileSend::AskingReceiver,
        )
        .await;
        cast.files_allowed.store(true, Ordering::SeqCst);
        files.on_ability(&AbilityAction::Grant, &control);

        let downloads = tempfile::tempdir().unwrap();
        let mut abilities =
            Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
        let prompt = abilities
            .request("dev", "Laptop", Ability::Files, Scope::Session)
            .unwrap()
            .id();
        abilities.decide(prompt, true);
        let mut rules = QuickSend::new(Limits::default());
        let mut receiver = Receiver::new(downloads.path(), "dev", "Laptop");
        let mut reply_box = Outbox::new();
        let mut channel: Option<OpenedChannel> = None;
        let mut blocks = 0;
        let mut on_the_channel = 0;
        let mut cancelled = false;

        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |files| {
                let compressing = matches!(files.stage, Stage::Running { job: Some(_), .. });
                if cancel_mid_block && compressing && !cancelled {
                    control.cancel_files();
                    cancelled = true;
                }
                if channel.is_none() {
                    channel = cast.incoming.try_recv().ok();
                }
                if let Some((data, events)) = &mut channel {
                    while let Some(event) = events.try_recv() {
                        let DataChannelEvent::Message(frame) = event else {
                            continue;
                        };
                        blocks += usize::from(frame[0] == 0x03);
                        on_the_channel += frame.len();
                        match receiver.on_frame(&mut rules, &abilities, &frame, Millis(0)) {
                            ReceiverEvent::Offer(_) => {
                                receiver.decide(&mut rules, &abilities, true, Millis(0));
                            }
                            ReceiverEvent::Failed(code) => panic!("receiver: {code:?}"),
                            _ => {}
                        }
                    }
                    reply_box.flush_receiver(&mut receiver, data);
                }
                matches!(
                    control.file_send(),
                    FileSend::Sent { .. } | FileSend::NotSent(_)
                )
            },
        )
        .await;

        if cancel_mid_block {
            assert!(cancelled, "no block was ever being compressed");
            assert!(matches!(control.file_send(), FileSend::NotSent(_)));
            assert!(matches!(files.stage, Stage::Idle));
        } else {
            assert_eq!(control.file_send(), FileSend::Sent { files: 2 });
            let saved = std::fs::read(downloads.path().join("Trip/big.bin")).unwrap();
            assert!(saved == big, "the large file differs");
        }
        cast.sender.stop().ok();
        cast.receiver.stop().ok();
        (blocks, on_the_channel)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn with_the_setting_on_files_go_compressed() {
        assert!(send_compressed(false).await > 0);
    }

    /// A file of one line of text, repeated, takes far less on the channel
    /// than its size: every block of it goes compressed, not only the first.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_file_that_compresses_well_takes_far_less_on_the_channel() {
        let line = b"The quick brown fox jumps over the lazy dog, and again: 0123456789\n";
        assert_eq!(line.len(), 67);
        let big: Vec<u8> = line.iter().copied().cycle().take(67 * 100_000).collect();
        let (_source, paths, big) = files_holding(big);
        let size = big.len();

        let (_, on_the_channel) = send_these_compressed(paths, big, false).await;

        assert!(
            on_the_channel < size / 5,
            "{on_the_channel} bytes on the channel for a file of {size}"
        );
    }

    /// Cancel is acted on by `step`, which waits for nothing: the job's
    /// handle is dropped with the stage, so its block has nowhere to go.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancel_while_a_block_is_compressed_ends_at_once_and_sends_no_block() {
        assert_eq!(send_compressed(true).await, 0);
    }

    /// What the receiver does while Cancel is pressed here.
    #[derive(Clone, Copy, PartialEq)]
    enum Peer {
        /// It reads and confirms what arrives.
        Answering,
        /// It accepted, and has read nothing and said nothing since.
        Silent,
    }

    /// Whether any file is left in `folder` or below it.
    fn holds_a_file(folder: &std::path::Path) -> bool {
        std::fs::read_dir(folder).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            !path.is_dir() || holds_a_file(&path)
        })
    }

    /// Cancel pressed here while file bytes are going out, over a real
    /// channel. The transfer ends here within a second whatever the receiver
    /// does; the receiver gets one `cancel` and nothing after it, also not a
    /// block that was still being compressed; and it keeps no half file.
    async fn cancel_while_sending(compress: bool, peer: Peer) {
        let mut cast = connect().await;
        let control = CastControl::new(None);
        control.set_compress_files(compress);
        let (outgoing, _signaling) = mpsc::channel::<SignalingMessage>(8);
        let mut files = FileSender::new(true, &control);
        // One large file: every byte that goes is a byte of a half file.
        let (source, _, _) = files_to_send();
        control.send_files(vec![source.path().join("Trip")]);
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |_| control.file_send() == FileSend::AskingReceiver,
        )
        .await;
        cast.files_allowed.store(true, Ordering::SeqCst);
        files.on_ability(&AbilityAction::Grant, &control);

        let downloads = tempfile::tempdir().unwrap();
        let mut abilities =
            Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
        let prompt = abilities
            .request("dev", "Laptop", Ability::Files, Scope::Session)
            .unwrap()
            .id();
        abilities.decide(prompt, true);
        let mut rules = QuickSend::new(Limits::default());
        let mut receiver = Receiver::new(downloads.path(), "dev", "Laptop");
        let mut reply_box = Outbox::new();
        let mut channel: Option<OpenedChannel> = None;
        let mut accepted: Option<Instant> = None;
        let mut pressed: Option<Instant> = None;

        // 1. The transfer runs until Cancel is pressed, and ends.
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |files| {
                // Over here: what is on its way is read below, in step 2.
                if !control.file_send().is_active() {
                    return true;
                }
                if channel.is_none() {
                    channel = cast.incoming.try_recv().ok();
                }
                if let Some((data, events)) = &mut channel {
                    while peer == Peer::Answering || accepted.is_none() {
                        let Some(event) = events.try_recv() else {
                            break;
                        };
                        let DataChannelEvent::Message(frame) = event else {
                            continue;
                        };
                        match receiver.on_frame(&mut rules, &abilities, &frame, Millis(0)) {
                            ReceiverEvent::Offer(_) => {
                                receiver.decide(&mut rules, &abilities, true, Millis(0));
                                accepted = Some(Instant::now());
                            }
                            ReceiverEvent::Nothing => {}
                            other => panic!("receiver: {other:?}"),
                        }
                    }
                    reply_box.flush_receiver(&mut receiver, data);
                }
                let compressing = matches!(files.stage, Stage::Running { job: Some(_), .. });
                let press = match (control.file_send(), peer) {
                    // Some of the file is confirmed, and more is on its way.
                    (FileSend::Sending { sent, .. }, Peer::Answering) => {
                        sent > 0 && compressing == compress
                    }
                    // Compressing its first block; or, sending plain, stuck
                    // with a full window that nobody confirms.
                    (FileSend::Sending { .. }, Peer::Silent) if compress => compressing,
                    (FileSend::Sending { .. }, Peer::Silent) => {
                        accepted.is_some_and(|at| at.elapsed() >= Duration::from_millis(300))
                    }
                    _ => false,
                };
                if press && pressed.is_none() {
                    control.cancel_files();
                    pressed = Some(Instant::now());
                }
                false
            },
        )
        .await;
        let took = pressed.expect("Cancel was never pressed").elapsed();
        assert_eq!(control.file_send(), FileSend::NotSent("Cancelled.".into()));
        assert!(matches!(files.stage, Stage::Idle));
        assert!(took < Duration::from_secs(1), "Cancel took {took:?}");

        // 2. The receiver reads what was sent, to the close. The sender is
        //    driven on meanwhile, for longer than a block takes to compress.
        let (data, mut events) = channel.take().expect("the receiver had `files`");
        let mut cancels = 0;
        let mut after_cancel = 0;
        let mut told = false;
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |_| {
                let mut closed = false;
                while let Some(event) = events.try_recv() {
                    let frame = match event {
                        DataChannelEvent::Message(frame) => frame,
                        DataChannelEvent::Closed => {
                            closed = true;
                            continue;
                        }
                        _ => continue,
                    };
                    after_cancel += usize::from(cancels > 0);
                    cancels += usize::from(matches!(
                        Frame::decode(&frame),
                        Ok(Frame::Control(Control::Cancel))
                    ));
                    match receiver.on_frame(&mut rules, &abilities, &frame, Millis(0)) {
                        ReceiverEvent::Cancelled => told = true,
                        ReceiverEvent::Nothing => {}
                        other => panic!("receiver: {other:?}"),
                    }
                }
                reply_box.flush_receiver(&mut receiver, &data);
                closed
            },
        )
        .await;
        receiver.end(&mut rules);

        assert_eq!(cancels, 1, "one `cancel` frame");
        assert_eq!(after_cancel, 0, "nothing is sent after `cancel`");
        assert!(told, "the receiver was not told");
        assert!(!rules.is_busy(), "the receiver's slot is not free");
        assert!(!holds_a_file(downloads.path()), "a half file was left");
        assert!(matches!(files.stage, Stage::Idle));
        assert_eq!(control.file_send(), FileSend::NotSent("Cancelled.".into()));
        cast.sender.stop().ok();
        cast.receiver.stop().ok();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancel_in_the_middle_of_a_compressed_file_sends_nothing_after_it() {
        cancel_while_sending(true, Peer::Answering).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancel_in_the_middle_of_a_plain_file_sends_nothing_after_it() {
        cancel_while_sending(false, Peer::Answering).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancel_while_compressing_does_not_wait_for_a_silent_receiver() {
        cancel_while_sending(true, Peer::Silent).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancel_with_a_full_window_does_not_wait_for_a_silent_receiver() {
        cancel_while_sending(false, Peer::Silent).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn chosen_files_are_asked_for_offered_and_sent_over_a_real_channel() {
        let mut cast = connect().await;
        let control = CastControl::new(None);
        let (outgoing, mut signaling) = mpsc::channel::<SignalingMessage>(8);
        let mut files = FileSender::new(true, &control);
        assert!(control.files_possible());

        let (_source, paths, big) = files_to_send();
        control.send_files(paths);

        // 1. The files are read, then the receiver is asked. No channel yet.
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |_| control.file_send() == FileSend::AskingReceiver,
        )
        .await;
        let asked = signaling.try_recv().expect("an ability request");
        assert_eq!(
            asked,
            SignalingMessage::Ability(AbilityMessage::new("files", AbilityAction::Request))
        );
        assert!(
            cast.incoming.try_recv().is_err(),
            "no channel before the grant"
        );

        // A grant for another ability, or a deny after the grant, changes nothing.
        assert!(!FileSender::handles("clipboard", &AbilityAction::Grant));
        assert!(FileSender::handles("files", &AbilityAction::Grant));
        assert!(!FileSender::handles("files", &AbilityAction::Request));

        // 2. The receiver's user allows files: its rule lets the channel in,
        //    and the grant is sent.
        cast.files_allowed.store(true, Ordering::SeqCst);
        files.on_ability(&AbilityAction::Grant, &control);

        // The receiving end: the real engine, with a person who accepts.
        let downloads = tempfile::tempdir().unwrap();
        let mut abilities =
            Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
        let prompt = abilities
            .request("dev", "Laptop", Ability::Files, Scope::Session)
            .unwrap()
            .id();
        abilities.decide(prompt, true);
        let mut rules = QuickSend::new(Limits::default());
        let mut receiver = Receiver::new(downloads.path(), "dev", "Laptop");
        let mut reply_box = Outbox::new();
        let started = Instant::now();
        let mut channel: Option<OpenedChannel> = None;
        let mut offered = 0;
        let mut received_done = false;
        let mut saw_waiting = false;
        let mut saw_sending = false;
        let mut first_closed = false;

        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |_| {
                match control.file_send() {
                    FileSend::WaitingForAccept => saw_waiting = true,
                    FileSend::Sending { .. } => saw_sending = true,
                    _ => {}
                }
                if channel.is_none() {
                    channel = cast.incoming.try_recv().ok();
                }
                if let Some((data, events)) = &mut channel {
                    while let Some(event) = events.try_recv() {
                        let DataChannelEvent::Message(frame) = event else {
                            first_closed |= event == DataChannelEvent::Closed;
                            continue;
                        };
                        let now = Millis(started.elapsed().as_millis() as u64);
                        match receiver.on_frame(&mut rules, &abilities, &frame, now) {
                            ReceiverEvent::Offer(offer) => {
                                offered = offer.files.len();
                                receiver.decide(&mut rules, &abilities, true, now);
                            }
                            ReceiverEvent::Done { .. } => received_done = true,
                            ReceiverEvent::Nothing | ReceiverEvent::FileSaved { .. } => {}
                            other => panic!("receiver: {other:?}"),
                        }
                    }
                    reply_box.flush_receiver(&mut receiver, data);
                }
                matches!(control.file_send(), FileSend::Sent { .. })
            },
        )
        .await;

        assert!(matches!(control.file_send(), FileSend::Sent { .. }));
        assert!(saw_waiting && saw_sending, "the window was told each step");
        assert_eq!(offered, 2);
        assert!(received_done);
        assert_eq!(
            std::fs::read(downloads.path().join("Trip/big.bin")).unwrap(),
            big
        );
        assert_eq!(
            std::fs::read(downloads.path().join("note.txt")).unwrap(),
            b"hello"
        );

        // 3. The channel was closed after "done", so the label is free: a
        //    second set goes with no new question, on a new channel.
        let (_first, mut first_events) = channel.take().expect("the receiver had `files`");
        if !first_closed {
            closed_at_the_receiver(&mut first_events).await;
        }
        let (_source2, paths2, _) = files_to_send();
        control.dismiss_file_send();
        control.send_files(paths2);
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |_| control.file_send() == FileSend::WaitingForAccept,
        )
        .await;
        assert!(signaling.try_recv().is_err(), "no second ability request");

        // 4. The receiver stops files: the transfer ends and says so. The
        //    sender does not close the channel itself; it waits for the
        //    receiver's close, so the two closes cannot cross.
        let (receiver_end, mut receiver_events) = timeout(DEADLINE, cast.incoming.recv())
            .await
            .expect("the receiver never saw the second `files` channel")
            .expect("incoming ended");
        files.on_ability(&AbilityAction::Stop, &control);
        assert!(matches!(control.file_send(), FileSend::NotSent(_)));
        assert!(matches!(files.stage, Stage::Ending { .. }));
        assert!(receiver_end.is_open(), "the sender must not have closed it");
        receiver_end.close();
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |files| matches!(files.stage, Stage::Idle),
        )
        .await;
        assert!(matches!(control.file_send(), FileSend::NotSent(_)));
        closed_at_the_receiver(&mut receiver_events).await;

        // 5. Allowed again: a new `files` channel opens and reaches the
        //    receiver. (In the real run of 20 Dec this is where it stuck.)
        let (_source3, paths3, _) = files_to_send();
        control.dismiss_file_send();
        control.send_files(paths3);
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |_| control.file_send() == FileSend::AskingReceiver,
        )
        .await;
        assert!(signaling.try_recv().is_ok(), "asked again after the stop");
        files.on_ability(&AbilityAction::Grant, &control);
        drive(
            &mut files,
            &control,
            &outgoing,
            cast.sender.webrtcbin(),
            |_| control.file_send() == FileSend::WaitingForAccept,
        )
        .await;
        let (third, _third_events) = timeout(DEADLINE, cast.incoming.recv())
            .await
            .expect("the new `files` channel never reached the receiver")
            .expect("incoming ended");
        assert!(third.is_open());

        files.session_ended(&control);
        assert!(!control.files_possible());
        cast.sender.stop().ok();
        cast.receiver.stop().ok();
    }

    /// Cancel while the files are still being read stops the reading, which
    /// aborting the blocking task alone cannot do.
    #[tokio::test]
    async fn cancel_while_reading_the_files_stops_the_reading() {
        let (outgoing, _signaling) = mpsc::channel::<SignalingMessage>(8);
        let (_source, paths, _) = files_to_send();
        let control = CastControl::new(None);
        let mut files = FileSender::new(true, &control);
        files.start(paths, &control);
        let Stage::Planning { _stop: stop, .. } = &files.stage else {
            panic!("not reading the files");
        };
        let stop = Arc::clone(&stop.0);
        assert!(!stop.load(Ordering::SeqCst));
        control.cancel_files();
        files.cancel(&control, &outgoing);
        assert!(
            stop.load(Ordering::SeqCst),
            "the reading was not told to stop"
        );
        assert_eq!(control.file_send(), FileSend::NotSent("Cancelled.".into()));
    }

    /// Dropping the sender on any path, not only through `close`, stops a
    /// reading that is still running.
    #[tokio::test]
    async fn dropping_the_sender_stops_the_reading() {
        let (_source, paths, _) = files_to_send();
        let control = CastControl::new(None);
        let mut files = FileSender::new(true, &control);
        files.start(paths, &control);
        let Stage::Planning { _stop: stop, .. } = &files.stage else {
            panic!("not reading the files");
        };
        let stop = Arc::clone(&stop.0);
        drop(files);
        assert!(
            stop.load(Ordering::SeqCst),
            "the reading was not told to stop"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_deny_or_a_cast_without_data_channels_sends_nothing() {
        gst::init().expect("GStreamer init");
        let webrtcbin = gst::ElementFactory::make("webrtcbin")
            .build()
            .expect("webrtcbin");
        let (outgoing, mut signaling) = mpsc::channel::<SignalingMessage>(8);
        let (_source, paths, _) = files_to_send();

        // No data channels in this cast: the window cannot even ask.
        let control = CastControl::new(None);
        let mut files = FileSender::new(false, &control);
        control.send_files(paths.clone());
        files.step(&control, &outgoing, &webrtcbin);
        assert_eq!(control.file_send(), FileSend::Idle);
        assert!(signaling.try_recv().is_err());

        // Denied on the receiver: nothing is opened, and the reason is shown.
        let control = CastControl::new(None);
        let mut files = FileSender::new(true, &control);
        control.send_files(paths.clone());
        drive(&mut files, &control, &outgoing, &webrtcbin, |_| {
            control.file_send() == FileSend::AskingReceiver
        })
        .await;
        assert!(signaling.try_recv().is_ok());
        // A grant nobody asked for is not this: we did ask. A deny ends it.
        files.on_ability(
            &AbilityAction::Deny {
                reason: AbilityDenyReason::Denied,
            },
            &control,
        );
        assert_eq!(
            control.file_send(),
            FileSend::NotSent("Sending files was not allowed on the receiver.".into())
        );

        // Cancel while the receiver is being asked.
        control.dismiss_file_send();
        control.send_files(paths);
        drive(&mut files, &control, &outgoing, &webrtcbin, |_| {
            control.file_send() == FileSend::AskingReceiver
        })
        .await;
        assert!(signaling.try_recv().is_ok(), "the request");
        control.cancel_files();
        files.step(&control, &outgoing, &webrtcbin);
        assert_eq!(control.file_send(), FileSend::NotSent("Cancelled.".into()));
        // The receiver is told, so its question does not stay on screen.
        assert_eq!(
            signaling.try_recv().ok(),
            Some(SignalingMessage::Ability(AbilityMessage::new(
                "files",
                AbilityAction::Stop
            )))
        );
        // A late grant for the cancelled request opens nothing.
        files.on_ability(&AbilityAction::Grant, &control);
        files.step(&control, &outgoing, &webrtcbin);
        assert_eq!(control.file_send(), FileSend::NotSent("Cancelled.".into()));

        while signaling.try_recv().is_ok() {}

        // The cast is lost in the moment after files were chosen, before the
        // session loop took them: the window must not stay on "Reading".
        let control = CastControl::new(None);
        let mut files = FileSender::new(true, &control);
        control.send_files(vec![PathBuf::from("/nonexistent/a.txt")]);
        assert_eq!(control.file_send(), FileSend::Preparing);
        files.session_ended(&control);
        assert!(matches!(control.file_send(), FileSend::NotSent(_)));
        assert_eq!(control.take_file_request(), None);

        // Cancel pressed in that same moment drops the choice: nothing starts.
        let control = CastControl::new(None);
        let mut files = FileSender::new(true, &control);
        control.send_files(vec![PathBuf::from("/nonexistent/a.txt")]);
        control.cancel_files();
        files.step(&control, &outgoing, &webrtcbin);
        assert_eq!(control.file_send(), FileSend::NotSent("Cancelled.".into()));
        files.step(&control, &outgoing, &webrtcbin);
        assert_eq!(control.file_send(), FileSend::NotSent("Cancelled.".into()));
        assert!(signaling.try_recv().is_err());

        // The receiver said stop; in the wait for its close, new files are
        // chosen and then cancelled. The Cancel must not be lost.
        let control = CastControl::new(None);
        let mut files = FileSender::new(true, &control);
        let (channel, events) = create_data_channel(&webrtcbin_ready(), "files").unwrap();
        files.stage = Stage::Ending {
            channel,
            events,
            since: Instant::now(),
        };
        control.send_files(vec![PathBuf::from("/nonexistent/a.txt")]);
        assert_eq!(control.file_send(), FileSend::Preparing);
        control.cancel_files();
        files.step(&control, &outgoing, &webrtcbin);
        assert_eq!(control.file_send(), FileSend::NotSent("Cancelled.".into()));
        assert!(
            matches!(files.stage, Stage::Ending { .. }),
            "still waiting for the close"
        );
        // And if the cast ends in that wait with files chosen, it says so.
        control.dismiss_file_send();
        control.send_files(vec![PathBuf::from("/nonexistent/a.txt")]);
        files.session_ended(&control);
        assert!(matches!(control.file_send(), FileSend::NotSent(_)));
        assert!(matches!(files.stage, Stage::Idle));

        // A grant that was never asked for is ignored too.
        let control = CastControl::new(None);
        let mut files = FileSender::new(true, &control);
        files.on_ability(&AbilityAction::Grant, &control);
        assert!(!files.granted);
    }

    /// One bad name stops the whole send. The sentence names the file, gives
    /// the reason for that very name, and says that nothing went.
    #[test]
    fn a_refused_name_is_named_with_its_own_reason_and_nothing_was_sent() {
        let rule = NameProblem::Rule;
        for (name, problem, why) in [
            (
                "a\\b.txt",
                rule(NameError::PathLike),
                "it has a backslash (\\) in it",
            ),
            ("a:b.txt", rule(NameError::PathLike), "it has ':' in it"),
            ("..", rule(NameError::PathLike), "it is only dots"),
            (
                "a\nb.txt",
                rule(NameError::HiddenCharacter),
                "it has a line break in it",
            ),
            (
                "a\u{202e}b.txt",
                rule(NameError::HiddenCharacter),
                "it has a character in it that cannot be seen",
            ),
            (
                "what?.txt",
                rule(NameError::BadCharacter),
                "it has '?' in it, which Windows does not allow",
            ),
            (
                ".openplay-1.part",
                rule(NameError::BadCharacter),
                "it starts with '.openplay-', which OpenPlay keeps for itself",
            ),
            (
                "CON",
                rule(NameError::Reserved),
                "Windows keeps this name for itself (like CON or NUL)",
            ),
            ("x", rule(NameError::TooLong), "it is too long"),
            (" ", rule(NameError::Empty), "it is only spaces or dots"),
            ("end ", NameProblem::Ends, "it ends with a space"),
            ("end.", NameProblem::Ends, "it ends with a dot"),
            (" start", NameProblem::Ends, "it starts with a space"),
            (
                "x",
                NameProblem::NotText,
                "it has letters that are not proper text",
            ),
        ] {
            let text = plan_error_text(&PlanError::BadName(BadName {
                name: name.to_string(),
                problem,
            }));
            assert!(
                text.contains(&format!(": {why}. Nothing was sent.")),
                "{text}"
            );
            assert!(text.ends_with("Rename it and try again."), "{text}");
            // The old guess at a reason is gone.
            assert!(!text.contains("for example"), "{text}");
        }
    }

    /// The name is shown in quotes, cut if long, and a character that would
    /// break the line or turn the text around is shown as `?`.
    #[test]
    fn a_name_in_a_sentence_cannot_break_or_reorder_it() {
        assert_eq!(shown_name("a\nb\u{202e}c.txt"), "\"a?b?c.txt\"");
        let long = shown_name(&"n".repeat(SHOWN_NAME_CHARS + 1));
        assert_eq!(long, format!("\"{}...\"", "n".repeat(SHOWN_NAME_CHARS)));
        let text = plan_error_text(&PlanError::BadName(BadName {
            name: "notes\\2.txt".to_string(),
            problem: NameProblem::Rule(NameError::PathLike),
        }));
        assert!(text.starts_with("\"notes\\2.txt\" has a name"), "{text}");
    }

    /// A folder with only a link in it: the person is told links are skipped.
    #[test]
    fn nothing_but_skipped_links_is_told_as_that() {
        assert_eq!(
            plan_error_text(&PlanError::OnlySkipped),
            "There is no file to send in what was chosen (links and special files are skipped)."
        );
        assert_eq!(
            plan_error_text(&PlanError::Empty),
            "There is no file to send in what was chosen."
        );
    }
}
