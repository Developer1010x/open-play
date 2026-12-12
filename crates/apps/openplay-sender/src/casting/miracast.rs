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
    status_callback("Starting screen capture...");

    let capture = match CaptureSession::start().await {
        Ok(c) => c,
        Err(e) => {
            error!(%e, "Screen capture failed");
            status_callback(&format!("Capture failed: {e}"));
            return;
        }
    };

    let capture_config = make_capture_config(&capture, framerate);

    status_callback("Connecting via Miracast...");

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

    match result {
        Ok(Ok(())) => status_callback("Casting ended"),
        Ok(Err(e)) => {
            let msg = e.to_string();
            if msg.contains("stopped by user") {
                status_callback("Casting stopped");
            } else {
                error!(%e, "Miracast casting failed");
                status_callback(&format!("Casting failed: {e}"));
            }
        }
        Err(e) => {
            if e.is_cancelled() {
                status_callback("Casting stopped");
            } else {
                error!(%e, "Miracast task panicked");
                status_callback(&format!("Casting error: {e}"));
            }
        }
    }
}

// ─── Miracast P2P (Wi-Fi Direct, Linux only) ──────────────────────────────────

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
    status_callback("Starting screen capture...");

    let capture = match CaptureSession::start().await {
        Ok(c) => c,
        Err(e) => {
            error!(%e, "Screen capture failed");
            status_callback(&format!("Capture failed: {e}"));
            return;
        }
    };

    let capture_config = make_capture_config(&capture, framerate);

    let mac = peer_mac.to_string();

    status_callback("Forming Wi-Fi Direct P2P group...");

    let result = tokio_handle
        .spawn(async move {
            run_miracast_p2p_pipeline(&mac, capture_config, bitrate_kbps, force_sw_encode, control)
                .await
        })
        .await;

    match result {
        Ok(Ok(())) => status_callback("Casting ended"),
        Ok(Err(e)) => {
            error!(%e, "P2P Miracast casting failed");
            status_callback(&format!("Casting failed: {e}"));
        }
        Err(e) => {
            error!(%e, "P2P Miracast task panicked");
            status_callback(&format!("Casting error: {e}"));
        }
    }
}

async fn run_miracast_pipeline(
    sink_addr: SocketAddr,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    control: CastControl,
) -> anyhow::Result<()> {
    let encoder_type = select_encoder(force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for Miracast"
    );

    info!(%sink_addr, "Starting Miracast WFD negotiation");
    let mut session = MiracastSession::start(sink_addr)
        .await
        .map_err(|e| anyhow::anyhow!("Miracast session failed: {e}"))?;

    let (_width, _height, _fps, rtp_port, rtp_addr) = match session.events().recv().await {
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
    let pipeline = MiracastSenderPipeline::new(
        &capture_config,
        encoder_type,
        bitrate_kbps,
        &sink_ip,
        rtp_port,
    )?;

    pipeline.start()?;
    control.mark_streaming();
    info!("Miracast pipeline started — streaming to {sink_ip}:{rtp_port}");

    loop {
        if control.is_stopped() {
            info!("Miracast casting stopped by user");
            break;
        }
        tokio::select! {
            event = session.events().recv() => {
                match event {
                    Some(MiracastEvent::Ended(err)) => {
                        if let Some(e) = err { warn!(%e, "Miracast ended with error"); }
                        break;
                    }
                    None => break,
                    _ => {}
                }
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }
    }

    pipeline.stop()?;
    info!("Miracast casting ended");
    Ok(())
}

#[cfg(target_os = "linux")]
async fn run_miracast_p2p_pipeline(
    peer_mac: &str,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    control: CastControl,
) -> anyhow::Result<()> {
    let encoder_type = select_encoder(force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for P2P Miracast"
    );

    let mut session = MiracastSession::start_wifi_direct(peer_mac, 7236)
        .await
        .map_err(|e| anyhow::anyhow!("P2P Miracast session failed: {e}"))?;

    let (_w, _h, _fps, rtp_port, rtp_addr) = match session.events().recv().await {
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
    let pipeline = MiracastSenderPipeline::new(
        &capture_config,
        encoder_type,
        bitrate_kbps,
        &sink_ip,
        rtp_port,
    )?;
    pipeline.start()?;
    control.mark_streaming();

    loop {
        if control.is_stopped() {
            break;
        }
        tokio::select! {
            event = session.events().recv() => {
                match event {
                    Some(MiracastEvent::Ended(_)) | None => break,
                    _ => {}
                }
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }
    }

    pipeline.stop()?;
    Ok(())
}
