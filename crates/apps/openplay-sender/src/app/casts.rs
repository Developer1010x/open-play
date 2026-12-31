//! Starting, polling and stopping casts from the window: which cast may start,
//! the route to an OpenPlay receiver, and the status each cast reports.
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use openplay_common::MAX_SCREENS;
#[cfg(target_os = "linux")]
use tracing::warn;

use super::{errors, Cast, SenderApp};
use crate::casting::{
    start_airplay_audio_cast, start_airplay_cast, start_miracast_cast, start_openplay_cast,
    AirPlayAudioTarget, CastRoute, CastSettings, OpenPlayTarget,
};
use crate::control::CastControl;
use crate::receiver_list::{DiscoveredReceiver, Protocol};

/// Why another cast cannot be started now, if it cannot.
///
/// AirPlay and Miracast listen on a fixed port of this computer, so only one of
/// each can run.
pub(super) fn why_not(
    active: &[(&str, Protocol)],
    key: &str,
    protocol: Protocol,
) -> Option<&'static str> {
    if active.iter().any(|(k, _)| *k == key) {
        return Some("You are already sharing or sending files to this screen.");
    }
    if active.len() >= MAX_SCREENS as usize {
        return Some("You cannot share to more screens at one time. Stop one of them first.");
    }
    if protocol != Protocol::OpenPlay && active.iter().any(|(_, p)| *p == protocol) {
        return Some("You can share to one TV of this kind at a time. Stop the other one first.");
    }
    None
}

/// Whether files can be sent to this receiver with no cast ("Quick Send").
///
/// Only an OpenPlay receiver takes files. One reached through a relay is left
/// out: its ID works once, and it was typed for a cast.
pub(super) fn offers_quick_send(receiver: &DiscoveredReceiver) -> bool {
    matches!(
        receiver,
        DiscoveredReceiver::OpenPlay(_) | DiscoveredReceiver::ManualOpenPlay { .. }
    )
}

/// Whether a helper program on this computer may see this receiver and ask to
/// send files to it. It must have been found on the network, with an address
/// and a certificate to pin: one added by address is the person's own entry,
/// and is not pinned.
fn offers_local_send(receiver: &DiscoveredReceiver) -> bool {
    matches!(receiver, DiscoveredReceiver::OpenPlay(_)) && openplay_route(receiver).is_ok()
}

/// How to get to an OpenPlay receiver, or why we cannot.
fn openplay_route(receiver: &DiscoveredReceiver) -> Result<CastRoute, &'static str> {
    if let DiscoveredReceiver::ReachOpenPlay { target, .. } = receiver {
        return Ok(target.clone().into());
    }
    let addrs = receiver.addrs();
    if addrs.is_empty() {
        return Err("Receiver has no reachable address");
    }
    // A discovered receiver must publish its fingerprint. Only one added by hand can
    // connect without pinning.
    let fingerprint = match receiver {
        DiscoveredReceiver::ManualOpenPlay { .. } => None,
        _ => match receiver.fingerprint().filter(|f| !f.is_empty()) {
            Some(fingerprint) => Some(fingerprint.to_string()),
            None => {
                return Err(
                    "Receiver did not publish a certificate fingerprint, cannot connect safely",
                )
            }
        },
    };
    Ok(OpenPlayTarget { addrs, fingerprint }.into())
}

/// Takes in the status messages of one cast. Returns `true` when it is over.
fn poll_cast(cast: &mut Cast) -> bool {
    loop {
        match cast.status_rx.try_recv() {
            Ok(msg) => {
                let lower = msg.to_lowercase();
                let done = ["ended", "failed", "stopped", "error"]
                    .iter()
                    .any(|word| lower.contains(word));
                cast.status = msg;
                if done {
                    if cast.control.is_expired() {
                        cast.status = "Casting ended: time limit reached".to_string();
                    }
                    return true;
                }
            }
            Err(std_mpsc::TryRecvError::Empty) => return false,
            // The cast thread is gone without a final status (it panicked or
            // returned early). Without this the card and the receiver's slot
            // would stay for ever.
            Err(std_mpsc::TryRecvError::Disconnected) => {
                cast.status = if cast.files_only {
                    "Quick Send ended unexpectedly"
                } else {
                    "Casting ended unexpectedly"
                }
                .to_string();
                return true;
            }
        }
    }
}

impl SenderApp {
    pub(super) fn poll_status(&mut self) {
        let mut finished = Vec::new();
        for (index, cast) in self.casts.iter_mut().enumerate() {
            if poll_cast(cast) {
                finished.push(index);
            }
        }
        for index in finished.into_iter().rev() {
            let cast = self.casts.remove(index);
            match errors::over(&cast.name, &cast.status) {
                errors::Over::News(news) => self.status = news,
                errors::Over::Problem(problem) => self.tell(problem),
            }
        }
        #[cfg(target_os = "linux")]
        if self.casts.is_empty() {
            self.resume_p2p_discovery();
        }
        // Runs every frame, so every way a cast starts or ends gets here.
        self.dnd
            .set_casting(self.config.do_not_disturb_while_casting && self.is_casting());
        self.awake.set_casting(!self.casts.is_empty());
    }
    /// Pauses the Wi-Fi Direct Find scan during a cast which does not need it.
    ///
    /// Find takes the radio away from its channel. On the LAN this shows as latency
    /// spikes, and during connect as `No route to host`. All protocols other than
    /// Wi-Fi Direct P2P use the same interface, so all of them need the scan off.
    #[cfg(target_os = "linux")]
    fn pause_p2p_discovery(&mut self) {
        if self.p2p_discovery_paused {
            return;
        }
        self.p2p_discovery_paused = true;
        self.tokio_rt.spawn(async {
            if let Err(e) = openplay_miracast::wifi_direct::pause_discovery().await {
                warn!("Could not pause Wi-Fi Direct discovery: {e}");
            }
        });
    }

    /// Restarts the Find scan paused by [`Self::pause_p2p_discovery`], so that
    /// peers show up again after the cast.
    #[cfg(target_os = "linux")]
    fn resume_p2p_discovery(&mut self) {
        if !self.p2p_discovery_paused {
            return;
        }
        self.p2p_discovery_paused = false;
        self.tokio_rt.spawn(async {
            if let Err(e) = openplay_miracast::wifi_direct::resume_discovery().await {
                warn!("Could not resume Wi-Fi Direct discovery: {e}");
            }
        });
    }

    pub(super) fn start_cast(&mut self, receiver: DiscoveredReceiver) {
        // A refusal is shown by the function itself.
        let _ = self.start(receiver, None);
    }

    /// Quick Send without a cast: a session that carries only `paths`, and
    /// is over when they are sent. The receiver asks its user as for a cast.
    ///
    /// The session just begun, or why there is none, which is also shown in
    /// the window.
    pub fn start_quick_send(
        &mut self,
        receiver: DiscoveredReceiver,
        paths: Vec<PathBuf>,
    ) -> Result<CastControl, String> {
        let raw = if paths.is_empty() {
            "There are no files to send"
        } else if !offers_quick_send(&receiver) {
            "Files can be sent only to an OpenPlay receiver on this network"
        } else {
            return self.start(receiver, Some(paths));
        };
        self.tell(errors::problem(receiver.display_name(), raw));
        Err(raw.to_string())
    }

    /// The receivers a helper program on this computer may be told about: found
    /// on this network, and ready to be connected to with their certificate
    /// pinned. Not those added by address, and none behind a relay.
    pub fn local_send_receivers(&self) -> Vec<DiscoveredReceiver> {
        self.receiver_keys
            .iter()
            .filter_map(|key| self.receivers.get(key))
            .filter(|r| offers_local_send(r))
            .cloned()
            .collect()
    }

    /// Whether the session that `control` belongs to is still running.
    pub fn is_running(&self, control: &CastControl) -> bool {
        self.casts.iter().any(|c| c.control.is_same(control))
    }

    /// The runtime the casts run on, for what else the PC app has to run.
    pub fn runtime(&self) -> tokio::runtime::Handle {
        self.tokio_rt.handle().clone()
    }

    /// Starts a cast, or with `files` a session for those files only. Returns
    /// its handle, or why it could not be started, which is also shown in the
    /// window.
    fn start(
        &mut self,
        receiver: DiscoveredReceiver,
        files: Option<Vec<PathBuf>>,
    ) -> Result<CastControl, String> {
        let files_only = files.is_some();
        // P2P cast needs Find running for GO negotiation, all other casts get
        // disturbed by it. So decide before building any pipeline.
        #[cfg(target_os = "linux")]
        if !receiver.is_wifi_direct() {
            self.pause_p2p_discovery();
        }

        let key = receiver.key();
        let active: Vec<(&str, Protocol)> = self
            .casts
            .iter()
            .map(|c| (c.key.as_str(), c.protocol))
            .collect();
        if let Some(reason) = why_not(&active, &key, receiver.protocol()) {
            self.status = reason.to_string();
            return Err(reason.to_string());
        }

        let (bitrate, fps) = self.quality.settings(&self.config);
        let force_sw = self.config.force_sw_encode;
        let settings = CastSettings {
            bitrate_kbps: bitrate,
            framerate: fps,
            force_sw_encode: force_sw,
            display_name: self.config.display_name.clone(),
            // A shortcut can switch it on where the box is not shown. A cast with it
            // would only fail there.
            share_audio: self.share_audio && openplay_pipeline::system_audio_supported(),
            crop: self.crop,
            max_height: self.quality.max_height(),
            second_screen: self.second_screen,
            second_screen_size: self.second_screen_size.pixels(),
            // Only an OpenPlay cast takes it here: AirPlay has its own sound-only
            // path below, and Miracast has none.
            sound_only: self.sound_only
                && !files_only
                && cfg!(target_os = "linux")
                && receiver.protocol() == Protocol::OpenPlay,
            files_only,
        };
        // All casts must run on the app's own runtime, never one per cast. ashpd
        // caches its D-Bus connection for the whole process, and the task which reads
        // it dies with the runtime which created it. The next portal request would
        // then wait forever.
        let handle = self.tokio_rt.handle().clone();
        // The time limit is for sharing. Sending files shares nothing, and
        // ends by itself.
        let limit = (self.limit_enabled && !files_only)
            .then(|| Duration::from_secs(u64::from(self.limit_minutes) * 60));
        let control = CastControl::new(limit);
        // Chosen before there is a session: it takes them once it is up.
        if let Some(paths) = files {
            control.queue_files(paths);
        }
        control.set_compress_files(self.config.compress_files);
        // Unbounded, so a cast thread never waits for the window to be drawn.
        let (tx, status_rx) = std_mpsc::channel::<String>();
        self.casts.push(Cast {
            key,
            name: receiver.display_name().to_string(),
            protocol: receiver.protocol(),
            control: control.clone(),
            status: if files_only {
                "Connecting..."
            } else {
                "Starting capture..."
            }
            .to_string(),
            status_rx,
            code_input: String::new(),
            files_only,
        });
        self.status.clear();
        self.problem = None;
        self.show_top = true;

        let status_cb = move |msg: &str| {
            let _ = tx.send(msg.to_string());
        };

        let started = control.clone();
        match receiver.protocol() {
            Protocol::AirPlay => {
                let Some(addr) = receiver.addr() else {
                    return Err(self.fail_cast("Receiver has no reachable address"));
                };
                let rt_handle = handle.clone();
                if self.sound_only && cfg!(target_os = "linux") {
                    let device_id = match &receiver {
                        DiscoveredReceiver::AirPlay(info) => info.device_id.clone(),
                        _ => String::new(),
                    };
                    let target = AirPlayAudioTarget { addr, device_id };
                    std::thread::spawn(move || {
                        rt_handle
                            .block_on(start_airplay_audio_cast(target, handle, control, status_cb));
                    });
                } else {
                    std::thread::spawn(move || {
                        rt_handle.block_on(start_airplay_cast(
                            addr, settings, handle, control, status_cb,
                        ));
                    });
                }
            }
            Protocol::Miracast => {
                if receiver.is_wifi_direct() {
                    #[cfg(target_os = "linux")]
                    if let Some(mac) = receiver.wifi_direct_address() {
                        let mac = mac.to_string();
                        let rt_handle = handle.clone();
                        std::thread::spawn(move || {
                            rt_handle.block_on(crate::casting::start_miracast_p2p_cast(
                                &mac, bitrate, fps, force_sw, handle, control, status_cb,
                            ));
                        });
                    } else {
                        // No thread was started, so drop the card and let discovery
                        // run again (fail_cast does both).
                        return Err(self.fail_cast("Receiver has no Wi-Fi Direct address"));
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        return Err(self.fail_cast("Wi-Fi Direct P2P is only available on Linux"));
                    }
                } else if let Some(addr) = receiver.addr() {
                    let rt_handle = handle.clone();
                    std::thread::spawn(move || {
                        rt_handle.block_on(start_miracast_cast(
                            addr, bitrate, fps, force_sw, handle, control, status_cb,
                        ));
                    });
                } else {
                    return Err(self.fail_cast("Receiver has no reachable address"));
                }
            }
            Protocol::OpenPlay => {
                let target = match openplay_route(&receiver) {
                    Ok(target) => target,
                    Err(reason) => return Err(self.fail_cast(reason)),
                };
                control.set_via_internet(target.is_reach());
                let rt_handle = handle.clone();
                std::thread::spawn(move || {
                    rt_handle.block_on(start_openplay_cast(
                        target, settings, handle, control, status_cb,
                    ));
                });
            }
        }
        Ok(started)
    }

    /// Shows what went wrong at the top of the page, till it is read.
    pub(super) fn tell(&mut self, problem: openplay_ui::Problem) {
        self.status.clear();
        self.problem = Some(problem);
        self.show_top = true;
    }

    /// Drops the cast just added, which never got a thread, and shows why. Returns
    /// the reason too.
    ///
    /// Without this the window would show a cast which sends no status, with a
    /// Stop button which does nothing.
    fn fail_cast(&mut self, reason: &str) -> String {
        let name = self.casts.pop().map_or(String::new(), |cast| cast.name);
        self.tell(errors::problem(&name, reason));
        let why = format!("{name}: {reason}");
        #[cfg(target_os = "linux")]
        if self.casts.is_empty() {
            self.resume_p2p_discovery();
        }
        why
    }

    pub(super) fn stop_cast(&mut self, index: usize) {
        if let Some(cast) = self.casts.get_mut(index) {
            cast.control.stop();
            cast.status = "Stopping...".to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_openplay_receivers_but_one_of_each_other_kind() {
        let one = [("a", Protocol::OpenPlay), ("b", Protocol::AirPlay)];
        assert_eq!(why_not(&one, "c", Protocol::OpenPlay), None);
        assert_eq!(why_not(&one, "c", Protocol::Miracast), None);
        assert!(why_not(&one, "c", Protocol::AirPlay).is_some());
        assert!(why_not(&one, "a", Protocol::OpenPlay).is_some());

        let full: Vec<(&str, Protocol)> = ["1", "2", "3", "4", "5"]
            .map(|k| (k, Protocol::OpenPlay))
            .to_vec();
        assert!(why_not(&full, "6", Protocol::OpenPlay).is_some());
    }

    /// Files without a cast go to OpenPlay receivers on this network or added
    /// by address, and to nothing else.
    #[test]
    fn quick_send_is_offered_only_for_openplay_receivers_not_behind_a_relay() {
        let ip: std::net::IpAddr = "192.168.1.5".parse().unwrap();
        let manual = |protocol| DiscoveredReceiver::manual_ip(protocol, "Board".into(), ip, 7290);
        let found = DiscoveredReceiver::OpenPlay(openplay_discovery::ReceiverInfo {
            name: "board-1".into(),
            display_name: "Board".into(),
            addresses: vec![ip],
            port: 7290,
            fingerprint: "aabb".into(),
            video_codecs: vec![],
            resolution: String::new(),
            max_fps: 60,
        });
        assert!(offers_quick_send(&found));
        assert!(offers_local_send(&found));
        assert!(!offers_local_send(&manual(Protocol::OpenPlay)));
        assert!(!offers_local_send(&manual(Protocol::AirPlay)));
        let DiscoveredReceiver::OpenPlay(info) = &found else {
            unreachable!()
        };
        let without = |change: fn(&mut openplay_discovery::ReceiverInfo)| {
            let mut info = info.clone();
            change(&mut info);
            DiscoveredReceiver::OpenPlay(info)
        };
        assert!(!offers_local_send(&without(|r| r.fingerprint.clear())));
        assert!(!offers_local_send(&without(|r| r.addresses.clear())));
        assert!(offers_quick_send(&manual(Protocol::OpenPlay)));
        assert!(!offers_quick_send(&manual(Protocol::AirPlay)));
        assert!(!offers_quick_send(&manual(Protocol::Miracast)));
        let relay = crate::casting::ReachTarget::typed("relay.example.org", "0000-0000-000", "");
        let reach = DiscoveredReceiver::reach(relay.expect("a well-formed ID"));
        assert_eq!(reach.protocol(), Protocol::OpenPlay);
        assert!(!offers_quick_send(&reach) && !offers_local_send(&reach));
    }

    /// What the network says must never lead to an unpinned connection.
    #[test]
    fn a_receiver_found_on_the_network_is_pinned_or_refused() {
        let found = |fingerprint: &str| {
            let info = openplay_discovery::ReceiverInfo {
                name: "reach-1".into(),
                display_name: "Screen over Reach".into(),
                addresses: vec!["192.168.1.5".parse().unwrap()],
                port: 7290,
                fingerprint: fingerprint.into(),
                video_codecs: vec![],
                resolution: String::new(),
                max_fps: 60,
            };
            openplay_route(&DiscoveredReceiver::OpenPlay(info).cleaned())
        };
        assert!(found("").is_err());
        let route = found("aabb").unwrap();
        assert!(!route.is_reach());
        assert!(matches!(
            route,
            CastRoute::Direct(OpenPlayTarget { fingerprint: Some(f), .. }) if f == "aabb"
        ));
    }

    fn cast_with(rx: std_mpsc::Receiver<String>) -> Cast {
        Cast {
            key: "k".into(),
            name: "n".into(),
            protocol: Protocol::OpenPlay,
            control: CastControl::new(None),
            status: String::new(),
            status_rx: rx,
            code_input: String::new(),
            files_only: false,
        }
    }

    #[test]
    fn a_cast_thread_which_vanishes_ends_the_cast() {
        let (tx, rx) = std_mpsc::channel::<String>();
        let mut cast = cast_with(rx);
        tx.send("Connecting".into()).unwrap();
        assert!(!poll_cast(&mut cast), "still alive");
        assert_eq!(cast.status, "Connecting");
        drop(tx);
        assert!(poll_cast(&mut cast), "thread gone with no final status");
        assert!(cast.status.contains("ended"));
    }

    #[test]
    fn a_final_status_ends_the_cast() {
        let (tx, rx) = std_mpsc::channel::<String>();
        let mut cast = cast_with(rx);
        tx.send("Casting stopped".into()).unwrap();
        assert!(poll_cast(&mut cast));
    }
}
