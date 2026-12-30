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
}

/// The host, the whole link and the warnings. No button.
pub fn show_link(ui: &mut Ui, link: &ShownLink<'_>) {
    super::card(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(link.host)
                    .size(24.0)
                    .strong()
                    .color(super::ACCENT),
            );
            // A long link scrolls here; it never pushes the buttons away.
            egui::ScrollArea::vertical()
                .id_salt("pick-up-link")
                .max_height(110.0)
                .show(ui, |ui| ui.label(RichText::new(link.url).monospace()));
            if link.look_alike {
                ui.label(
                    RichText::new(
                        "This name has letters of other alphabets and may imitate \
                         another site. It is shown in its xn-- form.",
                    )
                    .color(super::WARNING),
                );
            }
            if link.local {
                ui.label(
                    RichText::new(
                        "This address is on this computer or its own network, not on \
                         the internet.",
                    )
                    .color(super::WARNING),
                );
            }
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
                    .desired_width((ui.available_width() - 130.0).max(120.0)),
            );
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked = ui
                .add_enabled(ready, egui::Button::new("Send link"))
                .clicked();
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
