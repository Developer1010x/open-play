//! Casting to an AirPlay receiver.

use super::*;

pub async fn start_airplay_cast(
    receiver_addr: SocketAddr,
    settings: CastSettings,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    let CastSettings {
        bitrate_kbps,
        framerate,
        force_sw_encode,
        display_name,
        ..
    } = settings;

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
    let width = capture_config.width;
    let height = capture_config.height;

    info!(width, height, "Capture session started");
    status_callback("Connecting to AirPlay receiver...");

    let result = tokio_handle
        .spawn(async move {
            run_airplay_pipeline(
                receiver_addr,
                capture_config,
                bitrate_kbps,
                force_sw_encode,
                display_name,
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
                error!(%e, "AirPlay casting failed");
                status_callback(&format!("Casting failed: {e}"));
            }
        }
        Err(e) => {
            if e.is_cancelled() {
                status_callback("Casting stopped");
            } else {
                error!(%e, "AirPlay task panicked");
                status_callback(&format!("Casting error: {e}"));
            }
        }
    }
}

async fn run_airplay_pipeline(
    receiver_addr: SocketAddr,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    display_name: String,
    control: CastControl,
) -> anyhow::Result<()> {
    let encoder_type = select_encoder(force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for AirPlay"
    );

    let pipeline = AirPlaySenderPipeline::new(&capture_config, encoder_type, bitrate_kbps)?;

    let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(32);

    pipeline.appsink().set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |appsink| {
                let sample = appsink
                    .pull_sample()
                    .map_err(|_| gstreamer::FlowError::Eos)?;
                let buffer = sample.buffer().ok_or(gstreamer::FlowError::Error)?;
                let map = buffer
                    .map_readable()
                    .map_err(|_| gstreamer::FlowError::Error)?;
                let data = map.as_slice().to_vec();
                let _ = frame_tx.try_send(data);
                Ok(gstreamer::FlowSuccess::Ok)
            })
            .build(),
    );

    let (width, height, framerate) = (
        capture_config.width,
        capture_config.height,
        capture_config.framerate,
    );
    info!(%receiver_addr, width, height, "Starting AirPlay session");
    let mut session = AirPlaySession::start(receiver_addr, width, height, framerate, &display_name)
        .await
        .map_err(|e| anyhow::anyhow!("AirPlay session start failed: {e}"))?;

    match session.events().recv().await {
        Some(AirPlayEvent::Ready) => info!("AirPlay session ready"),
        Some(AirPlayEvent::Ended(Some(e))) => {
            return Err(anyhow::anyhow!("AirPlay setup failed: {e}"));
        }
        _ => return Err(anyhow::anyhow!("AirPlay session closed unexpectedly")),
    }

    pipeline.start()?;
    control.mark_streaming();
    info!("AirPlay pipeline started — streaming");

    let mut sent_codec_data = false;
    let mut frame_count: u64 = 0;

    while let Some(data) = frame_rx.recv().await {
        if control.is_stopped() {
            info!("AirPlay casting stopped by user");
            break;
        }
        if data.is_empty() {
            continue;
        }
        if !sent_codec_data {
            if let Some(sps_pps) = extract_sps_pps(&data) {
                if let Err(e) = session.send_codec_data(sps_pps).await {
                    error!(%e, "Failed to send codec data");
                    break;
                }
                sent_codec_data = true;
            }
        }
        if let Err(e) = session.send_video_frame(data).await {
            error!(%e, "Failed to send video frame");
            break;
        }
        frame_count += 1;
        if frame_count.is_multiple_of(300) {
            info!(frame_count, "AirPlay streaming...");
        }
    }

    info!(frame_count, "AirPlay casting ended");
    pipeline.stop()?;
    let _ = session.stop().await;
    Ok(())
}

// ─── H.264 NALU helpers ───────────────────────────────────────────────────────

fn extract_sps_pps(data: &[u8]) -> Option<Vec<u8>> {
    let mut sps: Option<&[u8]> = None;
    let mut pps: Option<&[u8]> = None;
    let nalu_positions = find_nalu_starts(data);

    for i in 0..nalu_positions.len() {
        let start = nalu_positions[i];
        let end = if i + 1 < nalu_positions.len() {
            nalu_positions[i + 1]
        } else {
            data.len()
        };
        let nalu = &data[start..end];
        let header_offset = if nalu.starts_with(&[0, 0, 0, 1]) {
            4
        } else if nalu.starts_with(&[0, 0, 1]) {
            3
        } else {
            continue;
        };
        if header_offset >= nalu.len() {
            continue;
        }
        match nalu[header_offset] & 0x1F {
            7 => sps = Some(nalu),
            8 => pps = Some(nalu),
            _ => {}
        }
    }

    match (sps, pps) {
        (Some(s), Some(p)) => {
            let mut result = Vec::with_capacity(s.len() + p.len());
            result.extend_from_slice(s);
            result.extend_from_slice(p);
            Some(result)
        }
        (Some(s), None) => Some(s.to_vec()),
        _ => None,
    }
}

fn find_nalu_starts(data: &[u8]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 2 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                starts.push(i);
                i += 3;
                continue;
            } else if i + 3 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push(i);
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_both_kinds_of_nalu_start_codes() {
        let data = [
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e, 0x00, 0x00, 0x00, 0x01, 0x68, 0xce,
            0x38, 0x80,
        ];
        assert_eq!(find_nalu_starts(&data), vec![0, 8]);
    }
}
