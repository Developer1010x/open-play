//! Casting to a Miracast sink.

use super::*;

/// `sink_addr` has the port with which the receiver was discovered or added.
/// Earlier this took only an `IpAddr` and put a hardcoded 7236, so the port of a
/// manually added sink was silently lost.
pub async fn start_miracast_cast(
    sink_addr: SocketAddr,
    bitrate_kbps: u32,
    framerate: u32,
    force_sw_encode: bool,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    let Some((_capture, capture_config)) =
        start_capture_or_report(framerate, &status_callback).await
    else {
        return;
    };

    status_callback("Connecting via Miracast...");

    let stop = control.clone();
    let result = tokio_handle
        .spawn(async move {
            run_miracast_pipeline(
                sink_addr,
                capture_config,
                bitrate_kbps,
                force_sw_encode,
                control,
            )
            .await
        })
        .await;

    report_result(result, &stop, &status_callback);
}

// ─── Miracast P2P (Wi-Fi Direct, Linux only) ──────────────────────────────────

/// Casts to a Miracast sink over Wi-Fi Direct, found by its device address (Linux only).
#[cfg(target_os = "linux")]
pub async fn start_miracast_p2p_cast(
    peer_mac: &str,
    bitrate_kbps: u32,
    framerate: u32,
    force_sw_encode: bool,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    let Some((_capture, capture_config)) =
        start_capture_or_report(framerate, &status_callback).await
    else {
        return;
    };

    let mac = peer_mac.to_string();

    status_callback("Forming Wi-Fi Direct P2P group...");

    let stop = control.clone();
    let result = tokio_handle
        .spawn(async move {
            run_miracast_p2p_pipeline(&mac, capture_config, bitrate_kbps, force_sw_encode, control)
                .await
        })
        .await;

    report_result(result, &stop, &status_callback);
}

async fn run_miracast_pipeline(
    sink_addr: SocketAddr,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    control: CastControl,
) -> anyhow::Result<Option<String>> {
    let encoder_type = select_encoder(force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for Miracast"
    );

    info!(%sink_addr, "Starting Miracast WFD negotiation");
    let mut session = unless_stopped(&control, MiracastSession::start(sink_addr))
        .await?
        .map_err(|e| anyhow::anyhow!("Miracast session failed: {e}"))?;

    let (width, height, fps, rtp_port, rtp_addr) =
        match unless_stopped(&control, session.events().recv()).await? {
            Some(MiracastEvent::Ready {
                width,
                height,
                fps,
                rtp_port,
                sink_addr,
            }) => {
                info!(
                    width,
                    height, fps, rtp_port, "Miracast negotiation complete"
                );
                (width, height, fps, rtp_port, sink_addr)
            }
            Some(MiracastEvent::Ended(Some(e))) => {
                return Err(anyhow::anyhow!("Miracast negotiation failed: {e}"));
            }
            _ => return Err(anyhow::anyhow!("Miracast session closed unexpectedly")),
        };

    let sink_ip = rtp_addr.ip().to_string();
    let pipeline = MiracastSenderPipeline::new_negotiated(
        &capture_config,
        encoder_type,
        bitrate_kbps,
        &sink_ip,
        rtp_port,
        Some((width, height, fps)),
    )?;

    pipeline.start()?;
    control.mark_streaming();
    info!("Miracast pipeline started — streaming to {sink_ip}:{rtp_port}");

    let ended = stream_until_done(&mut session, &control).await;

    pipeline.stop()?;
    info!("Miracast casting ended");
    Ok(ended)
}

/// Waits while the cast runs. Stop is noticed within 250 ms. Returns why the sink
/// ended the cast, if it did with an error, so the user can see it.
async fn stream_until_done(session: &mut MiracastSession, control: &CastControl) -> Option<String> {
    loop {
        if control.is_stopped() {
            info!(why = why_stopped(control), "Miracast cast is over");
            return None;
        }
        tokio::select! {
            event = session.events().recv() => {
                match event {
                    Some(MiracastEvent::Ended(err)) => {
                        return err.map(|e| {
                            warn!(%e, "Miracast ended with error");
                            e.to_string()
                        });
                    }
                    None => return None,
                    _ => {}
                }
            }
            _ = tokio::time::sleep(STOP_POLL) => {}
        }
    }
}

#[cfg(target_os = "linux")]
async fn run_miracast_p2p_pipeline(
    peer_mac: &str,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    control: CastControl,
) -> anyhow::Result<Option<String>> {
    let encoder_type = select_encoder(force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for P2P Miracast"
    );

    let mut session = unless_stopped(&control, MiracastSession::start_wifi_direct(peer_mac, 7236))
        .await?
        .map_err(|e| anyhow::anyhow!("P2P Miracast session failed: {e}"))?;

    let (width, height, fps, rtp_port, rtp_addr) =
        match unless_stopped(&control, session.events().recv()).await? {
            Some(MiracastEvent::Ready {
                width,
                height,
                fps,
                rtp_port,
                sink_addr,
            }) => (width, height, fps, rtp_port, sink_addr),
            Some(MiracastEvent::Ended(Some(e))) => {
                return Err(anyhow::anyhow!("P2P negotiation failed: {e}"));
            }
            _ => return Err(anyhow::anyhow!("P2P Miracast closed unexpectedly")),
        };

    let sink_ip = rtp_addr.ip().to_string();
    let pipeline = MiracastSenderPipeline::new_negotiated(
        &capture_config,
        encoder_type,
        bitrate_kbps,
        &sink_ip,
        rtp_port,
        Some((width, height, fps)),
    )?;
    pipeline.start()?;
    control.mark_streaming();

    let ended = stream_until_done(&mut session, &control).await;

    pipeline.stop()?;
    Ok(ended)
}
