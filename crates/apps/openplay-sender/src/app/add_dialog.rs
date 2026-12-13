use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;

use egui::{RichText, Vec2};
use openplay_ui as theme;
use tracing::info;

use super::SenderApp;
use crate::receiver_list::{DiscoveredReceiver, MiracastMode, MiracastReceiver, Protocol};

impl SenderApp {
    pub(super) fn add_dialog(&mut self, ctx: &egui::Context) {
        let mut open = true;
        egui::Window::new("Add a receiver")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (protocol, port) in [
                        (Protocol::OpenPlay, DEFAULT_PORT),
                        (Protocol::AirPlay, DEFAULT_AIRPLAY_PORT),
                        (Protocol::Miracast, DEFAULT_MIRACAST_PORT),
                    ] {
                        if ui
                            .selectable_value(&mut self.add_protocol, protocol, protocol.label())
                            .clicked()
                        {
                            self.add_port = port.to_string();
                        }
                    }
                });

                let p2p = self.add_protocol == Protocol::Miracast && self.add_p2p;
                if self.add_protocol == Protocol::Miracast {
                    ui.checkbox(&mut self.add_p2p, "Wi-Fi Direct (MAC address)");
                }
                egui::Grid::new("add").num_columns(2).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut self.add_name).hint_text("optional"));
                    ui.end_row();
                    ui.label(if p2p { "MAC address" } else { "IP address" });
                    ui.text_edit_singleline(&mut self.add_address);
                    ui.end_row();
                    // Wi-Fi Direct has no port, as the sink has no address till the P2P
                    // group is formed.
                    if !p2p {
                        ui.label("Port");
                        ui.text_edit_singleline(&mut self.add_port);
                        ui.end_row();
                    }
                });

                if let Some(error) = self.add_error {
                    ui.label(RichText::new(error).color(theme::DANGER));
                }
                if theme::primary_button(ui, "Add", theme::ACCENT, Vec2::new(100.0, 32.0), true)
                    .clicked()
                {
                    self.add_manual();
                }
            });
        self.show_add &= open;
    }

    /// Adds what is typed in the dialog. If something is wrong, the dialog stays
    /// open so the user can correct it.
    fn add_manual(&mut self) {
        let address = self.add_address.trim();
        let name = if self.add_name.trim().is_empty() {
            // Never the address: the list does not show addresses.
            crate::receiver_list::default_manual_name(
                self.receivers.values().map(|r| r.display_name()),
            )
        } else {
            self.add_name.trim().to_string()
        };

        let receiver = if self.add_protocol == Protocol::Miracast && self.add_p2p {
            if address.len() < 11 || !address.contains(':') {
                self.add_error = Some("Invalid MAC address");
                return;
            }
            DiscoveredReceiver::Miracast(MiracastReceiver {
                display_name: name,
                mode: MiracastMode::WifiDirect {
                    device_address: address.to_string(),
                },
                discovered_name: None,
            })
        } else {
            let Ok(ip) = IpAddr::from_str(address) else {
                self.add_error = Some("Invalid IP address");
                return;
            };
            let Some(port) = parse_port(&self.add_port) else {
                self.add_error = Some(INVALID_PORT_MSG);
                return;
            };
            match self.add_protocol {
                Protocol::OpenPlay => DiscoveredReceiver::ManualOpenPlay {
                    display_name: name,
                    addr: SocketAddr::new(ip, port),
                },
                Protocol::AirPlay => {
                    DiscoveredReceiver::AirPlay(openplay_discovery::AirPlayReceiverInfo {
                        name: format!("manual-airplay-{ip}"),
                        display_name: name,
                        addresses: vec![ip],
                        port,
                        device_id: String::new(),
                        features: String::new(),
                        model: "Manual".to_string(),
                    })
                }
                Protocol::Miracast => DiscoveredReceiver::Miracast(MiracastReceiver {
                    display_name: name,
                    mode: MiracastMode::Infrastructure { addr: ip, port },
                    discovered_name: None,
                }),
            }
        };

        info!(key = %receiver.key(), "Added a receiver by hand");
        self.add_receiver(receiver);
        self.show_add = false;
        self.add_name.clear();
        self.add_address.clear();
        self.add_error = None;
    }
}

/// Default signaling port of an OpenPlay receiver.
pub(super) const DEFAULT_PORT: u16 = openplay_common::DEFAULT_PORT;
/// Default port of an AirPlay receiver.
const DEFAULT_AIRPLAY_PORT: u16 = 7000;

/// Default RTSP port for Wi-Fi Display. In Miracast OpenPlay is the RTSP
/// *server*, but a manually added sink may listen on another port.
const DEFAULT_MIRACAST_PORT: u16 = 7236;

/// Error shown when the typed port cannot be parsed.
const INVALID_PORT_MSG: &str = "Invalid port — expected 1-65535";

/// Parses the port typed by the user and rejects unusable values.
///
/// Earlier we used `parse().unwrap_or(7000)`, which hid typing mistakes. `70000`
/// does not fit in a `u16` and `abc` is not a number, and both became 7000. The
/// dialog showed success and then the cast failed on a port which the user never
/// chose. Port 0 is also rejected. It parses fine but asks the OS for a random
/// port, which makes no sense for a destination.
fn parse_port(raw: &str) -> Option<u16> {
    match raw.trim().parse::<u16>() {
        Ok(0) | Err(_) => None,
        Ok(port) => Some(port),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ordinary_ports() {
        assert_eq!(parse_port("7000"), Some(7000));
        assert_eq!(parse_port("7236"), Some(7236));
        assert_eq!(parse_port("1"), Some(1));
        assert_eq!(parse_port("65535"), Some(65535));
    }

    #[test]
    fn tolerates_surrounding_whitespace() {
        assert_eq!(parse_port("  7000 "), Some(7000));
        assert_eq!(parse_port("\t7236\n"), Some(7236));
    }

    /// This helper was added for this bug: `parse().unwrap_or(7000)` made all of
    /// these 7000 and reported success.
    #[test]
    fn rejects_what_unwrap_or_used_to_swallow() {
        assert_eq!(parse_port("70000"), None, "overflows u16");
        assert_eq!(parse_port("abc"), None, "not a number");
        assert_eq!(parse_port(""), None, "empty");
        assert_eq!(parse_port("   "), None, "whitespace only");
        assert_eq!(parse_port("-1"), None, "negative");
        assert_eq!(parse_port("70.00"), None, "not an integer");
    }

    #[test]
    fn rejects_port_zero() {
        // It parses as u16, but port 0 asks the OS for a random port. That has no
        // meaning for a destination.
        assert_eq!(parse_port("0"), None);
    }

    /// The typed port must reach the socket. Earlier it was stored correctly in
    /// `MiracastMode::Infrastructure` but lost at the call site, which passed
    /// `addr.ip()` to a function that added a hardcoded 7236.
    #[test]
    fn a_custom_miracast_port_survives_into_the_socket_address() {
        let r = DiscoveredReceiver::Miracast(MiracastReceiver {
            display_name: "linux box".to_string(),
            mode: MiracastMode::Infrastructure {
                addr: "192.168.0.105".parse().unwrap(),
                port: 7290,
            },
            discovered_name: None,
        });

        let addr = r.addr().expect("infrastructure mode always has an address");
        assert_eq!(addr.port(), 7290, "the entered port must not be replaced");
        assert_eq!(addr.to_string(), "192.168.0.105:7290");
    }
    #[test]
    fn defaults_are_the_documented_protocol_ports() {
        assert_eq!(DEFAULT_AIRPLAY_PORT, 7000);
        assert_eq!(DEFAULT_MIRACAST_PORT, 7236);
        assert_eq!(parse_port(&DEFAULT_AIRPLAY_PORT.to_string()), Some(7000));
        assert_eq!(parse_port(&DEFAULT_MIRACAST_PORT.to_string()), Some(7236));
    }
}
