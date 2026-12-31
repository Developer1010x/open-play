//! The receiver list: takes in discovery events, keeps and removes receivers,
//! and draws one row for each.
use std::time::{Duration, Instant};

use egui::RichText;
use openplay_discovery::DiscoveryEvent;
use openplay_ui as theme;

use super::SenderApp;
use crate::receiver_list::{
    display_labels, is_hidden_char, usable_ip, DiscoveredReceiver, MiracastMode, MiracastReceiver,
    Protocol,
};

/// Most receivers kept in the list.
const MAX_RECEIVERS: usize = 64;

/// How long nothing may be found before the person is told what to look at.
const HINT_AFTER: Duration = Duration::from_secs(8);

/// Turns an mDNS Miracast result into a receiver, or `None` if it cannot be
/// dialled. One without a usable address used to become `0.0.0.0`, which is this
/// computer.
fn miracast_from_discovery(
    info: openplay_discovery::MiracastReceiverInfo,
) -> Option<DiscoveredReceiver> {
    // device_info is a MAC for Wi-Fi Direct, else it is an IP
    let mode = if info.device_info.contains(':') && info.device_info.len() == 17 {
        MiracastMode::WifiDirect {
            device_address: info.device_info.clone(),
        }
    } else {
        let addr = info.addresses.iter().copied().find(usable_ip)?;
        MiracastMode::Infrastructure {
            addr,
            port: info.port,
        }
    };
    Some(
        DiscoveredReceiver::Miracast(MiracastReceiver {
            display_name: info.display_name,
            mode,
            // The key is this name, which is what `MiracastReceiverLost` carries.
            discovered_name: Some(info.name),
        })
        .cleaned(),
    )
}

impl SenderApp {
    pub(super) fn poll_discovery(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                DiscoveryEvent::ReceiverFound(info) => {
                    let r = DiscoveredReceiver::OpenPlay(info).cleaned();
                    self.add_receiver(r);
                }
                DiscoveryEvent::ReceiverLost { name } => self.remove_receiver(&name),
                DiscoveryEvent::AirPlayReceiverFound(info) => {
                    let r = DiscoveredReceiver::AirPlay(info).cleaned();
                    self.add_receiver(r);
                }
                DiscoveryEvent::AirPlayReceiverLost { name } => self.remove_receiver(&name),
                DiscoveryEvent::MiracastReceiverFound(info) => {
                    if let Some(r) = miracast_from_discovery(info) {
                        self.add_receiver(r);
                    }
                }
                DiscoveryEvent::MiracastReceiverLost { name } => self.remove_receiver(&name),
            }
        }
    }
    /// Records a discovered receiver and replaces the older information.
    ///
    /// Replacing is important. mDNS resolves addresses bit by bit, so the first
    /// event often has only link-local addresses and the routable ones come in later
    /// events with the same name. Earlier we kept the first event and dropped all
    /// updates. The sender was left with only `fe80::` addresses, which cannot be
    /// dialled: no zone index is advertised and we cannot work it out, so every
    /// connect failed with `EINVAL`.
    ///
    /// Every event carries the full address set which `ServiceInfo::get_addresses`
    /// knows at that time, not only the changes. So the latest event is the most
    /// complete one. The key is the service fullname and does not change, so the row
    /// stays in the same place and remains selected.
    ///
    /// The list is capped. Anybody on the network can announce receivers, and each
    /// one becomes a row. A key already in the list still updates.
    ///
    /// Returns whether it is in the list now.
    pub(super) fn add_receiver(&mut self, r: DiscoveredReceiver) -> bool {
        let key = r.key();
        if !self.receivers.contains_key(&key) {
            if self.receivers.len() >= MAX_RECEIVERS {
                return false;
            }
            self.receiver_keys.push(key.clone());
        }
        self.receivers.insert(key, r);
        true
    }

    /// Writes the receivers added by address, so they survive a restart.
    pub(super) fn save_remembered(&self) {
        let list = self
            .receiver_keys
            .iter()
            .filter_map(|key| self.receivers.get(key));
        if let Err(e) = crate::remembered::save(&self.remembered_path, list) {
            tracing::warn!("Could not remember the receivers added by address: {e}");
        }
    }

    fn remove_receiver(&mut self, key: &str) {
        if self.receivers.remove(key).is_some() {
            self.receiver_keys.retain(|k| k != key);
            if self.selected_key.as_deref() == Some(key) {
                self.selected_key = None;
            }
        }
    }

    /// The receivers found so far as `(key, label)`, in list order, for the
    /// tray menu. Same labels as the list in the window.
    pub fn receiver_choices(&self) -> Vec<(String, String)> {
        let shown: Vec<(&String, &DiscoveredReceiver)> = self
            .receiver_keys
            .iter()
            .filter_map(|key| self.receivers.get(key).map(|r| (key, r)))
            .collect();
        let names: Vec<&str> = shown.iter().map(|(_, r)| r.display_name()).collect();
        shown
            .into_iter()
            .zip(display_labels(&names))
            .map(|((key, _), label)| (key.clone(), label))
            .collect()
    }

    /// Selects a receiver in the list, as a click would. It does not start a
    /// cast: the person still presses Start, and types the code if one is asked.
    pub fn select_receiver(&mut self, key: &str) {
        if self.receivers.contains_key(key) {
            self.selected_key = Some(key.to_string());
        }
    }

    pub(super) fn receiver_list(&mut self, ui: &mut egui::Ui) {
        let title = if self.is_casting() {
            "Share to another screen too"
        } else {
            "Share to"
        };
        ui.label(RichText::new(title).size(22.0).strong());

        if self.receiver_keys.is_empty() && !self.media.has_renderers() {
            let since = *self.empty_since.get_or_insert_with(Instant::now);
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(20.0));
                    ui.label("Looking for screens...");
                });
                if since.elapsed() >= HINT_AFTER {
                    ui.label(
                        "On the other device open OpenPlay and press Start receiving. Both \
                         must be on the same Wi-Fi.",
                    );
                }
            });
        } else {
            self.empty_since = None;
            self.receiver_rows(ui);
            self.media_rows(ui);
        }
        if ui.button("Not listed?").clicked() {
            self.show_add = true;
            self.add_error = None;
        }
    }

    fn receiver_rows(&mut self, ui: &mut egui::Ui) {
        let shown: Vec<(&String, &DiscoveredReceiver)> = self
            .receiver_keys
            .iter()
            .filter_map(|key| self.receivers.get(key).map(|r| (key, r)))
            .collect();
        let names: Vec<&str> = shown.iter().map(|(_, r)| r.display_name()).collect();
        let labels = display_labels(&names);
        // With one kind only, saying it on every row tells nobody anything.
        let mixed = shown
            .iter()
            .any(|(_, r)| r.protocol() != shown[0].1.protocol());
        let mut clicked = None;
        let mut forget = None;
        for ((key, receiver), label) in shown.into_iter().zip(&labels) {
            let selected = self.selected_key.as_deref() == Some(key.as_str());
            if receiver_row(ui, receiver, label, selected, mixed) {
                clicked = Some(key.clone());
            }
            // Only what the user added by address can be removed; the rest is
            // found on the network and comes back by itself.
            if selected && receiver.is_manual() && ui.button("Remove from the list").clicked() {
                forget = Some(key.clone());
            }
        }
        if let Some(key) = forget {
            self.remove_receiver(&key);
            self.save_remembered();
        }
        if clicked.is_some() {
            self.selected_key = clicked;
            // The next thing to press is the main button, so Enter does it.
            self.focus_main = true;
            ui.ctx().request_repaint();
        }
    }
}

/// One row in the receiver list. Returns `true` if clicked. `mixed` is whether
/// the list has more than one kind of device.
fn receiver_row(
    ui: &mut egui::Ui,
    receiver: &DiscoveredReceiver,
    label_text: &str,
    selected: bool,
    mixed: bool,
) -> bool {
    let (fill, border) = if selected {
        (theme::ACCENT.gamma_multiply(0.22), theme::ACCENT)
    } else {
        (theme::SURFACE, theme::BORDER)
    };
    let about = receiver_subtitle(receiver, mixed);
    const TICK: f32 = 18.0;

    let row = egui::Frame::none()
        .fill(fill)
        .stroke(egui::Stroke::new(
            if selected { 2.5_f32 } else { 1.0 },
            border,
        ))
        .rounding(10.0)
        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    // The same place for the text whether or not it is ticked.
                    ui.set_width(ui.available_width() - TICK - ui.spacing().item_spacing.x);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if about.is_empty() {
                        // A name alone stands in the middle of a row for a finger.
                        let line = ui.fonts(|f| f.row_height(&egui::FontId::proportional(18.0)));
                        ui.add_space(((ui.spacing().interact_size.y - line) / 2.0).max(0.0));
                    }
                    ui.label(RichText::new(label_text).size(18.0).strong());
                    if !about.is_empty() {
                        ui.label(RichText::new(&about).color(theme::MUTED));
                    }
                });
                // Drawn in no colour on the others, so that all rows are as high.
                let tick = if selected {
                    theme::TEXT
                } else {
                    egui::Color32::TRANSPARENT
                };
                theme::show_mark(ui, theme::Mark::Check, TICK, tick);
            });
        });

    // Its own id: the frame, which cannot be clicked, gives up the keyboard focus
    // of its id each time it is drawn.
    let id = row.response.id.with("pick");
    let row = ui
        .interact(row.response.rect, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(receiver_kind(receiver));
    // A frame says nothing to a screen reader, and shows no keyboard focus.
    row.widget_info(|| {
        let text = if about.is_empty() {
            label_text.to_string()
        } else {
            format!("{label_text}, {about}")
        };
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, text)
    });
    if row.has_focus() {
        let stroke = egui::Stroke::new(2.0_f32, theme::TEXT);
        ui.painter().rect_stroke(row.rect, 10.0, stroke);
    }
    row.clicked()
}

/// Whether the row says "over a VPN": the address the sender dials first is
/// in Tailscale's range. Only `addr()` counts, not every advertised address — a
/// LAN receiver that also runs Tailscale may advertise its `100.x` address too,
/// but it is reached over the LAN.
fn via_vpn(receiver: &DiscoveredReceiver) -> bool {
    receiver
        .addr()
        .is_some_and(|a| openplay_common::is_tailscale_range(&a.ip()))
}

/// The line under a receiver's name: its kind if the list has several (`mixed`), and
/// what is special about it. Never an address or a port: people pick a screen by its
/// name, and a number tells them nothing. (The address is still in the log for
/// anyone who needs it.)
fn receiver_subtitle(receiver: &DiscoveredReceiver, mixed: bool) -> String {
    let kind = match receiver.protocol() {
        Protocol::OpenPlay => "Device with OpenPlay",
        Protocol::AirPlay => "Apple TV or AirPlay screen",
        Protocol::Miracast => "Miracast screen",
    };
    let mut about: Vec<&str> = Vec::new();
    about.extend(mixed.then_some(kind));
    match receiver {
        DiscoveredReceiver::ReachOpenPlay { .. } => about.push("on another network"),
        r if r.is_manual() => about.push("added by hand"),
        _ => {}
    }
    if via_vpn(receiver) {
        about.push("over a VPN");
    }
    let about = about.join(", ");
    let mut letters = about.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => about,
    }
}

/// What kind of device it is, for those who ask by pointing at it.
fn receiver_kind(receiver: &DiscoveredReceiver) -> String {
    match receiver {
        DiscoveredReceiver::AirPlay(r) if r.model != "Manual" && plain_model(&r.model) => {
            format!("AirPlay, {}", r.model)
        }
        other => other.protocol().label().to_string(),
    }
}

/// The model string is written by the receiver itself, so show it only when it is
/// short, printable and does not look like an address.
fn plain_model(model: &str) -> bool {
    let chars: Vec<char> = model.chars().collect();
    let digit_dot_digit = chars
        .windows(3)
        .any(|w| w[0].is_ascii_digit() && w[1] == '.' && w[2].is_ascii_digit());
    !model.is_empty()
        && chars.len() <= 32
        && !chars.iter().any(|c| is_hidden_char(*c))
        && !model.contains(':')
        && !digit_dot_digit
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, SocketAddr};

    #[test]
    fn a_receiver_row_can_be_picked_by_keyboard_and_says_what_it_is() {
        let receiver = DiscoveredReceiver::ManualOpenPlay {
            display_name: "Board".into(),
            addr: SocketAddr::new("192.168.1.50".parse().unwrap(), 7290),
        };
        let ctx = egui::Context::default();
        let mut picked = false;
        let mut said = Vec::new();
        for key in [None, Some(egui::Key::Tab), None, Some(egui::Key::Enter)] {
            let events = key.map(|key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            });
            let input = egui::RawInput {
                events: events.into_iter().collect(),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    picked |= receiver_row(ui, &receiver, "Board", false, false);
                });
            });
            let events = output.platform_output.events;
            said.extend(events.iter().map(|e| e.widget_info().description()));
        }
        assert!(picked, "Tab and Enter pick the row");
        assert!(
            said.iter().any(|s| s.contains("Board, Added by hand")),
            "{said:?}"
        );
    }

    #[test]
    fn the_receiver_list_never_shows_an_address_or_port() {
        use openplay_discovery::AirPlayReceiverInfo;
        let ip: IpAddr = "192.168.1.50".parse().unwrap();
        let airplay = |model: &str| {
            DiscoveredReceiver::AirPlay(AirPlayReceiverInfo {
                name: "tv".into(),
                display_name: "TV".into(),
                addresses: vec![ip],
                port: 7000,
                device_id: String::new(),
                features: String::new(),
                model: model.into(),
            })
        };
        let all = [
            DiscoveredReceiver::ManualOpenPlay {
                display_name: "Board".into(),
                addr: SocketAddr::new(ip, 7290),
            },
            airplay("Manual"),
            airplay(""),
            airplay("TV-Model"),
            DiscoveredReceiver::Miracast(MiracastReceiver {
                display_name: "Sink".into(),
                mode: MiracastMode::Infrastructure {
                    addr: ip,
                    port: 7236,
                },
                discovered_name: None,
            }),
            DiscoveredReceiver::Miracast(MiracastReceiver {
                display_name: "Direct".into(),
                mode: MiracastMode::WifiDirect {
                    device_address: "aa:bb:cc:dd:ee:ff".into(),
                },
                discovered_name: None,
            }),
        ];
        for receiver in &all {
            let line = format!(
                "{} {}",
                receiver_subtitle(receiver, true),
                receiver_kind(receiver)
            );
            // The name is shown in the list as well, so it is checked also.
            let name = receiver.display_name();
            for banned in ["192.168", "7290", "7000", "7236", "aa:bb", ":"] {
                assert!(
                    !line.contains(banned),
                    "{receiver:?} shows {banned:?} in {line:?}"
                );
                assert!(
                    !name.contains(banned),
                    "{receiver:?} shows {banned:?} in its name {name:?}"
                );
            }
        }
        assert_eq!(receiver_kind(&airplay("10.0.0.5 box")), "AirPlay");
        assert_eq!(receiver_kind(&airplay("a\u{202E}b")), "AirPlay");
        assert_eq!(receiver_kind(&airplay(&"m".repeat(33))), "AirPlay");
        assert_eq!(receiver_kind(&airplay("AppleTV6,2")), "AirPlay, AppleTV6,2");
        assert_eq!(
            receiver_subtitle(&airplay("Manual"), false),
            "Added by hand"
        );
    }

    #[test]
    fn via_vpn_is_shown_only_for_tailscale_addresses() {
        let manual = |ip: &str| DiscoveredReceiver::ManualOpenPlay {
            display_name: "Board".into(),
            addr: SocketAddr::new(ip.parse().unwrap(), 7290),
        };
        for ip in ["100.64.0.1", "100.127.255.254", "fd7a:115c:a1e0::1234"] {
            assert!(via_vpn(&manual(ip)), "{ip} should be labelled");
            assert!(receiver_subtitle(&manual(ip), false).ends_with("over a VPN"));
        }
        for ip in [
            "100.63.255.255",
            "100.128.0.1",
            "192.168.1.8",
            "10.0.0.5",
            "169.254.1.1",
            "fe80::1",
        ] {
            assert!(!via_vpn(&manual(ip)), "{ip} should not be labelled");
        }
        // A discovered receiver is judged by the address dialled first.
        let found = miracast_from_discovery(miracast_info("s", &["100.90.1.2"])).unwrap();
        assert!(via_vpn(&found));
        let wifi_direct = DiscoveredReceiver::Miracast(MiracastReceiver {
            display_name: "Direct".into(),
            mode: MiracastMode::WifiDirect {
                device_address: "aa:bb:cc:dd:ee:ff".into(),
            },
            discovered_name: None,
        });
        assert!(!via_vpn(&wifi_direct));
    }

    fn miracast_info(name: &str, addrs: &[&str]) -> openplay_discovery::MiracastReceiverInfo {
        openplay_discovery::MiracastReceiverInfo {
            name: name.into(),
            display_name: "Sink".into(),
            addresses: addrs.iter().map(|a| a.parse().unwrap()).collect(),
            port: 7236,
            device_info: String::new(),
        }
    }

    #[test]
    fn a_found_miracast_sink_is_keyed_by_the_name_that_lost_carries() {
        let found = miracast_from_discovery(miracast_info("sink._display._tcp", &["192.168.1.9"]))
            .expect("has an address");
        // `MiracastReceiverLost { name }` goes to `remove_receiver(name)`.
        assert_eq!(found.key(), "sink._display._tcp");
    }

    #[test]
    fn a_miracast_result_without_a_usable_address_is_skipped() {
        assert!(miracast_from_discovery(miracast_info("a", &[])).is_none());
        assert!(miracast_from_discovery(miracast_info("a", &["0.0.0.0", "127.0.0.1"])).is_none());
    }
}
