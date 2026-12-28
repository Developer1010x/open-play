//! Sound only: this computer's sound to an AirPlay TV or speaker (RAOP).
//!
//! The sound comes from `pulsesrc` on the default output's monitor, so this
//! works on Linux only; on other systems the pipeline fails with that reason,
//! and the UI does not offer the option there.
//!
//! Before connecting we look up the receiver's `_raop._tcp` record. It gives
//! the audio port (not always the AirPlay port) and what the receiver needs
//! (`et`, `pw`, `sf`), so a receiver that wants FairPlay, a password or pairing
//! is turned away with a reason instead of failing halfway. A receiver that
//! does not answer the lookup is tried unencrypted on its AirPlay port.

use std::time::Duration;

use super::*;
use openplay_airplay::raop::crypto::RsaPublicKey;
use openplay_airplay::raop::receiver_txt::{choose_encryption, AudioEncryption};
use openplay_airplay::raop::{RaopConfig, RaopEncryption, RaopSession};
use openplay_discovery::{find_raop_service, RaopServiceInfo};
use openplay_pipeline::AirPlayAudioPipeline;

/// How long to wait for the `_raop._tcp` answer.
const RAOP_LOOKUP: Duration = Duration::from_secs(3);
/// How long to wait for FLUSH and TEARDOWN after Stop.
const TEARDOWN_WAIT: Duration = Duration::from_secs(3);

/// The AirPlay receiver to send sound to.
#[derive(Debug, Clone)]
pub struct AirPlayAudioTarget {
    /// The `_airplay._tcp` address. Used as it is if there is no `_raop._tcp`
    /// record.
    pub addr: SocketAddr,
    /// AirPlay `deviceid`, which names the `_raop._tcp` record. Empty for a
    /// receiver added by hand.
    pub device_id: String,
}

/// Where and how to send, from the target and its `_raop._tcp` record if any.
fn plan(target: &AirPlayAudioTarget, raop: Option<&RaopServiceInfo>) -> Result<RaopConfig, String> {
    let Some(raop) = raop else {
        return Ok(RaopConfig {
            receiver: target.addr,
            encryption: RaopEncryption::Clear,
            initial_volume_percent: None,
        });
    };
    let encryption = match choose_encryption(&raop.txt).map_err(|r| r.to_string())? {
        AudioEncryption::Clear => RaopEncryption::Clear,
        AudioEncryption::Rsa => RaopEncryption::Rsa(RsaPublicKey::apple_raop()),
    };
    Ok(RaopConfig {
        // Same device, so the address we already reach it on.
        receiver: SocketAddr::new(target.addr.ip(), raop.port),
        encryption,
        // The receiver keeps its own volume; we do not change it unasked.
        initial_volume_percent: None,
    })
}

/// Sends this computer's sound to an AirPlay receiver until the cast ends.
pub async fn start_airplay_audio_cast(
    target: AirPlayAudioTarget,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    status_callback("Looking for the receiver's sound service...");
    let raop = if target.device_id.is_empty() {
        None
    } else {
        let device_id = target.device_id.clone();
        match tokio_handle
            .spawn_blocking(move || find_raop_service(&device_id, RAOP_LOOKUP))
            .await
        {
            Ok(Ok(found)) => found,
            Ok(Err(e)) => {
                warn!(%e, "AirPlay audio service lookup failed");
                None
            }
            Err(e) => {
                warn!(%e, "AirPlay audio service lookup task failed");
                None
            }
        }
    };
    if raop.is_none() {
        info!("No _raop._tcp record; trying unencrypted on the AirPlay port");
    }
    let config = match plan(&target, raop.as_ref()) {
        Ok(c) => c,
        Err(why) => {
            status_callback(&format!("Sound failed: {why}"));
            return;
        }
    };

    status_callback("Connecting to AirPlay receiver for sound...");
    let result = tokio_handle
        .spawn(async move { run_airplay_audio(config, control).await })
        .await;
    match result {
        Ok(Ok(())) => status_callback("Sound ended"),
        Ok(Err(e)) => {
            error!(%e, "AirPlay sound failed");
            status_callback(&format!("Sound failed: {e}"));
        }
        Err(e) => {
            error!(%e, "AirPlay sound task failed");
            status_callback(&format!("Sound error: {e}"));
        }
    }
}

async fn run_airplay_audio(config: RaopConfig, control: CastControl) -> anyhow::Result<()> {
    // Before connecting, so a machine without sound capture fails at once.
    let pipeline = AirPlayAudioPipeline::new().context("cannot capture this computer's sound")?;

    let (pcm_tx, mut pcm_rx) = mpsc::channel::<Vec<u8>>(64);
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
                // Full means the network is behind: drop, never block capture.
                let _ = pcm_tx.try_send(map.as_slice().to_vec());
                Ok(gstreamer::FlowSuccess::Ok)
            })
            .build(),
    );

    info!(receiver = %config.receiver, "Starting AirPlay audio session");
    let mut session = RaopSession::start(config);
    match session.events().recv().await {
        Some(AirPlayEvent::Ready) => {}
        Some(AirPlayEvent::Ended(Some(e))) => return Err(e.into()),
        _ => anyhow::bail!("the receiver closed the session"),
    }

    pipeline.start()?;
    control.mark_streaming();
    info!("AirPlay audio streaming");

    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let outcome = loop {
        tokio::select! {
            pcm = pcm_rx.recv() => match pcm {
                Some(pcm) => {
                    if session.send_pcm(pcm).await.is_err() {
                        break Err(anyhow::anyhow!("the session closed"));
                    }
                }
                None => break Ok(()),
            },
            event = session.events().recv() => match event {
                Some(AirPlayEvent::Ended(Some(e))) => break Err(e.into()),
                Some(AirPlayEvent::Ready) => {}
                _ => break Ok(()),
            },
            _ = tick.tick() => {
                if control.is_stopped() {
                    break Ok(());
                }
            }
        }
    };

    if let Err(e) = pipeline.stop() {
        warn!(%e, "Could not stop the sound pipeline");
    }
    if session.stop().await.is_ok() {
        // Give FLUSH and TEARDOWN a moment, so the receiver lets go at once.
        let _ = tokio::time::timeout(TEARDOWN_WAIT, session.events().recv()).await;
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> AirPlayAudioTarget {
        AirPlayAudioTarget {
            addr: "192.168.1.20:7000".parse().unwrap(),
            device_id: "58:55:CA:1A:E2:88".into(),
        }
    }

    fn raop(port: u16, txt: &[(&str, &str)]) -> RaopServiceInfo {
        RaopServiceInfo {
            fullname: "5855CA1AE288@TV._raop._tcp.local.".into(),
            addresses: vec![],
            port,
            txt: txt
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn without_raop_record_tries_clear_on_airplay_port() {
        let c = plan(&target(), None).unwrap();
        assert_eq!(c.receiver, target().addr);
        assert!(matches!(c.encryption, RaopEncryption::Clear));
        assert_eq!(c.initial_volume_percent, None);
    }

    #[test]
    fn raop_record_gives_port_and_encryption() {
        let c = plan(&target(), Some(&raop(49152, &[("et", "0,3,5")]))).unwrap();
        assert_eq!(c.receiver, "192.168.1.20:49152".parse().unwrap());
        assert!(matches!(c.encryption, RaopEncryption::Clear));

        let c = plan(&target(), Some(&raop(5000, &[("et", "1")]))).unwrap();
        assert!(matches!(c.encryption, RaopEncryption::Rsa(_)));
    }

    #[test]
    fn fairplay_only_receiver_is_refused_with_reason() {
        let why = plan(&target(), Some(&raop(7000, &[("et", "3,5")]))).unwrap_err();
        assert!(why.contains("FairPlay"), "{why}");
    }
}
