//! Pick Up's two widgets, the same in both windows: the box a link is typed
//! or pasted into, and the link that waits for Open.
//!
//! Nothing here checks, opens or keeps a link. The caller gives the text of
//! one that was already checked.

use egui::{RichText, Ui};

/// How long the buttons of a new question stay off, so that a click meant
/// for what was there before does not answer it.
pub const ARM_AFTER: std::time::Duration = std::time::Duration::from_millis(800);

/// A link that waits for a person, as it is put on screen.
pub struct ShownLink<'a> {
    /// The full host, shown large.
    pub host: &'a str,
    /// The whole link, exactly as it would be opened.
    pub url: &'a str,
    /// The host is an international name that may imitate another one.
    pub look_alike: bool,
    /// The host is this computer or on the local network.
    pub local: bool,
    /// The cast it came over goes through a relay.
    pub via_internet: bool,
    /// The height that the whole question, with its buttons, must fit in.
    pub height: f32,
}

/// Said on a question that comes over a relayed cast.
pub const RELAYED_CAST: &str = "This cast comes over the internet, through a relay.";

/// Two lines of the host at its size.
const HOST_HEIGHT: f32 = 64.0;

/// What the question, its buttons and the host need of the window's height.
const AROUND_LINK: f32 = 280.0;

/// The host, the warnings and the whole link. No button.
///
/// However long the link is, this leaves room in the window for the buttons
/// below it.
pub fn show_link(ui: &mut Ui, link: &ShownLink<'_>) {
    let warn = |ui: &mut Ui, text: &str| ui.label(RichText::new(text).color(super::WARNING));
    let room = link.height - AROUND_LINK;
    super::card(ui, |ui| {
        ui.vertical_centered(|ui| {
            // Its end says whose name it is, so a long host starts there: its
            // beginning may be made to look like another site.
            egui::ScrollArea::vertical()
                .id_salt("pick-up-host")
                .max_height(HOST_HEIGHT)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(link.host)
                            .size(24.0)
                            .strong()
                            .color(super::ACCENT),
                    )
                });
            egui::ScrollArea::vertical()
                .id_salt("pick-up-link")
                .max_height(room.clamp(48.0, 240.0))
                .show(ui, |ui| {
                    if link.via_internet {
                        warn(ui, RELAYED_CAST);
                    }
                    if link.look_alike {
                        warn(
                            ui,
                            "This name has letters of other alphabets and may imitate \
                             another site. It is shown in its xn-- form.",
                        );
                    }
                    if link.local {
                        warn(
                            ui,
                            "This address is on this computer or its own network, not on \
                             the internet.",
                        );
                    }
                    ui.label(RichText::new(link.url).monospace());
                    ui.label(
                        RichText::new(
                            "Open hands it to this computer's browser. Nothing was loaded yet.",
                        )
                        .small()
                        .color(super::MUTED),
                    );
                });
        });
    });
}

/// The box for a link, with "Send link". `refusal` is why what is typed may
/// not be sent, `locked` takes the button away for another reason. True when
/// the person asks to send it.
pub fn link_entry(
    ui: &mut Ui,
    draft: &mut String,
    max_chars: usize,
    refusal: Option<&str>,
    locked: bool,
) -> bool {
    let ready = refusal.is_none() && !locked;
    let sent = ui
        .horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(draft)
                    .hint_text("https://")
                    // One more than allowed: a link that is too long is
                    // refused, never cut to another link.
                    .char_limit(max_chars + 1)
                    .margin(egui::Margin::symmetric(8.0, 4.0))
                    .vertical_align(egui::Align::Center)
                    .min_size(super::touch_size(ui, egui::Vec2::ZERO))
                    .desired_width((ui.available_width() - 130.0).max(120.0)),
            );
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked = super::small_button(ui, "Send link", ready).clicked();
            ready && (clicked || entered)
        })
        .inner;
    if let Some(why) = refusal.filter(|_| !draft.is_empty()) {
        ui.label(
            RichText::new(format!("This cannot be sent: {why}."))
                .small()
                .color(super::WARNING),
        );
    }
    sent
}
