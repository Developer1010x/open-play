//! The words of the About page: what OpenPlay is, how a share goes, every way to
//! connect, every feature with where it works, the systems it runs on, and where
//! to look for help. One text for all three programs and all systems, kept as
//! data, so the window and a command line print the same.
//!
//! What a line may say follows "Project status" in `CLAUDE.md`: a thing never
//! tried between two devices is called new or never tried here too.

/// A name with one line of what it is and one of where it works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub name: &'static str,
    pub what: &'static str,
    pub note: &'static str,
}

/// One system OpenPlay is made for. The only table of these facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct System {
    /// What `std::env::consts::OS` says on it.
    pub os: &'static str,
    pub name: &'static str,
    /// What is installed there.
    pub package: &'static str,
    /// How far it was tried.
    pub tried: &'static str,
}

/// The file of each system is in `packaging/` (the `.deb`, the `.dmg`, the
/// installer), `flatpak/` and `android/app/build.gradle.kts`; a test reads the
/// numbers from there.
pub const SYSTEMS: [System; 4] = [
    System {
        os: "linux",
        name: "Linux, 64-bit (x86_64)",
        package: "A .deb package made on Ubuntu 24.04, for that and newer. A Flatpak for other \
                  systems.",
        tried: "The system OpenPlay is tested on most. The Flatpak is new: tell us what you find.",
    },
    System {
        os: "macos",
        name: "macOS 13 or newer, Apple Silicon",
        package: "A .dmg with the app.",
        tried: "Not signed by Apple, so macOS asks before the first start. Casts and Quick Send \
                were tried by hand from a Mac.",
    },
    System {
        os: "windows",
        name: "Windows 10 or 11, 64-bit",
        package: "An installer (.exe).",
        tried: "New, and not signed: installed on one Windows 10 PC so far. Tell us what you \
                find.",
    },
    System {
        os: "android",
        name: "Android 8.0 or newer",
        package: "Two .apk files: the phone app shares and receives, the board app receives.",
        tried: "Tried on one tablet, never on a phone.",
    },
];

/// The names of features that are always written exactly so.
#[cfg(test)]
const EXACT_NAMES: [&str; 9] = [
    "Sound Only",
    "Second Screen",
    "Quick Send",
    "Shared Clipboard",
    "Notice Sync",
    "Pick Up",
    "Camera Link",
    "Reach",
    "Remote view",
];

const WHAT: [&str; 3] = [
    "OpenPlay shares a screen, sound, files, web links and the clipboard between your own \
     devices. It is free software and needs no account.",
    "The devices talk to each other directly on your own network. Nothing goes through a \
     server, unless you turn Reach on.",
    "What goes to another device with OpenPlay is encrypted between the two devices. A TV or \
     speaker without OpenPlay follows its own rules.",
];

const HOW: [&str; 4] = [
    "The receiving device shows itself on the network: open OpenPlay there, press Receive, \
     then Start receiving.",
    "On the sharing device press Share, choose the other device by its name, then press the \
     big Share button.",
    "A person at the receiving device presses Allow. Nothing starts before that.",
    "The first time, the receiving device shows a 6-digit code: type it on the sharing device. \
     A remembered device skips the code, never Allow.",
];

const WAYS: [Row; 10] = [
    Row {
        name: "On the same network",
        what: "Devices with OpenPlay on the same Wi-Fi or cable network find each other by \
               themselves.",
        note: "A guest Wi-Fi often blocks this.",
    },
    Row {
        name: "By address",
        what: "Press Not listed? on the Share page and type the address that the receiving \
               device shows.",
        note: "For a network where the devices do not find each other.",
    },
    Row {
        name: "Over a VPN",
        what: "With a VPN such as Tailscale on both devices, add the receiving device by its VPN \
               address. Port 7290 must be open in the firewall of the receiving device.",
        note: "New: tell us what you find.",
    },
    Row {
        name: "Reach",
        what: "Over the internet with an ID that works once, through a relay that you or a \
               friend runs. Allow and the code are asked every time. The relay passes the \
               set-up messages only, never the picture.",
        note: "Experimental, and off until you turn it on. Never tried between two networks.",
    },
    Row {
        name: "AirPlay screens",
        what: "A screen cast to a TV or box with AirPlay, but only to one that asks for no \
               pairing.",
        note: "Many of them will say no.",
    },
    Row {
        name: "AirPlay speakers",
        what: "Sound Only plays the computer's sound on a speaker or TV with AirPlay.",
        note: "From Linux. Never tried on a real speaker.",
    },
    Row {
        name: "Miracast screens",
        what: "A screen cast to a TV or adapter with Miracast.",
        note: "Built, not yet confirmed on a real screen.",
    },
    Row {
        name: "DLNA TVs",
        what: "Play a file sends one film or song to a TV on your network. The screen is not \
               shared.",
        note: "Never tried on a real TV.",
    },
    Row {
        name: "From an iPhone or a Mac",
        what: "Their screen mirroring can be shown on a receiving computer. Turn on Receive from \
               iPhone, iPad or Mac with OpenPlay's own receiver (beta) there. It is off at \
               every start, and asks for Allow and then a 4-digit code.",
        note: "Never tried with an iPhone, iPad or Mac on a computer. One has mirrored to an \
               Android tablet.",
    },
    Row {
        name: "Remote view",
        what: "Look at the screen of another computer over VNC. View only: no key and no mouse \
               move is sent.",
        note: "In the PC app, under More. Never tried with a real VNC server.",
    },
];

const FEATURES: [Row; 12] = [
    Row {
        name: "Share the screen",
        what: "The whole screen is shown on the other device. On Linux it can be one window.",
        note: "From Linux, a Mac, Windows and the Android phone app. Tested most from Linux.",
    },
    Row {
        name: "Share sound too",
        what: "The computer's sound goes with the picture. It is off until you tick it.",
        note: "From Linux. From Windows: new. Not from a Mac yet. Only to a device with OpenPlay.",
    },
    Row {
        name: "Sound Only",
        what: "The computer's sound without the screen.",
        note: "From Linux, to a device with OpenPlay or an AirPlay speaker. New: tell us what \
               you find.",
    },
    Row {
        name: "Second Screen",
        what: "The other device becomes an extra screen of this computer.",
        note: "From Linux with GNOME. From a Mac: experimental. Only to a device with OpenPlay.",
    },
    Row {
        name: "Several screens at once",
        what: "Share to up to 5 receiving devices at the same time. A receiving device shows up \
               to 4 senders together, or 5 if it is set so.",
        note: "At most one AirPlay and one Miracast screen among them.",
    },
    Row {
        name: "Quick Send",
        what: "Send files and folders, during a cast or without one. Nothing is saved until a \
               person at the other device accepts. Compress files while sending is a choice \
               under More options.",
        note: "Tried between a Mac and Linux. Without a cast: between computers only. On \
               Windows: new.",
    },
    Row {
        name: "Shared Clipboard",
        what: "During a cast, send the text you copied to the other device. The other device \
               asks first.",
        note: "New: tell us what you find.",
    },
    Row {
        name: "Pick Up",
        what: "Send one web link to the other device during a cast. It is shown with the name \
               of its site, and opens only when a person presses Open.",
        note: "New: tell us what you find.",
    },
    Row {
        name: "Touch control",
        what: "Control the computer from the Android phone app. The computer asks first.",
        note: "To Linux, to a Mac after you allow it in System Settings, and to Windows. Tried \
               only a little, and never on Windows.",
    },
    Row {
        name: "Notice Sync",
        what: "The phone's notifications are shown on the computer.",
        note: "From the Android phone app. Never tried with a real phone.",
    },
    Row {
        name: "Camera Link",
        what: "The phone's camera becomes a webcam of the computer.",
        note: "From the Android phone app to a Linux computer. Tried with one tablet.",
    },
    Row {
        name: "Drawing and presenter control",
        what: "On the receiving device, draw over the picture and choose what is shown, for a \
               person who presents at a board.",
        note: "Never tried on a real touch board.",
    },
];

/// Shown only by a build that has the speech engine (`captions-whisper`).
const CAPTIONS: Row = Row {
    name: "Live captions",
    what: "The receiving device writes what the sound of a cast says, over the picture. The \
           speech is worked out on that device and sent nowhere.",
    note: "In this build. New: tell us what you find.",
};

const SAFETY: [&str; 4] = [
    "Nothing is shown, saved, pasted, opened or controlled until a person at the other device \
     allows it. No timer ever says yes for you.",
    "The name on the question is chosen by the sender. Allow only a device you know.",
    "A remembered device skips the code, never Allow. Press Forget remembered devices on the \
     receiving device, and every device must type a code again.",
    "One thing is different, and it says so where you switch it on: the UxPlay receiver for \
     an iPhone or a Mac, on Linux and only where UxPlay is installed, asks for its code only.",
];

/// The switch of OpenPlay's own receiver for Apple devices, on the receiver's
/// waiting page under More. Here so that the window and this page use one text.
pub const APPLE_RX_SWITCH: &str =
    "Receive from iPhone, iPad or Mac with OpenPlay's own receiver (beta)";

/// Where problems are reported. Plain text: the page calls nothing on the network.
pub const PROJECT_PAGE: &str = "github.com/Developer1010x/open-play";

/// What only the running program knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Build {
    /// Whether this build has live captions.
    pub captions: bool,
    /// Whether this program has a Help page under More. The receive-only one
    /// has none.
    pub help: bool,
    /// The settings file, as it may stand on a screen that others see.
    pub settings: String,
    /// The folder of the certificate and the remembered devices, likewise.
    pub data: String,
}

/// One piece of the page, in the order it is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading(&'static str),
    Text(String),
    /// A numbered step.
    Step(usize, &'static str),
    Row {
        name: String,
        what: &'static str,
        note: String,
    },
}

/// The line under the title.
pub fn version_line() -> String {
    format!(
        "Version {}. Free software under the GNU General Public License, version 3 or later \
         ({}), with no warranty.",
        env!("CARGO_PKG_VERSION"),
        env!("CARGO_PKG_LICENSE")
    )
}

/// The whole page for a build on the system named `os` (`std::env::consts::OS`).
pub fn page(build: &Build, os: &str) -> Vec<Block> {
    fn texts(out: &mut Vec<Block>, texts: &[&str]) {
        out.extend(texts.iter().map(|t| Block::Text((*t).to_string())));
    }
    fn rows(out: &mut Vec<Block>, rows: &[Row]) {
        out.extend(rows.iter().map(|r| Block::Row {
            name: r.name.to_string(),
            what: r.what,
            note: r.note.to_string(),
        }));
    }
    let mut out = vec![Block::Text(version_line())];

    out.push(Block::Heading("What OpenPlay is"));
    texts(&mut out, &WHAT);

    out.push(Block::Heading("How it works"));
    out.extend(HOW.iter().enumerate().map(|(n, s)| Block::Step(n + 1, s)));

    out.push(Block::Heading("Ways to connect"));
    rows(&mut out, &WAYS);

    out.push(Block::Heading("What you can do"));
    rows(&mut out, &FEATURES);
    if build.captions {
        rows(&mut out, &[CAPTIONS]);
    }

    out.push(Block::Heading("What it runs on"));
    out.extend(SYSTEMS.iter().map(|s| Block::Row {
        name: if s.os == os {
            format!("{} (this computer)", s.name)
        } else {
            s.name.to_string()
        },
        what: s.package,
        note: s.tried.to_string(),
    }));

    out.push(Block::Heading("Your safety"));
    texts(&mut out, &SAFETY);

    out.push(Block::Heading("Help"));
    if build.help {
        out.push(Block::Text(
            "The Help page under More has the steps and the most common problems.".into(),
        ));
    }
    out.push(Block::Row {
        name: "The log".into(),
        what: "OpenPlay keeps no log file. It prints its log in the terminal it is started \
               from, so start it from a terminal to read it.",
        note: "For more lines, set RUST_LOG=debug before you start it.".into(),
    });
    out.push(Block::Row {
        name: "Settings".into(),
        what: "Most settings are on the Settings page under More. They are kept in one file, \
               and the remembered devices in one folder.",
        note: format!("File: {}\nFolder: {}", build.settings, build.data),
    });
    out.push(Block::Row {
        name: "Report a problem".into(),
        what: "Say what you did, what you saw, and the system of both devices. Leave out codes \
               and addresses.",
        note: format!("{PROJECT_PAGE}/issues"),
    });
    out
}

/// The page as plain text, for a terminal.
pub fn plain_text(build: &Build, os: &str) -> String {
    let mut text = String::from("About OpenPlay\n");
    for block in page(build, os) {
        match block {
            Block::Heading(title) => text.push_str(&format!("\n{title}\n")),
            Block::Text(words) => text.push_str(&format!("{words}\n")),
            Block::Step(n, step) => text.push_str(&format!("{n}. {step}\n")),
            Block::Row { name, what, note } => {
                let note = note.replace('\n', "\n    ");
                text.push_str(&format!("- {name}\n    {what}\n    {note}\n"));
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> Build {
        Build {
            captions: true,
            help: true,
            settings: "~/config.toml".into(),
            data: "~/data".into(),
        }
    }

    fn whole() -> String {
        plain_text(&build(), "linux")
    }

    /// A file of the repository, from its root.
    fn repo_file(path: &str) -> String {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");
        std::fs::read_to_string(format!("{root}/{path}")).unwrap()
    }

    #[test]
    fn a_feature_name_is_always_written_exactly() {
        let text = whole();
        let lower = text.to_lowercase();
        for name in EXACT_NAMES {
            let exact = text.matches(name).count();
            assert!(exact > 0, "{name} is not on the page");
            // "reach" inside another word would count here too: there is none.
            let any = lower.matches(&name.to_lowercase()).count();
            assert_eq!(exact, any, "{name} is written in another way somewhere");
        }
        // A row named like a feature is named exactly like it.
        for row in WAYS.iter().chain(&FEATURES) {
            for name in EXACT_NAMES {
                if row.name.eq_ignore_ascii_case(name) {
                    assert_eq!(row.name, name);
                }
            }
        }
    }

    /// `docs/features-map.md`: the names of the closest features of Apple are
    /// trademarks and do not belong in the app. AirPlay, iPhone and Mac name
    /// other people's things and stay.
    #[test]
    fn no_feature_carries_a_name_of_apple() {
        let lower = whole().to_lowercase();
        for name in [
            "AirDrop",
            "Handoff",
            "Sidecar",
            "Universal Control",
            "Universal Clipboard",
            "Continuity",
            "Screen Sharing",
        ] {
            assert!(
                !lower.contains(&name.to_lowercase()),
                "{name} is on the page"
            );
        }
        for row in WAYS.iter().chain(&FEATURES).chain([&CAPTIONS]) {
            for theirs in ["airplay", "iphone", "ipad", "mac"] {
                let own = EXACT_NAMES.contains(&row.name);
                assert!(
                    !own || !row.name.to_lowercase().contains(theirs),
                    "{}",
                    row.name
                );
            }
        }
    }

    /// The page names the switch by the text the receiver's window shows.
    #[test]
    fn the_switch_for_apple_devices_is_named_as_the_window_names_it() {
        let row = WAYS
            .iter()
            .find(|r| r.name == "From an iPhone or a Mac")
            .unwrap();
        assert!(row.what.contains(APPLE_RX_SWITCH), "{}", row.what);
        assert!(row.what.contains("Allow and then a 4-digit code"));
        // The switch of the UxPlay receiver is in no release file.
        assert!(!whole().contains("Receive from iPhone or Mac (AirPlay)"));
    }

    #[test]
    fn no_paragraph_is_a_wall_of_text() {
        for block in page(&build(), "linux") {
            let words = match &block {
                Block::Heading(_) => continue,
                Block::Text(t) => t.clone(),
                Block::Step(_, s) => (*s).to_string(),
                Block::Row { what, .. } => (*what).to_string(),
            };
            let sentences = words.matches(". ").count() + words.matches(": ").count() + 1;
            assert!(sentences <= 3, "{sentences} sentences: {words}");
            assert!(words.len() <= 260, "{} letters: {words}", words.len());
        }
    }

    #[test]
    fn the_page_has_its_seven_parts_in_order() {
        let headings: Vec<&str> = page(&build(), "linux")
            .iter()
            .filter_map(|b| match b {
                Block::Heading(h) => Some(*h),
                _ => None,
            })
            .collect();
        assert_eq!(
            headings,
            [
                "What OpenPlay is",
                "How it works",
                "Ways to connect",
                "What you can do",
                "What it runs on",
                "Your safety",
                "Help",
            ]
        );
    }

    #[test]
    fn captions_are_listed_only_by_a_build_that_has_them() {
        assert!(whole().contains(CAPTIONS.name));
        let without = Build {
            captions: false,
            ..build()
        };
        assert!(!plain_text(&without, "linux").contains(CAPTIONS.name));
    }

    #[test]
    fn the_help_page_is_named_only_by_a_program_that_has_one() {
        let line = "The Help page under More";
        assert!(whole().contains(line));
        let without = Build {
            help: false,
            ..build()
        };
        assert!(!plain_text(&without, "linux").contains(line));
    }

    #[test]
    fn every_system_comes_from_the_one_table_and_this_one_is_marked() {
        for system in SYSTEMS {
            let text = plain_text(&build(), system.os);
            assert_eq!(text.matches("(this computer)").count(), 1, "{}", system.os);
            assert!(text.contains(&format!("{} (this computer)", system.name)));
            for other in SYSTEMS {
                assert!(text.contains(other.name) && text.contains(other.package));
                assert!(text.contains(other.tried));
            }
        }
        assert!(!plain_text(&build(), "freebsd").contains("(this computer)"));
        assert!(SYSTEMS.iter().any(|s| s.os == std::env::consts::OS));
    }

    /// The numbers on the page are the ones the packages are built with.
    #[test]
    fn the_facts_are_those_of_the_packaging_files_and_the_code() {
        let system = |os: &str| SYSTEMS.iter().find(|s| s.os == os).unwrap();

        let gradle = repo_file("android/app/build.gradle.kts");
        assert!(gradle.contains("minSdk = 26"), "Android 8.0 is API 26");
        assert!(system("android").name.contains("Android 8.0"));
        for flavour in ["create(\"phone\")", "create(\"board\")"] {
            assert!(gradle.contains(flavour));
        }

        let dmg = repo_file("packaging/build-dmg.sh");
        assert!(dmg.contains("<key>LSMinimumSystemVersion</key><string>13.0</string>"));
        assert!(system("macos").name.contains("macOS 13"));
        assert!(repo_file("docs/releasing.md").contains("macos-arm64.dmg"));

        let installer = repo_file("packaging/windows/openplay.iss");
        assert!(installer.contains("ArchitecturesAllowed=x64compatible"));
        assert!(system("windows").name.contains("64-bit"));

        assert!(repo_file("docs/releasing.md").contains("_amd64.deb"));
        assert!(repo_file(".github/workflows/release.yml").contains("ubuntu-24.04"));
        assert!(system("linux").package.contains("Ubuntu 24.04"));

        let text = whole();
        assert!(text.contains(&format!("Port {} ", openplay_common::DEFAULT_PORT)));
        assert!(text.contains(&format!(
            "up to {} senders together, or {} if",
            openplay_common::DEFAULT_SCREENS,
            openplay_common::MAX_SCREENS
        )));
        assert_eq!(env!("CARGO_PKG_LICENSE"), "GPL-3.0-or-later");
        assert!(repo_file("LICENSE").contains("Version 3, 29 June 2007"));
        assert!(repo_file("README.md").contains(&format!("https://{PROJECT_PAGE}/issues")));
    }

    #[test]
    fn the_rules_of_allow_are_said_as_they_are() {
        let text = whole();
        for wanted in [
            "A remembered device skips the code, never Allow.",
            "No timer ever says yes for you.",
            "The name on the question is chosen by the sender.",
            "Forget remembered devices",
            "6-digit code",
        ] {
            assert!(text.contains(wanted), "{wanted}");
        }
    }
}
