use std::net::IpAddr;

use egui::{Color32, RichText};
use openplay_discovery::DiscoveryEvent;
use openplay_ui as theme;

use super::SenderApp;
use crate::receiver_list::{DiscoveredReceiver, MiracastMode, MiracastReceiver, Protocol};

impl SenderApp {
    pub(super) fn poll_discovery(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                DiscoveryEvent::ReceiverFound(info) => {
                    let r = DiscoveredReceiver::OpenPlay(info);
                    self.add_receiver(r);
                }
                DiscoveryEvent::ReceiverLost { name } => self.remove_receiver(&name),
                DiscoveryEvent::AirPlayReceiverFound(info) => {
                    let r = DiscoveredReceiver::AirPlay(info);
                    self.add_receiver(r);
                }
                DiscoveryEvent::AirPlayReceiverLost { name } => self.remove_receiver(&name),
                DiscoveryEvent::MiracastReceiverFound(info) => {
                    let addr = info
                        .addresses
                        .first()
                        .copied()
                        .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
                    // device_info is a MAC for Wi-Fi Direct, else it is an IP
                    let mode = if info.device_info.contains(':') && info.device_info.len() == 17 {
                        MiracastMode::WifiDirect {
                            device_address: info.device_info.clone(),
                        }
                    } else {
                        MiracastMode::Infrastructure {
                            addr,
                            port: info.port,
                        }
                    };
                    let r = DiscoveredReceiver::Miracast(MiracastReceiver {
                        display_name: info.display_name,
                        mode,
                    });
                    self.add_receiver(r);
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
    pub(super) fn add_receiver(&mut self, r: DiscoveredReceiver) {
        let key = r.key();
        if self.receivers.insert(key.clone(), r).is_none() {
            self.receiver_keys.push(key);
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

    pub(super) fn receiver_list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Receivers").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+ Add by address").clicked() {
                    self.show_add = true;
                    self.add_error = None;
                }
            });
        });

        if self.receiver_keys.is_empty() && !self.media.has_renderers() {
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    ui.label("Looking for receivers on this network...");
                    ui.label(
                        RichText::new("OpenPlay, AirPlay and Miracast")
                            .small()
                            .color(theme::MUTED),
                    );
                });
            });
            return;
        }

        let mut clicked = None;
        for key in &self.receiver_keys {
            let Some(receiver) = self.receivers.get(key) else {
                continue;
            };
            let selected = self.selected_key.as_deref() == Some(key);
            if receiver_row(ui, receiver, selected) {
                clicked = Some(key.clone());
            }
        }
        if clicked.is_some() {
            self.selected_key = clicked;
        }
        self.media_rows(ui);
    }
}

/// One row in the receiver list. Returns `true` if clicked.
fn receiver_row(ui: &mut egui::Ui, receiver: &DiscoveredReceiver, selected: bool) -> bool {
    let (label, colour) = protocol_badge(receiver.protocol());
    let (fill, border) = if selected {
        (theme::ACCENT.gamma_multiply(0.22), theme::ACCENT)
    } else {
        (theme::SURFACE, theme::BORDER)
    };

    let row = egui::Frame::none()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .rounding(10.0)
        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(receiver.display_name()).strong());
                    ui.label(
                        RichText::new(receiver_subtitle(receiver))
                            .small()
                            .color(theme::MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::badge(ui, label, colour);
                });
            });
        });

    row.response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}
fn protocol_badge(protocol: Protocol) -> (&'static str, Color32) {
    let color = match protocol {
        Protocol::OpenPlay => Color32::from_rgb(80, 160, 255),
        Protocol::AirPlay => Color32::from_rgb(80, 200, 120),
        Protocol::Miracast => Color32::from_rgb(255, 180, 60),
    };
    (protocol.label(), color)
}

/// The grey line under a receiver's name. Never an address or a port: people
/// pick a screen by its name, and a number tells them nothing. (The address is
/// still in the log for anyone who needs it.)
fn receiver_subtitle(receiver: &DiscoveredReceiver) -> String {
    match receiver {
        DiscoveredReceiver::ManualOpenPlay { .. } => "Added by hand".to_string(),
        DiscoveredReceiver::OpenPlay(_) => "Ready to cast".to_string(),
        DiscoveredReceiver::AirPlay(r) if r.model == "Manual" => "Added by hand".to_string(),
        DiscoveredReceiver::AirPlay(r) if r.model.is_empty() => "AirPlay screen".to_string(),
        DiscoveredReceiver::AirPlay(r) => r.model.clone(),
        DiscoveredReceiver::Miracast(r) => match &r.mode {
            MiracastMode::Infrastructure { .. } => "Miracast screen".to_string(),
            MiracastMode::WifiDirect { .. } => "Nearby over Wi-Fi Direct".to_string(),
        },
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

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
            }),
            DiscoveredReceiver::Miracast(MiracastReceiver {
                display_name: "Direct".into(),
                mode: MiracastMode::WifiDirect {
                    device_address: "aa:bb:cc:dd:ee:ff".into(),
                },
            }),
        ];
        for receiver in &all {
            let line = receiver_subtitle(receiver);
            for banned in ["192.168", "7290", "7000", "7236", "aa:bb", ":"] {
                assert!(
                    !line.contains(banned),
                    "{receiver:?} shows {banned:?} in {line:?}"
                );
            }
        }
    }
}
