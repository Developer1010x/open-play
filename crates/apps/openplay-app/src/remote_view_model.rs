//! Remote View, the parts that need no window: reading the address, deciding
//! how to authenticate, the connection's states, the banner text, and turning a
//! decoded screen into a texture image within size caps.
//!
//! Everything here is a pure function or plain data, so the tests need no
//! display, no socket and no GStreamer. The window and the network task are in
//! `remote_view.rs`.

use std::net::Ipv6Addr;
use std::time::{Duration, Instant};

use openplay_vnc::Auth;

/// The port a VNC server listens on when the address has none.
pub const DEFAULT_PORT: u16 = 5900;

/// Longest host name (RFC 1035).
const MAX_HOST_CHARS: usize = 253;

/// Widest or tallest picture handed to the GPU. A bigger remote screen is
/// shown at a coarser scale, so a small GPU's texture limit is never reached.
pub const MAX_TEXTURE_SIDE: usize = 4096;

/// The picture is published at most this often. A VNC server sends updates as
/// fast as we ask for them; this is what keeps the window from repainting (and
/// copying a whole screen) at hundreds of frames a second.
pub const MIN_PUBLISH_INTERVAL: Duration = Duration::from_millis(66);

// ─── The address ───────────────────────────────────────────────────────────────

/// A VNC server's address as the user typed it, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// A name or an IP address, without brackets.
    pub host: String,
    pub port: u16,
}

/// Why a typed address could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetError {
    Empty,
    BadHost,
    BadPort,
}

impl TargetError {
    /// The sentence shown to the user for this problem.
    pub fn text(self) -> &'static str {
        match self {
            TargetError::Empty => "Type the address of the computer to view, such as 192.168.1.20",
            TargetError::BadHost => {
                "That is not a computer name or address. Type one such as 192.168.1.20"
            }
            TargetError::BadPort => "The port must be a number from 1 to 65535",
        }
    }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.chars().count() <= MAX_HOST_CHARS
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn parse_port(text: &str) -> Result<u16, TargetError> {
    match text.parse::<u16>() {
        Ok(p) if p != 0 => Ok(p),
        _ => Err(TargetError::BadPort),
    }
}

/// Reads `host`, `host:port`, `1.2.3.4`, `[::1]` or `[::1]:5901`; a bare IPv6
/// address (several colons, no brackets) is a host with the default port. Only
/// letters, digits, `.`, `-` and `_` are allowed in a name, so what is shown in
/// the banner cannot hide anything.
pub fn parse_target(text: &str) -> Result<Target, TargetError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(TargetError::Empty);
    }
    if let Some(rest) = text.strip_prefix('[') {
        let (inside, after) = rest.split_once(']').ok_or(TargetError::BadHost)?;
        inside
            .parse::<Ipv6Addr>()
            .map_err(|_| TargetError::BadHost)?;
        let port = match after {
            "" => DEFAULT_PORT,
            _ => parse_port(after.strip_prefix(':').ok_or(TargetError::BadHost)?)?,
        };
        return Ok(Target {
            host: inside.to_string(),
            port,
        });
    }
    match text.matches(':').count() {
        0 => {}
        1 => {
            let (host, port) = text.split_once(':').unwrap_or((text, ""));
            if !valid_host(host) {
                return Err(TargetError::BadHost);
            }
            return Ok(Target {
                host: host.to_string(),
                port: parse_port(port)?,
            });
        }
        _ => {
            return text
                .parse::<Ipv6Addr>()
                .map(|a| Target {
                    host: a.to_string(),
                    port: DEFAULT_PORT,
                })
                .map_err(|_| TargetError::BadHost);
        }
    }
    if !valid_host(text) {
        return Err(TargetError::BadHost);
    }
    Ok(Target {
        host: text.to_string(),
        port: DEFAULT_PORT,
    })
}

impl Target {
    /// What the banner shows: the host, with the port only when it is not 5900.
    pub fn label(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == DEFAULT_PORT {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }
}

// ─── Authentication ────────────────────────────────────────────────────────────

/// What the user has ticked and typed.
pub struct AuthChoice {
    /// "Use a VNC password": the one opt-in to weak password login.
    pub use_password: bool,
    pub password: String,
    /// "Allow a computer with no password".
    pub allow_no_password: bool,
}

/// Hand-written: the password must never reach a log.
impl std::fmt::Debug for AuthChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthChoice")
            .field("use_password", &self.use_password)
            .field("allow_no_password", &self.allow_no_password)
            .finish_non_exhaustive()
    }
}

/// Why the viewer stops at the password step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    PasswordMissing,
    /// The server let us in without a password and the user did not allow that.
    NoPasswordNotAllowed,
}

impl AuthError {
    /// The sentence shown to the user for this problem.
    pub fn text(self) -> &'static str {
        match self {
            AuthError::PasswordMissing => "Type the VNC password, or untick \"Use a VNC password\"",
            AuthError::NoPasswordNotAllowed => {
                "That computer needs no password, so anyone on the network could use it. \
                 Tick \"Allow a computer with no password\" to view it anyway"
            }
        }
    }
}

/// The `openplay_vnc` choice for this form. A password is sent only when
/// "Use a VNC password" is ticked; otherwise a server that asks for one is
/// refused by the VNC crate before any password is looked at.
pub fn auth_for(choice: AuthChoice) -> Result<Auth, AuthError> {
    if !choice.use_password {
        return Ok(Auth::NoneOnly);
    }
    if choice.password.is_empty() {
        return Err(AuthError::PasswordMissing);
    }
    Ok(Auth::VncPassword(choice.password))
}

/// Checked once the handshake is done and before any picture is shown:
/// `password_used` is `false` when the server accepted us with no
/// authentication.
pub fn check_security(password_used: bool, allow_no_password: bool) -> Result<(), AuthError> {
    if password_used || allow_no_password {
        Ok(())
    } else {
        Err(AuthError::NoPasswordNotAllowed)
    }
}

// ─── States ────────────────────────────────────────────────────────────────────

/// How a Remote View connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// The user pressed Disconnect.
    UserDisconnected,
    /// The other computer closed the connection.
    RemoteClosed,
    /// Could not connect, was refused, or the server sent something we reject.
    /// The text is already fit for display.
    Failed(String),
}

/// Where the connection stands: the form, connecting, viewing or ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// Nothing started: the form is shown.
    Form,
    Connecting,
    Viewing,
    Ended(Ending),
}

/// What can happen to the connection: the input of the state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Start,
    Connected,
    Ended(Ending),
    Disconnect,
}

/// The state machine. A message that arrives late (the connection finishes
/// after the user pressed Disconnect) changes nothing.
pub fn step(phase: Phase, input: Input) -> Phase {
    match (phase, input) {
        (Phase::Form | Phase::Ended(_), Input::Start) => Phase::Connecting,
        (Phase::Connecting, Input::Connected) => Phase::Viewing,
        (Phase::Connecting | Phase::Viewing, Input::Ended(e)) => Phase::Ended(e),
        (Phase::Connecting | Phase::Viewing, Input::Disconnect) => {
            Phase::Ended(Ending::UserDisconnected)
        }
        (phase, _) => phase,
    }
}

impl Phase {
    /// A connection is open or opening: the banner is shown and Disconnect works.
    pub fn is_active(&self) -> bool {
        matches!(self, Phase::Connecting | Phase::Viewing)
    }
}

/// "Viewing 192.168.1.20 (view only)". The host is what the user typed, as
/// checked by [`parse_target`], never the name the server announces.
pub fn banner_text(target: &Target) -> String {
    format!("Viewing {} (view only)", target.label())
}

/// The connection state in words. While a connection is live these must not
/// contain "ended", "failed", "stopped" or "error" (`CLAUDE.md`, status text).
pub fn state_text(phase: &Phase) -> String {
    match phase {
        Phase::Form => String::new(),
        Phase::Connecting => "Connecting…".to_string(),
        Phase::Viewing => "Connected. You can look, but not touch.".to_string(),
        Phase::Ended(Ending::UserDisconnected) => "Disconnected.".to_string(),
        Phase::Ended(Ending::RemoteClosed) => {
            "The other computer closed the connection.".to_string()
        }
        Phase::Ended(Ending::Failed(why)) => format!("Could not view that computer: {why}"),
    }
}

// ─── Picture ───────────────────────────────────────────────────────────────────

/// Smallest whole number to divide both sides by so that neither is over `cap`.
pub fn downscale_factor(width: usize, height: usize, cap: usize) -> usize {
    let side = width.max(height);
    side.div_ceil(cap.max(1)).max(1)
}

/// Turns a decoded screen (RGBA, `width * height * 4` bytes) into a texture
/// image, keeping every `factor`-th pixel when a side is over `cap`. `None`
/// for an empty picture or a buffer of the wrong length.
pub fn frame_to_image(
    width: u32,
    height: u32,
    rgba: &[u8],
    cap: usize,
) -> Option<egui::ColorImage> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || w.checked_mul(h)?.checked_mul(4)? != rgba.len() {
        return None;
    }
    let factor = downscale_factor(w, h, cap);
    if factor == 1 {
        return Some(egui::ColorImage::from_rgba_unmultiplied([w, h], rgba));
    }
    let (ow, oh) = (w.div_ceil(factor), h.div_ceil(factor));
    let mut out = Vec::with_capacity(ow * oh * 4);
    for y in 0..oh {
        let row = &rgba[y * factor * w * 4..][..w * 4];
        let (pixels, _) = row.as_chunks::<4>();
        for x in 0..ow {
            out.extend_from_slice(&pixels[x * factor]);
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([ow, oh], &out))
}

/// Spaces out pictures: how long to wait before the next one may be published.
#[derive(Debug)]
pub struct PublishGate {
    interval: Duration,
    last: Option<Instant>,
}

impl PublishGate {
    /// A gate that lets one picture through per `interval`.
    pub fn new(interval: Duration) -> PublishGate {
        PublishGate {
            interval,
            last: None,
        }
    }

    /// Zero if a picture may go now.
    pub fn wait(&self, now: Instant) -> Duration {
        match self.last {
            Some(last) => self
                .interval
                .saturating_sub(now.saturating_duration_since(last)),
            None => Duration::ZERO,
        }
    }

    /// Records that a picture went out at `now`.
    pub fn published(&mut self, now: Instant) {
        self.last = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(host: &str, port: u16) -> Target {
        Target {
            host: host.into(),
            port,
        }
    }

    #[test]
    fn addresses_are_read_with_and_without_a_port() {
        assert_eq!(parse_target("192.168.1.20"), Ok(t("192.168.1.20", 5900)));
        assert_eq!(
            parse_target("  desk.local:5901 "),
            Ok(t("desk.local", 5901))
        );
        assert_eq!(parse_target("[::1]"), Ok(t("::1", 5900)));
        assert_eq!(parse_target("[fe80::1]:5902"), Ok(t("fe80::1", 5902)));
        assert_eq!(parse_target("fe80::1"), Ok(t("fe80::1", 5900)));
    }

    #[test]
    fn bad_addresses_are_refused() {
        assert_eq!(parse_target(""), Err(TargetError::Empty));
        assert_eq!(parse_target("   "), Err(TargetError::Empty));
        for bad in [
            "a b",
            "host/path",
            "user@host",
            "host\u{202e}name",
            "host\nname",
            "ho\u{0}st",
            "[::1",
            "[nope]",
            "[::1]x",
            "a:b:c",
        ] {
            assert_eq!(parse_target(bad), Err(TargetError::BadHost), "{bad:?}");
        }
        for bad in ["host:0", "host:65536", "host:", "host:x", "[::1]:0"] {
            assert_eq!(parse_target(bad), Err(TargetError::BadPort), "{bad:?}");
        }
        assert!(parse_target(&"a".repeat(254)).is_err());
        assert!(parse_target(&"a".repeat(253)).is_ok());
    }

    #[test]
    fn the_banner_names_the_host_and_says_view_only() {
        assert_eq!(
            banner_text(&t("192.168.1.20", 5900)),
            "Viewing 192.168.1.20 (view only)"
        );
        assert_eq!(
            banner_text(&t("desk", 5901)),
            "Viewing desk:5901 (view only)"
        );
        assert_eq!(banner_text(&t("::1", 5900)), "Viewing [::1] (view only)");
        // What the user typed round-trips through the label.
        let again = parse_target(&t("fe80::1", 5902).label()).unwrap();
        assert_eq!(again, t("fe80::1", 5902));
    }

    fn choice(use_password: bool, password: &str, allow: bool) -> AuthChoice {
        AuthChoice {
            use_password,
            password: password.into(),
            allow_no_password: allow,
        }
    }

    #[test]
    fn a_password_is_sent_only_when_asked_for() {
        assert!(matches!(
            auth_for(choice(false, "ignored", false)),
            Ok(Auth::NoneOnly)
        ));
        assert!(matches!(
            auth_for(choice(true, "pw", false)),
            Ok(Auth::VncPassword(p)) if p == "pw"
        ));
        assert_eq!(
            auth_for(choice(true, "", false)).err(),
            Some(AuthError::PasswordMissing)
        );
    }

    #[test]
    fn a_server_with_no_password_needs_the_explicit_allowance() {
        assert_eq!(
            check_security(false, false),
            Err(AuthError::NoPasswordNotAllowed)
        );
        assert_eq!(check_security(false, true), Ok(()));
        assert_eq!(check_security(true, false), Ok(()));
        // A password the user chose does not make an open server acceptable.
        assert!(auth_for(choice(true, "pw", false)).is_ok());
        assert!(check_security(false, false).is_err());
    }

    #[test]
    fn the_auth_choice_does_not_print_the_password() {
        let shown = format!("{:?}", choice(true, "hunter2-secret", false));
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    #[test]
    fn the_state_machine_follows_a_connection() {
        let mut p = Phase::Form;
        p = step(p, Input::Start);
        assert_eq!(p, Phase::Connecting);
        p = step(p, Input::Connected);
        assert_eq!(p, Phase::Viewing);
        assert!(p.is_active());
        p = step(p, Input::Disconnect);
        assert_eq!(p, Phase::Ended(Ending::UserDisconnected));
        assert!(!p.is_active());
        // A new connection can be started from the end.
        assert_eq!(step(p, Input::Start), Phase::Connecting);
    }

    #[test]
    fn late_messages_after_disconnect_change_nothing() {
        let ended = Phase::Ended(Ending::UserDisconnected);
        assert_eq!(step(ended.clone(), Input::Connected), ended);
        assert_eq!(
            step(ended.clone(), Input::Ended(Ending::Failed("x".into()))),
            ended
        );
        assert_eq!(step(Phase::Form, Input::Connected), Phase::Form);
        assert_eq!(step(Phase::Form, Input::Disconnect), Phase::Form);
        // Start while already connecting or viewing does not restart.
        assert_eq!(step(Phase::Viewing, Input::Start), Phase::Viewing);
        assert_eq!(step(Phase::Connecting, Input::Start), Phase::Connecting);
    }

    #[test]
    fn a_failed_connection_ends_with_its_reason() {
        let p = step(
            Phase::Connecting,
            Input::Ended(Ending::Failed("refused".into())),
        );
        assert_eq!(p, Phase::Ended(Ending::Failed("refused".into())));
        assert!(state_text(&p).contains("refused"));
        let p = step(Phase::Viewing, Input::Ended(Ending::RemoteClosed));
        assert_eq!(p, Phase::Ended(Ending::RemoteClosed));
    }

    #[test]
    fn live_status_text_avoids_the_banned_words() {
        for phase in [Phase::Connecting, Phase::Viewing] {
            let text = state_text(&phase).to_lowercase();
            for word in ["ended", "failed", "stopped", "error"] {
                assert!(!text.contains(word), "{text:?} has {word:?}");
            }
        }
    }

    fn solid(w: usize, h: usize) -> Vec<u8> {
        // Pixel (x, y) has red = x, green = y (mod 256), so a sample is traceable.
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[x as u8, y as u8, 7, 255]);
            }
        }
        v
    }

    #[test]
    fn a_small_frame_is_copied_unchanged() {
        let rgba = solid(5, 3);
        let image = frame_to_image(5, 3, &rgba, 4096).unwrap();
        assert_eq!(image.size, [5, 3]);
        assert_eq!(image.pixels[7], egui::Color32::from_rgb(2, 1, 7));
    }

    #[test]
    fn a_frame_over_the_cap_is_thinned_to_fit() {
        assert_eq!(downscale_factor(4096, 100, 4096), 1);
        assert_eq!(downscale_factor(4097, 100, 4096), 2);
        assert_eq!(downscale_factor(8192, 8192, 4096), 2);
        assert_eq!(downscale_factor(8193, 10, 4096), 3);
        // Cap 4 on a 10 x 6 frame: factor 3, 4 x 2 output, every 3rd pixel.
        let rgba = solid(10, 6);
        let image = frame_to_image(10, 6, &rgba, 4).unwrap();
        assert_eq!(image.size, [4, 2]);
        assert!(image.size.iter().all(|&s| s <= 4));
        assert_eq!(image.pixels[0], egui::Color32::from_rgb(0, 0, 7));
        assert_eq!(image.pixels[3], egui::Color32::from_rgb(9, 0, 7));
        assert_eq!(image.pixels[4], egui::Color32::from_rgb(0, 3, 7));
    }

    #[test]
    fn a_frame_of_the_wrong_length_or_size_is_refused() {
        assert!(frame_to_image(2, 2, &[0; 15], 4096).is_none());
        assert!(frame_to_image(2, 2, &[0; 17], 4096).is_none());
        assert!(frame_to_image(0, 2, &[], 4096).is_none());
        assert!(frame_to_image(2, 0, &[], 4096).is_none());
        assert!(frame_to_image(u32::MAX, u32::MAX, &[0; 4], 4096).is_none());
    }

    #[test]
    fn pictures_are_spaced_out() {
        let start = Instant::now();
        let mut gate = PublishGate::new(Duration::from_millis(100));
        assert_eq!(gate.wait(start), Duration::ZERO);
        gate.published(start);
        assert_eq!(gate.wait(start), Duration::from_millis(100));
        assert_eq!(
            gate.wait(start + Duration::from_millis(30)),
            Duration::from_millis(70)
        );
        assert_eq!(
            gate.wait(start + Duration::from_millis(100)),
            Duration::ZERO
        );
        assert_eq!(gate.wait(start + Duration::from_secs(5)), Duration::ZERO);
    }
}
