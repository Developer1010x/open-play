//! Casting to an AirPlay receiver.

use super::*;

/// Casts the screen to the AirPlay receiver at `receiver_addr` until the cast ends.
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

    let Some((_capture, capture_config)) =
        start_capture_or_report(framerate, &status_callback).await
    else {
        return;
    };
    info!(
        width = capture_config.width,
        height = capture_config.height,
        "Capture session started"
    );
    status_callback("Connecting to AirPlay receiver...");

    let stop = control.clone();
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

    report_result(result, &stop, &status_callback);
}

async fn run_airplay_pipeline(
    receiver_addr: SocketAddr,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    display_name: String,
    control: CastControl,
) -> anyhow::Result<Option<String>> {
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
    let mut session = unless_stopped(
        &control,
        AirPlaySession::start(receiver_addr, width, height, framerate, &display_name),
    )
    .await?
    .map_err(|e| anyhow::anyhow!("AirPlay session start failed: {e}"))?;

    // Stop must work while connecting too, so wait for Ready in 250 ms slices.
    let ready = unless_stopped(&control, session.events().recv()).await;
    match ready {
        Ok(Some(AirPlayEvent::Ready)) => info!("AirPlay session ready"),
        Ok(Some(AirPlayEvent::Ended(Some(e)))) => {
            return Err(anyhow::anyhow!("AirPlay setup failed: {e}"));
        }
        Ok(_) => return Err(anyhow::anyhow!("AirPlay session closed unexpectedly")),
        Err(stopped) => {
            let _ = session.stop().await;
            return Err(stopped);
        }
    }

    pipeline.start()?;
    control.mark_streaming();
    info!("AirPlay pipeline started — streaming");

    let mut sent_codec_data = false;
    let mut frame_count: u64 = 0;

    let mut ended = None;
    let mut tick = tokio::time::interval(STOP_POLL);
    loop {
        // Stop and the receiver leaving are looked at even when no frame comes,
        // which is why this is a select and not `while let Some(..) = recv()`.
        let data = tokio::select! {
            data = frame_rx.recv() => match data {
                Some(data) => data,
                None => break,
            },
            event = session.events().recv() => {
                match event {
                    Some(AirPlayEvent::Ended(Some(e))) => ended = Some(e.to_string()),
                    Some(AirPlayEvent::Ended(None)) | None => {}
                    Some(AirPlayEvent::Ready) => continue,
                }
                break;
            }
            _ = tick.tick() => {
                if control.is_stopped() {
                    info!(why = why_stopped(&control), "AirPlay cast is over");
                    break;
                }
                continue;
            }
        };
        if control.is_stopped() {
            info!(why = why_stopped(&control), "AirPlay cast is over");
            break;
        }
        if data.is_empty() {
            continue;
        }
        if !sent_codec_data {
            if let Some(sps_pps) = extract_sps_pps(&data) {
                if let Err(e) = session.send_codec_data(sps_pps).await {
                    error!(%e, "Failed to send codec data");
                    ended = Some(format!("could not send video: {e}"));
                    break;
                }
                sent_codec_data = true;
            }
        }
        if let Err(e) = session.send_video_frame(data).await {
            error!(%e, "Failed to send video frame");
            ended = Some(format!("could not send video: {e}"));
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
    Ok(ended)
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
