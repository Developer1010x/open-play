//! The "Not listed?" dialog, first half: a receiver typed in by address and port,
//! for any of the three protocols. The other half is `reach_dialog`.
use std::net::IpAddr;
use std::str::FromStr;

use egui::{RichText, Vec2};
use openplay_ui as theme;
use tracing::info;

use super::{errors, SenderApp};
use crate::receiver_list::{DiscoveredReceiver, Protocol};

/// The title both halves of the dialog have.
pub(super) const TITLE: &str = "Not listed?";

/// The two ways to a screen that is not in the list. Gives the one just pressed:
/// `true` for the other network.
pub(super) fn way(ui: &mut egui::Ui, other_network: bool) -> Option<bool> {
    let mut pressed = None;
    ui.label("Where is the other screen?");
    ui.horizontal_wrapped(|ui| {
        for (value, label) in [(false, "On this network"), (true, "On another network")] {
            if ui.selectable_label(other_network == value, label).clicked() {
                pressed = Some(value);
            }
        }
    });
    ui.separator();
    pressed
}

/// A box to type in, under its name. Returns whether Enter was pressed in it.
pub(super) fn field(ui: &mut egui::Ui, name: &str, text: &mut String, hint: &str) -> bool {
    let label = ui.label(name);
    let edit = egui::TextEdit::singleline(text)
        .hint_text(hint)
        .margin(egui::Margin::symmetric(8.0, 4.0))
        .vertical_align(egui::Align::Center)
        .desired_width(f32::INFINITY)
        .min_size(theme::touch_size(ui, Vec2::ZERO));
    let response = ui.add(edit).labelled_by(label.id);
    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

impl SenderApp {
    pub(super) fn add_dialog(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut entered = false;
        let pressed = theme::dialog(ctx, TITLE, &mut open, "Add", |ui| {
            if way(ui, false) == Some(true) {
                self.show_add = false;
                self.reach.open(&self.config);
            }
            ui.label(
                "Press Start receiving on the other device. Its address is under Not \
                     listed there? on its screen.",
            );
            let (name, hint) = if self.typing_mac() {
                ("MAC address", "aa:bb:cc:dd:ee:ff")
            } else {
                ("Address", "192.168.1.20")
            };
            entered |= field(ui, name, &mut self.add_address, hint);
            entered |= field(ui, "Name", &mut self.add_name, "optional");
            ui.collapsing("More", |ui| {
                ui.label("What does the other device have?");
                ui.horizontal_wrapped(|ui| {
                    for (protocol, port) in [
                        (Protocol::OpenPlay, DEFAULT_PORT),
                        (Protocol::AirPlay, DEFAULT_AIRPLAY_PORT),
                        (Protocol::Miracast, DEFAULT_MIRACAST_PORT),
                    ] {
                        let label = protocol.label();
                        if ui
                            .selectable_value(&mut self.add_protocol, protocol, label)
                            .clicked()
                        {
                            self.add_port = port.to_string();
                        }
                    }
                });
                if self.add_protocol == Protocol::Miracast {
                    ui.checkbox(&mut self.add_p2p, "Wi-Fi Direct (MAC address)");
                }
                // Wi-Fi Direct has no port, as the sink has no address till the P2P
                // group is formed.
                if !self.typing_mac() {
                    entered |= field(ui, "Port", &mut self.add_port, "");
                }
            });

            if let Some(error) = self.add_error {
                ui.label(RichText::new(errors::line(error)).color(theme::DANGER));
            }
            true
        });
        if pressed || entered {
            self.add_manual();
        }
        self.show_add &= open;
    }

    /// Whether the address asked for is a MAC address.
    fn typing_mac(&self) -> bool {
        self.add_protocol == Protocol::Miracast && self.add_p2p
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

        let receiver = if self.typing_mac() {
            if address.len() < 11 || !address.contains(':') {
                self.add_error = Some("Invalid MAC address");
                return;
            }
            DiscoveredReceiver::manual_p2p(name, address.to_string())
        } else {
            let Ok(ip) = IpAddr::from_str(address) else {
                self.add_error = Some("Invalid IP address");
                return;
            };
            let Some(port) = parse_port(&self.add_port) else {
                self.add_error = Some(INVALID_PORT_MSG);
                return;
            };
            DiscoveredReceiver::manual_ip(self.add_protocol, name, ip, port)
        };

        info!(key = %receiver.key(), "Added a receiver by hand");
        let key = receiver.key();
        if !self.add_receiver(receiver) {
            self.add_error = Some("The list is full");
            return;
        }
        self.save_remembered();
        // It was typed to be shared to, so it is the one chosen.
        self.select_receiver(&key);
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
    use crate::receiver_list::{MiracastMode, MiracastReceiver};

    #[test]
    fn a_full_list_is_said_and_what_was_typed_stays() {
        let made_up = crate::app::MadeUp {
            screens: 64,
            not_listed: true,
            ..Default::default()
        };
        let mut app = SenderApp::made_up(openplay_common::AppConfig::default(), &made_up);
        app.add_address = "192.0.2.77".into();
        app.add_manual();
        assert!(app.show_add, "it closed as if the screen was added");
        assert!(app
            .add_error
            .is_some_and(|e| errors::line(e).contains("full")));
        assert_eq!(app.add_address, "192.0.2.77");
    }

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
