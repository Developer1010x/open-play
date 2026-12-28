//! One AirPlay mirroring session as a background task: the NTP server, negotiation
//! (with pairing when the receiver asks for it), then commands in and `SessionEvent`s out.
use std::net::SocketAddr;
use std::sync::Arc;

use tokio::sync::{mpsc, Mutex};
use tokio::time::{interval, Duration};
use tracing::{error, info, warn};

use crate::control_channel;
use crate::hap_pairing;
use crate::http_session;
use crate::mirror_stream::MirrorStream;
use crate::ntp::NtpServer;
use crate::AirPlayError;
use openplay_common::AIRPLAY_NTP_PORT;

/// Commands which can be sent to a running AirPlay session.
#[derive(Debug)]
pub enum SessionCommand {
    /// Send codec configuration (SPS/PPS).
    SendCodecData(Vec<u8>),
    /// Send an H.264 video frame.
    SendVideoFrame(Vec<u8>),
    /// Stop the session.
    Stop,
}

/// Events sent out by an AirPlay session.
#[derive(Debug)]
pub enum SessionEvent {
    /// Session is connected and ready to take frames.
    Ready,
    /// Session is over, either normally or with an error.
    Ended(Option<AirPlayError>),
}

/// Other than the receiver address, this is what `run_session` needs for
/// negotiation: the video format to ask for, the session id, and the name which
/// the receiver shows for this sender.
struct SessionParams {
    width: u32,
    height: u32,
    fps: u32,
    session_id: String,
    device_name: String,
}

/// Handles the full lifecycle of an AirPlay mirroring session:
/// 1. Start NTP server
/// 2. HTTP negotiate (GET /info → POST /stream)
/// 3. Stream H.264 frames with heartbeats
pub struct AirPlaySession {
    command_tx: mpsc::Sender<SessionCommand>,
    event_rx: mpsc::Receiver<SessionEvent>,
}

impl AirPlaySession {
    /// Starts a new AirPlay session with the given receiver.
    ///
    /// # Arguments
    /// * `receiver_addr` - Address of the AirPlay receiver (IP:port)
    /// * `width` - Video width
    /// * `height` - Video height
    /// * `fps` - Target framerate
    /// * `device_name` - Name which the receiver shows for this sender. It is sent
    ///   as `X-Apple-Device-Name` on every request. Usually this is the configured
    ///   `display_name`.
    pub async fn start(
        receiver_addr: SocketAddr,
        width: u32,
        height: u32,
        fps: u32,
        device_name: &str,
    ) -> Result<Self, AirPlayError> {
        let (cmd_tx, cmd_rx) = mpsc::channel(64);
        let (evt_tx, evt_rx) = mpsc::channel(16);

        let params = SessionParams {
            width,
            height,
            fps,
            session_id: uuid::Uuid::new_v4().to_string(),
            device_name: device_name.to_string(),
        };

        tokio::spawn(async move {
            if let Err(e) = run_session(receiver_addr, params, cmd_rx, evt_tx.clone()).await {
                error!(%e, "AirPlay session error");
                let _ = evt_tx.send(SessionEvent::Ended(Some(e))).await;
            }
        });

        Ok(Self {
            command_tx: cmd_tx,
            event_rx: evt_rx,
        })
    }

    /// Sends a command to the session.
    pub async fn send(&self, cmd: SessionCommand) -> Result<(), AirPlayError> {
        self.command_tx
            .send(cmd)
            .await
            .map_err(|_| AirPlayError::SessionClosed)
    }

    /// Sends codec configuration data (SPS/PPS).
    pub async fn send_codec_data(&self, data: Vec<u8>) -> Result<(), AirPlayError> {
        self.send(SessionCommand::SendCodecData(data)).await
    }

    /// Sends an H.264 video frame.
    pub async fn send_video_frame(&self, data: Vec<u8>) -> Result<(), AirPlayError> {
        self.send(SessionCommand::SendVideoFrame(data)).await
    }

    /// Stops the session.
    pub async fn stop(&self) -> Result<(), AirPlayError> {
        self.send(SessionCommand::Stop).await
    }

    /// Returns the event receiver for session lifecycle events.
    pub fn events(&mut self) -> &mut mpsc::Receiver<SessionEvent> {
        &mut self.event_rx
    }
}

async fn run_session(
    receiver_addr: SocketAddr,
    params: SessionParams,
    mut cmd_rx: mpsc::Receiver<SessionCommand>,
    evt_tx: mpsc::Sender<SessionEvent>,
) -> Result<(), AirPlayError> {
    // Step 1: Start NTP server
    let mut ntp_server = NtpServer::start(AIRPLAY_NTP_PORT).await?;
    info!("NTP server running on port {}", AIRPLAY_NTP_PORT);

    // Step 2: HTTP negotiate. Try the basic one first, then authenticated if needed
    let negotiated = match http_session::negotiate(
        receiver_addr,
        params.width,
        params.height,
        params.fps,
        &params.session_id,
        &params.device_name,
    )
    .await
    {
        Ok(n) => {
            info!("AirPlay negotiation complete (no auth required)");
            n
        }
        Err(ref e) if should_retry_with_pairing(e) => {
            // Server wants authentication, so try HAP pairing
            info!(%e, "Receiver requires authentication, attempting HAP pairing");
            negotiate_with_auth(receiver_addr, &params).await?
        }
        Err(e) => return Err(e),
    };

    // Step 3: Create mirror stream (no FairPlay)
    let mirror_stream = Arc::new(Mutex::new(MirrorStream::new(negotiated.stream)));

    // Notify ready
    let _ = evt_tx.send(SessionEvent::Ready).await;

    // Start heartbeat task
    let heartbeat_stream = mirror_stream.clone();
    let heartbeat_handle = tokio::spawn(async move {
        let mut ticker = interval(Duration::from_secs(2));
        loop {
            ticker.tick().await;
            let mut stream = heartbeat_stream.lock().await;
            if let Err(e) = stream.send_heartbeat().await {
                warn!("Heartbeat failed: {e}");
                break;
            }
        }
    });

    // Process commands. The result is kept (not returned with `?`) so the
    // cleanup below runs on every exit path; an early return used to leave the
    // heartbeat task holding the TCP socket.
    let result: Result<(), AirPlayError> = async {
        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                SessionCommand::SendCodecData(data) => {
                    let mut stream = mirror_stream.lock().await;
                    stream.send_codec_data(&data).await?;
                }
                SessionCommand::SendVideoFrame(data) => {
                    let mut stream = mirror_stream.lock().await;
                    stream.send_video_frame(&data).await?;
                }
                SessionCommand::Stop => {
                    info!("AirPlay session stop requested");
                    break;
                }
            }
        }
        Ok(())
    }
    .await;

    // Cleanup
    heartbeat_handle.abort();
    ntp_server.stop();
    let _ = evt_tx.send(SessionEvent::Ended(None)).await;
    info!("AirPlay session ended");

    result
}

/// Tells whether a failed unauthenticated `POST /stream` should be tried again
/// through HAP pairing.
///
/// Only a typed [`AirPlayError::HttpStatus`] qualifies, and only with these
/// codes. These are seen from real receivers:
///
/// | Receiver state                                | Status   |
/// |-----------------------------------------------|----------|
/// | Mac, AirPlay Receiver = Everyone, no password | 404      |
/// | Mac, Require Password on                      | 470      |
/// | Receiver behind HTTP Digest                   | 401      |
/// | The original two the fallback was written for | 403, 501 |
///
/// A connection error, a timeout, or a response whose first line is not a
/// status line will never cause a retry. None of these is an `HttpStatus`, so
/// there is no text from which a wrong number can be read. That is why the
/// code is kept as a field and not parsed back out of a message. Once,
/// `Content-Length: 1401` in a permanent 500 was read as a 401, and it started
/// a full SRP-6a pair-setup against a receiver which was never going to
/// authenticate.
fn should_retry_with_pairing(err: &AirPlayError) -> bool {
    matches!(
        err,
        AirPlayError::HttpStatus {
            code: 401 | 403 | 404 | 470 | 501,
            ..
        }
    )
}

/// Negotiate the AirPlay connection with authentication.
///
/// Steps:
/// 1. GET /info to identify the device
/// 2. Warn (but do not refuse) on models which normally require FairPlay
/// 3. Refuse only on the advertised feature bit. Without transient pairing
///    support the handshake below cannot succeed, whatever the model string says
/// 4. HAP transient pair-setup
/// 5. POST /stream over the encrypted control channel
async fn negotiate_with_auth(
    receiver_addr: SocketAddr,
    params: &SessionParams,
) -> Result<http_session::NegotiatedStream, AirPlayError> {
    let (width, height, fps) = (params.width, params.height, params.fps);
    let session_id = params.session_id.as_str();
    let device_name = params.device_name.as_str();

    // Step 1: Reconnect and GET /info to check the device type (with proper AirPlay headers).
    let mut stream = http_session::connect_with_timeout(receiver_addr).await?;

    let (_headers, body) = http_session::get_info_raw(&mut stream, session_id, device_name).await?;
    let server_info = http_session::parse_info_response_pub(&body)?;
    drop(stream); // Close the info connection

    let model = &server_info.model;
    info!(model = %model, features = server_info.features.raw(), "Checking auth strategy");

    // Step 2: warn about hardware which is known to need FairPlay, but do not
    // refuse based only on the model string.
    //
    // The device reports this string itself, and third-party receivers freely
    // copy it for client compatibility. One Vivitek NovoConnect on our test
    // network advertises `AppleTV3,1` over mDNS and reports `AppleTV3,2` from
    // GET /info, but it is neither: `rmodel=AirReceiver3,1`, no HomeKit pairing,
    // and its `/fp-setup` answers 200 to an empty body. That is nothing like the
    // Apple hardware for which this check was written. When we refused it at the
    // start, we never found out that it authenticates fine and just does not
    // implement mirroring.
    //
    // Real Apple TV 2/3 still cannot work. The feature-bit check below is what
    // rejects them, with a reason on which the user can act.
    if model.starts_with("AppleTV3") || model.starts_with("AppleTV2") {
        warn!(
            %model,
            "This model normally requires FairPlay, which is not implemented. \
             Continuing anyway — the string is self-reported and third-party \
             receivers reuse it. Expect failure from the receiver if it is genuine."
        );
    }

    // Step 3: refuse based on evidence, not on the model string.
    //
    // With feature bit 48 the receiver itself tells whether it supports
    // transient pairing, and it is the only thing here which really predicts
    // whether step 4 can work. The model-string refusal was trying to do exactly
    // this. A real Apple TV 2/3 does not set the bit and is rejected with a clear
    // reason. Third-party boxes like the Vivitek one, which only copy the model
    // string, are not rejected.
    if !server_info.features.supports_transient_pairing() {
        let hint = if model.starts_with("AppleTV3") || model.starts_with("AppleTV2") {
            " Apple TV 2nd and 3rd generation need FairPlay, which OpenPlay does \
             not implement and will not — see docs/crypto.md. Use a 4th generation \
             or later, or an AirPlay-compatible smart TV."
        } else {
            ""
        };
        return Err(AirPlayError::Pairing(format!(
            "{model} does not advertise transient pairing support (feature bit 48), \
             so the no-PIN handshake OpenPlay implements cannot authenticate to it.{hint}"
        )));
    }

    // Step 4: Try HAP transient pair-setup (no PIN, for AirPlay 2 devices)
    info!("Attempting HAP transient pairing (no PIN)");
    let session = hap_pairing::pair_setup_transient(receiver_addr)
        .await
        .map_err(|e| AirPlayError::Pairing(format!("Transient pairing failed: {e}")))?;

    info!("Transient pair-setup succeeded");

    // Step 5: everything after M4 is encrypted. The transient flow has no
    // pair-verify. That is part of PIN pairing, which exchanges long-term
    // identities in M5/M6. Transient has no such identities. The SRP session key
    // directly keys the channel, and only on the same connection where it was
    // negotiated.
    let mut control = control_channel::ControlChannel::new(session.stream, &session.session_key)
        .map_err(|e| AirPlayError::Pairing(format!("Control channel setup failed: {e}")))?;

    info!("Encrypted control channel established, sending POST /stream");

    let request = http_session::build_stream_request(width, height, fps, session_id, device_name)?;
    let response = control
        .request(&request)
        .await
        .map_err(|e| AirPlayError::Negotiation(format!("Encrypted POST /stream failed: {e}")))?;

    let status = String::from_utf8_lossy(&response);
    if !http_session::status_is_success(&status) {
        return Err(http_session::http_failure(
            "POST /stream over the encrypted channel",
            &status,
        ));
    }

    info!("POST /stream accepted over the encrypted control channel");

    // Step 6: the implemented path ends here. `MirrorStream` writes NAL units
    // straight to a `TcpStream`, but now every byte on this connection must be
    // inside control-channel frames. If we give it the raw socket, it will send
    // plaintext into an encrypted stream and the receiver will drop the
    // connection. Making the mirror stream encryption-aware is the pending work.
    // It is better to fail here with a clear message than to return a connection
    // which cannot carry video.
    let _ = server_info;
    Err(AirPlayError::Negotiation(
        "Transient pairing and the encrypted control channel now succeed, but the \
         mirror stream cannot yet send video over an encrypted connection. See the \
         AirPlay status in docs/crypto.md."
            .to_string(),
    ))
}

#[cfg(test)]
mod auth_fallback_tests {
    use super::should_retry_with_pairing;
    use crate::http_session::http_failure;
    use crate::AirPlayError;

    /// The error which `post_stream` gives for a response, built from the full
    /// header block. This is the shape seen in production, not a one-line string.
    /// The first version of these tests used single-line strings, and that is why
    /// the header-matching bug got past them.
    fn failure(status_line: &str, headers: &[&str]) -> AirPlayError {
        let mut block = status_line.to_string();
        for header in headers {
            block.push_str("\r\n");
            block.push_str(header);
        }
        http_failure("POST /stream", &block)
    }

    /// Statuses seen from real receivers which the original `501 || 403` test
    /// missed, due to which casting skipped pairing.
    #[test]
    fn retries_on_statuses_real_receivers_actually_send() {
        assert!(
            should_retry_with_pairing(&failure(
                "HTTP/1.1 404 Not Found",
                &["Content-Length: 0", "Server: AirTunes/950.7.1"]
            )),
            "a Mac set to Everyone with no password answers 404"
        );
        assert!(
            should_retry_with_pairing(&failure("HTTP/1.1 470 ", &["Content-Length: 32"])),
            "a Mac with Require Password answers 470"
        );
        assert!(
            should_retry_with_pairing(&failure(
                "HTTP/1.1 401 Unauthorized",
                &["WWW-Authenticate: Digest realm=\"airplay\""]
            )),
            "a receiver behind HTTP Digest answers 401"
        );
    }

    #[test]
    fn still_retries_on_the_original_two() {
        assert!(should_retry_with_pairing(&failure(
            "HTTP/1.1 501 Not Implemented",
            &["Content-Length: 0"]
        )));
        assert!(should_retry_with_pairing(&failure(
            "HTTP/1.1 403 Forbidden",
            &["Content-Length: 0"]
        )));
    }

    /// All of these are permanent failures, but their *headers* contain a
    /// retryable code. Once, substring matching on the message started a full
    /// SRP-6a pair-setup against a receiver which was never going to
    /// authenticate.
    #[test]
    fn a_retryable_code_inside_a_header_does_not_trigger_a_retry() {
        assert!(
            !should_retry_with_pairing(&failure(
                "HTTP/1.1 500 Internal Server Error",
                &["Content-Length: 1401", "Connection: close"]
            )),
            "Content-Length: 1401 contains 401"
        );
        assert!(
            !should_retry_with_pairing(&failure(
                "HTTP/1.1 400 Bad Request",
                &["Content-Length: 404"]
            )),
            "Content-Length: 404 contains 404"
        );
        assert!(
            !should_retry_with_pairing(&failure(
                "HTTP/1.1 500 Internal Server Error",
                &["Server: AirTunes/470.8.1"]
            )),
            "a version string can contain 470"
        );
        assert!(
            !should_retry_with_pairing(&failure(
                "HTTP/1.1 200 OK",
                &["Date: Mon, 01 Jan 2024 05:01:03 GMT"]
            )),
            "a date can contain 501"
        );
    }

    /// This is why the code is kept as a number: what an error *says* does not
    /// decide anything now. Even if a message happens to quote a retryable status
    /// line, it is still not retried.
    ///
    /// The `Negotiation` input is a bare status line on purpose. It is the one
    /// shape `status_code` *can* read a 404 out of, so this check only holds
    /// while the guard ignores message text. A prefixed message such as
    /// `POST /stream failed: HTTP/1.1 404 ...` cannot be read by the parser, so
    /// it would pass whatever the guard did.
    #[test]
    fn does_not_retry_on_untyped_or_unrelated_failures() {
        assert!(!should_retry_with_pairing(&AirPlayError::Connection(
            "Connection refused (os error 61)".to_string()
        )));
        assert!(!should_retry_with_pairing(&AirPlayError::Negotiation(
            "HTTP/1.1 404 Not Found".to_string()
        )));
        assert!(!should_retry_with_pairing(&failure(
            "garbage without a code",
            &["Content-Length: 403"]
        )));
    }

    #[test]
    fn the_code_travels_as_a_number_and_the_message_is_unchanged() {
        let err = failure("HTTP/1.1 470 ", &["Content-Length: 32"]);
        assert!(matches!(err, AirPlayError::HttpStatus { code: 470, .. }));
        assert_eq!(err.to_string(), "POST /stream failed: HTTP/1.1 470 ");
    }
}
