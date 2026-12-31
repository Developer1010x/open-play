//! The whole window with made-up screens and casts, for the layout tests and for
//! `examples/ui_shots.rs`. No network, no status icon, no real name, and nothing of
//! this computer's own settings is read or written.

use std::path::Path;

use openplay_common::AppConfig;
use openplay_sender::{MadeUp, SenderApp};
use openplay_ui as theme;

use super::{errors, local_send, App, Page};

/// The states of the window that are drawn, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    Welcome,
    NothingFound,
    OneScreen,
    Chosen,
    ManyScreens,
    MoreOptions,
    Code,
    TwoCasts,
    LinkWaits,
    Problem,
    NotListed,
    OtherNetwork,
    Receive,
    ReceiveProblem,
    RemoteView,
    Help,
    About,
    Settings,
    Shortcuts,
}

impl Scene {
    pub const ALL: [Scene; 19] = [
        Scene::Welcome,
        Scene::NothingFound,
        Scene::OneScreen,
        Scene::Chosen,
        Scene::ManyScreens,
        Scene::MoreOptions,
        Scene::Code,
        Scene::TwoCasts,
        Scene::LinkWaits,
        Scene::Problem,
        Scene::NotListed,
        Scene::OtherNetwork,
        Scene::Receive,
        Scene::ReceiveProblem,
        Scene::RemoteView,
        Scene::Help,
        Scene::About,
        Scene::Settings,
        Scene::Shortcuts,
    ];

    fn sharing(self) -> MadeUp {
        let one = MadeUp {
            screens: 1,
            ..MadeUp::default()
        };
        match self {
            Scene::OneScreen => one,
            Scene::Chosen => MadeUp {
                screens: 3,
                chosen: true,
                ..one
            },
            Scene::ManyScreens => MadeUp {
                screens: 20,
                long_names: true,
                chosen: true,
                ..one
            },
            Scene::MoreOptions => MadeUp {
                screens: 2,
                chosen: true,
                options: true,
                ..one
            },
            Scene::Code => MadeUp {
                screens: 2,
                casts: 1,
                code: true,
                ..one
            },
            Scene::TwoCasts => MadeUp {
                screens: 3,
                casts: 2,
                ..one
            },
            Scene::LinkWaits => MadeUp {
                casts: 1,
                link: true,
                ..one
            },
            Scene::Problem => MadeUp {
                chosen: true,
                problem: true,
                ..one
            },
            Scene::NotListed => MadeUp {
                not_listed: true,
                ..one
            },
            Scene::OtherNetwork => MadeUp {
                other_network: true,
                ..one
            },
            _ => MadeUp::default(),
        }
    }
}

/// The window showing `scene`. `dir` is an empty folder for the settings file.
pub fn window(ctx: &egui::Context, scene: Scene, dir: &Path) -> App {
    let config = AppConfig {
        display_name: "My computer".into(),
        reduce_motion: true,
        ..AppConfig::default()
    };
    let shell = theme::Shell::new(ctx, theme::Host::App, &config, dir.join("config.toml"));
    let sender = SenderApp::made_up(config.clone(), &scene.sharing());
    // Switched off, as it is at first, so nothing listens.
    let local_send = local_send::LocalSend::in_folder(
        ctx,
        sender.runtime(),
        &config,
        dir.join("config.toml"),
        dir.to_path_buf(),
    );
    let mut app = App::new(config, shell, sender, local_send);
    app.page = match scene {
        Scene::Welcome => Page::Welcome,
        Scene::Receive | Scene::ReceiveProblem => Page::Receive,
        Scene::RemoteView => Page::RemoteView,
        _ => Page::Share,
    };
    match scene {
        Scene::ReceiveProblem => {
            let raw = "Failed to bind the signaling port: Address already in use";
            app.receive_error = Some(errors::receiving(raw));
        }
        Scene::Help => app.shell.open_help(),
        Scene::About => app.shell.open_about(),
        Scene::Settings => app.shell.open_settings(),
        Scene::Shortcuts => app.shell.open_shortcuts(),
        _ => {}
    }
    app
}
