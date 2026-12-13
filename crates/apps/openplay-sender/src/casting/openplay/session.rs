//! One approved session: the media pipeline and the WebRTC offer/ICE loop.

use super::*;

use super::connect::connect_to_receiver;
use super::handshake::{wait_for_session_accept, Admission, Handshake};
use super::identity::{sanitise_display_name, sender_id, PAIRED_FILE, SENDER_ID_FILE};

pub(super) async fn run_openplay_pipeline(
    target: OpenPlayTarget,
    capture_config: CaptureConfig,
    settings: CastSettings,
    control: CastControl,
    status: mpsc::UnboundedSender<&'static str>,
) -> anyhow::Result<SessionOutcome> {
    let encoder_type = select_encoder(settings.force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for OpenPlay"
    );

    let mut connection = match connect_to_receiver(&target).await {
        Ok(connection) => connection,
        Err(e) => return Ok(SessionOutcome::NotStarted(e.to_string())),
    };

    let data_dir = openplay_common::data_dir();
    let store = PairedStore::new(data_dir.join(PAIRED_FILE));
    let secret = store.secret(&connection.fingerprint);

    // Request a session and wait to be let in. Someone has to press a button on
    // the other side, so no timeout here.
    let request_sent = connection
        .outgoing
        .send(SignalingMessage::SessionRequest {
            sender_id: sender_id(data_dir.join(SENDER_ID_FILE)),
            display_name: sanitise_display_name(&settings.display_name),
            protocol_version: openplay_common::PROTOCOL_VERSION,
            capabilities: Capabilities {
                video_codecs: vec!["h264".to_string()],
                audio_codecs: settings
                    .share_audio
                    .then(|| "opus".to_string())
                    .into_iter()
                    .collect(),
                max_resolution: Some(Resolution {
                    width: capture_config.width,
                    height: capture_config.height,
                }),
                max_framerate: Some(capture_config.framerate),
                supports_cursor: true,
            },
            paired: secret.is_some(),
        })
        .await;
    if request_sent.is_err() {
        return Ok(SessionOutcome::NotStarted(
            "Signaling closed before the session request was sent".to_string(),
        ));
    }

    let _ = status.send(STATUS_AWAITING_CONSENT);
    let handshake = Handshake {
        fingerprint: &connection.fingerprint,
        secret,
        store: &store,
        control: &control,
        status: &status,
    };
    let admission =
        wait_for_session_accept(&connection.outgoing, &mut connection.incoming, handshake).await;
    control.clear_code();
    if let Admission::NotNow(reason) = admission? {
        return Ok(SessionOutcome::NotStarted(reason));
    }

    // Use the GPU only now, after we are let in.
    let pipeline = SenderPipeline::new(&capture_config, encoder_type, settings.bitrate_kbps)?;
    if settings.share_audio {
        pipeline.add_audio(system_audio_source()?)?;
    }
    if let Err(e) = pipeline.setup_bus_watch(openplay_pipeline::log_bus_message) {
        warn!(%e, "Could not watch the sender pipeline bus");
    }

    let (webrtc_tx, mut webrtc_rx) = mpsc::unbounded_channel::<WebRtcEvent>();
    let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Offerer, webrtc_tx);

    // Playing the pipeline makes webrtcbin ask for negotiation, which gives the offer.
    pipeline.start()?;
    info!("OpenPlay pipeline started — negotiating");

    let mut meter = StatsMeter::new(pipeline.counters(), encoder_type.label());
    let outcome = drive_session(
        &peer,
        &pipeline,
        settings.bitrate_kbps,
        &connection.outgoing,
        &mut connection.incoming,
        &mut webrtc_rx,
        &mut meter,
        &control,
        &status,
    )
    .await;
    control.set_stats(None);

    let reason = match &outcome {
        Ok(SessionOutcome::Lost(_)) => SessionEndReason::NetworkLost,
        _ => SessionEndReason::UserStopped,
    };
    let _ = connection
        .outgoing
        .send(SignalingMessage::SessionEnd { reason })
        .await;
    pipeline.stop()?;

    outcome
}

/// Passes SDP and ICE both ways till the cast ends.
///
/// It runs only once the receiver has let us in, so a `BitrateHint` seen here
/// comes from the receiver we are casting to, after approval. One that comes
/// earlier is dropped by `wait_for_session_accept`.
#[allow(clippy::too_many_arguments)]
async fn drive_session(
    peer: &WebRtcPeer,
    pipeline: &SenderPipeline,
    ceiling_kbps: u32,
    outgoing: &mpsc::Sender<SignalingMessage>,
    incoming: &mut mpsc::Receiver<SignalingMessage>,
    webrtc_rx: &mut mpsc::UnboundedReceiver<WebRtcEvent>,
    meter: &mut StatsMeter,
    control: &CastControl,
    status: &mpsc::UnboundedSender<&'static str>,
) -> anyhow::Result<SessionOutcome> {
    let lost = |reason: &str| Ok(SessionOutcome::Lost(reason.to_string()));
    let mut every_second = tokio::time::interval(std::time::Duration::from_secs(1));
    every_second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if control.is_stopped() {
            info!("OpenPlay casting stopped by user");
            return Err(anyhow::anyhow!("Casting stopped by user"));
        }

        tokio::select! {
            event = webrtc_rx.recv() => {
                let Some(event) = event else {
                    return Err(anyhow::anyhow!("WebRTC event channel closed"));
                };
                match event {
                    WebRtcEvent::LocalDescription { kind, sdp } => {
                        if kind != SdpKind::Offer {
                            warn!(?kind, "Sender produced a description that is not an offer");
                            continue;
                        }
                        if outgoing.send(SignalingMessage::SdpOffer { sdp }).await.is_err() {
                            return lost("Receiver closed the connection");
                        }
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        let message = SignalingMessage::IceCandidate {
                            candidate,
                            sdp_mid: None,
                            sdp_mline_index: Some(sdp_mline_index),
                        };
                        if outgoing.send(message).await.is_err() {
                            return lost("Receiver closed the connection");
                        }
                    }
                    WebRtcEvent::IceGatheringComplete => {
                        if outgoing.send(SignalingMessage::IceComplete).await.is_err() {
                            return lost("Receiver closed the connection");
                        }
                    }
                    WebRtcEvent::Connected => {
                        info!("Media session connected — streaming");
                        control.mark_streaming();
                        let _ = status.send(STATUS_STREAMING);
                    }
                    WebRtcEvent::Disconnected => return lost("Media session disconnected"),
                    WebRtcEvent::Failed(reason) => {
                        return lost(&reason);
                    }
                }
            }

            message = incoming.recv() => match message {
                Some(SignalingMessage::SdpAnswer { sdp }) => {
                    peer.set_remote_description(SdpKind::Answer, &sdp)
                        .map_err(|e| anyhow::anyhow!("Receiver sent an unusable answer: {e}"))?;
                }
                Some(SignalingMessage::IceCandidate { candidate, sdp_mline_index, .. }) => {
                    peer.add_ice_candidate(sdp_mline_index.unwrap_or(0), &candidate);
                }
                Some(SignalingMessage::IceComplete) => {
                    debug!("Receiver finished gathering ICE candidates");
                }
                Some(SignalingMessage::BitrateHint { target_kbps, reason }) => {
                    // Never above what we started at, never below a usable
                    // stream, whatever the receiver asks.
                    let floor = openplay_common::MIN_BITRATE_KBPS;
                    let kbps = target_kbps.clamp(floor, ceiling_kbps.max(floor));
                    info!(target_kbps, kbps, ?reason, "Receiver asked for a new bitrate");
                    pipeline.set_bitrate(kbps);
                }
                Some(SignalingMessage::Pong { timestamp_ms, .. }) => {
                    meter.round_trip_ms = Some(now_millis().saturating_sub(timestamp_ms));
                }
                Some(SignalingMessage::SessionEnd { reason }) => {
                    info!(?reason, "Receiver ended the session");
                    return match reason {
                        SessionEndReason::NetworkLost | SessionEndReason::Timeout => {
                            lost("Receiver lost the connection")
                        }
                        SessionEndReason::UserStopped | SessionEndReason::Error => {
                            Ok(SessionOutcome::Ended)
                        }
                    };
                }
                Some(other) => {
                    debug!(msg = ?std::mem::discriminant(&other), "Unhandled signaling message");
                }
                None => return lost("Receiver closed the connection"),
            },

            _ = every_second.tick() => {
                control.set_stats(Some(meter.sample()));
                // No problem if a ping is lost, the next one goes after one second.
                let _ = outgoing.try_send(SignalingMessage::Ping {
                    timestamp_ms: now_millis(),
                });
            }

            _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
        }
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Converts the pipeline's running totals into per-second values.
struct StatsMeter {
    counters: Arc<StreamCounters>,
    encoder: &'static str,
    last: (std::time::Instant, u64, u64, u64),
    round_trip_ms: Option<u64>,
}

impl StatsMeter {
    fn new(counters: Arc<StreamCounters>, encoder: &'static str) -> Self {
        Self {
            last: (std::time::Instant::now(), 0, 0, 0),
            counters,
            encoder,
            round_trip_ms: None,
        }
    }

    fn sample(&mut self) -> CastStats {
        let now = (
            std::time::Instant::now(),
            self.counters.frames(),
            self.counters.video_bytes(),
            self.counters.audio_bytes(),
        );
        let seconds = now.0.duration_since(self.last.0).as_secs_f32().max(0.001);
        let per_second = |new: u64, old: u64| new.saturating_sub(old) as f32 / seconds;
        let stats = CastStats {
            encoder: self.encoder,
            fps: per_second(now.1, self.last.1),
            video_kbps: per_second(now.2, self.last.2) * 8.0 / 1000.0,
            audio_kbps: per_second(now.3, self.last.3) * 8.0 / 1000.0,
            round_trip_ms: self.round_trip_ms,
        };
        self.last = now;
        stats
    }
}
