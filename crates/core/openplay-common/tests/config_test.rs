//! Tests of `AppConfig` and the UI settings: defaults, loading, creation on first
//! run, saving, the limits `validate` enforces, the system overlay, the STUN
//! server check, and look settings that must never stop the app from starting.
use openplay_common::{
    save_ui_settings, stun_uri, AppConfig, OpenPlayError, UiSettings, DEFAULT_PORT,
};
use std::fs;

#[test]
fn default_config_values() {
    let cfg = AppConfig::default();
    assert_eq!(cfg.port, DEFAULT_PORT);
    assert_eq!(cfg.max_bitrate_kbps, 6000);
    assert_eq!(cfg.framerate, 30);
    assert!(!cfg.force_sw_encode);
    assert!(cfg.airplay_enabled);
    assert!(cfg.miracast_enabled);
    assert!(!cfg.display_name.is_empty());
}

#[test]
fn save_and_load_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");

    let original = AppConfig {
        max_screens: 5,
        display_name: "TestDevice".to_string(),
        port: 9999,
        max_bitrate_kbps: 8000,
        framerate: 60,
        force_sw_encode: true,
        airplay_enabled: false,
        miracast_enabled: false,
        do_not_disturb_while_casting: false,
        compress_files: true,
        room_mode: true,
        room_admin_pin: "2468".to_string(),
        reach_relay: "relay.example.org".into(),
        reach_stun_server: "stun://stun.example.org:3478".into(),
        local_send_enabled: true,
        local_send_port: 7300,
        reduce_motion: true,
        icon_colour: "coral".to_string(),
        shortcuts: [("mute".to_string(), "Ctrl+J".to_string())].into(),
    };

    original.save_to(&path).unwrap();
    assert!(path.exists());

    let loaded = AppConfig::load_from(&path).unwrap();
    assert_eq!(loaded.display_name, "TestDevice");
    assert_eq!(loaded.port, 9999);
    assert_eq!(loaded.max_bitrate_kbps, 8000);
    assert_eq!(loaded.framerate, 60);
    assert!(loaded.force_sw_encode);
    assert!(!loaded.airplay_enabled);
    assert!(!loaded.miracast_enabled);
    assert!(!loaded.do_not_disturb_while_casting);
    assert!(loaded.local_send_enabled);
    assert_eq!(loaded.local_send_port, 7300);
    assert!(loaded.reduce_motion);
    assert_eq!(loaded.icon_colour, "coral");
    assert_eq!(loaded.shortcuts, original.shortcuts);
}

#[test]
fn do_not_disturb_is_on_by_default_and_for_old_files() {
    assert!(AppConfig::default().do_not_disturb_while_casting);

    // A config.toml written before the key existed must still get it on.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, b"display_name = \"X\"\nport = 7290\n").unwrap();
    assert!(
        AppConfig::load_from(&path)
            .unwrap()
            .do_not_disturb_while_casting
    );
}

#[test]
fn load_from_nonexistent_returns_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("does_not_exist.toml");

    let cfg = AppConfig::load_from(&path).unwrap();
    assert_eq!(cfg.port, DEFAULT_PORT);
}

#[test]
fn load_from_invalid_toml_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.toml");
    fs::write(&path, b"not valid toml ][").unwrap();

    assert!(AppConfig::load_from(&path).is_err());
}

#[test]
fn save_creates_parent_directories() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("deep").join("config.toml");

    AppConfig::default().save_to(&path).unwrap();
    assert!(path.exists());
}

#[test]
fn config_serializes_all_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");

    let cfg = AppConfig::default();
    cfg.save_to(&path).unwrap();

    let contents = fs::read_to_string(&path).unwrap();
    assert!(contents.contains("display_name"));
    assert!(contents.contains("port"));
    assert!(contents.contains("max_bitrate_kbps"));
    assert!(contents.contains("framerate"));
    assert!(contents.contains("force_sw_encode"));
    assert!(contents.contains("airplay_enabled"));
    assert!(contents.contains("miracast_enabled"));
}

#[test]
fn error_messages_include_context() {
    let e = OpenPlayError::Config("bad field".to_string());
    assert!(e.to_string().contains("bad field"));

    let e = OpenPlayError::Pipeline("element not found".to_string());
    assert!(e.to_string().contains("element not found"));

    let e = OpenPlayError::Timeout("no response".to_string());
    assert!(e.to_string().contains("no response"));
}

#[test]
fn error_from_io() {
    let io_err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
    let e: OpenPlayError = io_err.into();
    assert!(e.to_string().contains("denied"));
}

#[test]
fn default_config_is_valid() {
    assert!(AppConfig::default().validate().is_ok());
}

#[test]
fn validate_rejects_empty_display_name() {
    let cfg = AppConfig {
        display_name: "   ".to_string(),
        ..AppConfig::default()
    };
    let err = cfg.validate().unwrap_err();
    assert!(err.to_string().contains("display_name"));
}

#[test]
fn validate_rejects_zero_port() {
    let cfg = AppConfig {
        port: 0,
        ..AppConfig::default()
    };
    assert!(cfg.validate().is_err());
}

#[test]
fn validate_rejects_out_of_range_bitrate() {
    let mut cfg = AppConfig {
        max_bitrate_kbps: 0,
        ..AppConfig::default()
    };
    assert!(cfg.validate().is_err());

    cfg.max_bitrate_kbps = openplay_common::MAX_BITRATE_KBPS + 1;
    assert!(cfg.validate().is_err());
}

#[test]
fn validate_rejects_out_of_range_framerate() {
    let mut cfg = AppConfig {
        framerate: 0,
        ..AppConfig::default()
    };
    assert!(cfg.validate().is_err());

    cfg.framerate = openplay_common::MAX_FRAMERATE + 1;
    assert!(cfg.validate().is_err());
}

#[test]
fn validate_accepts_boundary_values() {
    let mut cfg = AppConfig {
        max_bitrate_kbps: openplay_common::MIN_BITRATE_KBPS,
        framerate: openplay_common::MIN_FRAMERATE,
        port: 1,
        ..AppConfig::default()
    };
    assert!(cfg.validate().is_ok());

    cfg.max_bitrate_kbps = openplay_common::MAX_BITRATE_KBPS;
    cfg.framerate = openplay_common::MAX_FRAMERATE;
    cfg.port = u16::MAX;
    assert!(cfg.validate().is_ok());
}

#[test]
fn load_validated_from_rejects_bad_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        b"display_name = \"X\"\nport = 7290\nmax_bitrate_kbps = 0\nframerate = 30\n\
          force_sw_encode = false\nairplay_enabled = true\nmiracast_enabled = true\n",
    )
    .unwrap();

    assert!(AppConfig::load_validated_from(&path).is_err());
}

#[test]
fn load_validated_from_accepts_good_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    AppConfig::default().save_to(&path).unwrap();

    let cfg = AppConfig::load_validated_from(&path).unwrap();
    assert!(cfg.validate().is_ok());
}

#[test]
fn constants_have_expected_values() {
    assert_eq!(DEFAULT_PORT, 7290);
    assert_eq!(openplay_common::PROTOCOL_VERSION, 3);
    assert!(openplay_common::MDNS_SERVICE_TYPE.contains("openplay"));
    assert!(openplay_common::AIRPLAY_MDNS_SERVICE_TYPE.contains("airplay"));
}

#[test]
fn load_or_create_at_writes_the_file_on_first_run() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("config.toml");
    assert!(!path.exists());

    let cfg = AppConfig::load_or_create_at(&path).unwrap();

    assert!(
        path.exists(),
        "first run should materialise the config file"
    );
    assert_eq!(cfg.port, DEFAULT_PORT);

    // The written file must match what we returned, and must round-trip.
    let reloaded = AppConfig::load_from(&path).unwrap();
    assert_eq!(reloaded.port, cfg.port);
    assert_eq!(reloaded.display_name, cfg.display_name);
    assert_eq!(reloaded.max_bitrate_kbps, cfg.max_bitrate_kbps);
}

#[test]
fn load_or_create_at_does_not_overwrite_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "port = 12345\n").unwrap();

    let cfg = AppConfig::load_or_create_at(&path).unwrap();

    assert_eq!(cfg.port, 12345);
    assert_eq!(fs::read_to_string(&path).unwrap(), "port = 12345\n");
}

#[test]
fn load_or_create_at_rejects_an_out_of_range_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "max_bitrate_kbps = 0\n").unwrap();

    let err = AppConfig::load_or_create_at(&path).unwrap_err();
    assert!(
        matches!(err, OpenPlayError::Config(_)),
        "expected a config error, got {err:?}"
    );
}

// --- room mode and the system-wide overlay ---------------------------------

#[test]
fn room_mode_is_off_by_default() {
    let cfg = AppConfig::default();
    assert!(!cfg.room_mode);
    assert!(cfg.room_admin_pin.is_empty());
}

#[test]
fn validate_checks_the_room_admin_pin() {
    let with_pin = |pin: &str| AppConfig {
        room_admin_pin: pin.to_string(),
        ..AppConfig::default()
    };
    assert!(with_pin("").validate().is_ok(), "empty means not set");
    assert!(with_pin("1234").validate().is_ok());
    assert!(with_pin("123456789012").validate().is_ok());
    for bad in ["123", "1234567890123", "12a4", " 1234", "１２３４"] {
        let err = with_pin(bad).validate().unwrap_err();
        assert!(err.to_string().contains("room_admin_pin"), "{bad:?}: {err}");
    }
}

#[test]
fn room_mode_without_a_pin_still_validates() {
    // The receiver must start (in normal mode, saying why) rather than refuse to
    // run at all, so this is not a config error.
    let cfg = AppConfig {
        room_mode: true,
        ..AppConfig::default()
    };
    assert!(cfg.validate().is_ok());
}

fn user_config() -> AppConfig {
    AppConfig {
        display_name: "User Name".to_string(),
        port: 9000,
        framerate: 60,
        ..AppConfig::default()
    }
}

#[test]
fn system_overlay_keys_win_and_the_rest_stay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receiver.toml");
    fs::write(
        &path,
        "display_name = \"Room 4.12\"\nroom_mode = true\nroom_admin_pin = \"9876\"\n",
    )
    .unwrap();

    let (cfg, mut locked) = user_config().with_system_overlay(&path).unwrap();
    assert_eq!(cfg.display_name, "Room 4.12");
    assert!(cfg.room_mode);
    assert_eq!(cfg.room_admin_pin, "9876");
    // Not in the system file: the user's values.
    assert_eq!(cfg.port, 9000);
    assert_eq!(cfg.framerate, 60);
    locked.sort();
    assert_eq!(locked, ["display_name", "room_admin_pin", "room_mode"]);
}

#[test]
fn system_room_mode_never_uses_the_users_pin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receiver.toml");
    fs::write(&path, "room_mode = true\n").unwrap();
    let user = AppConfig {
        room_admin_pin: "1111".to_string(),
        ..user_config()
    };

    let (cfg, _) = user.with_system_overlay(&path).unwrap();
    assert!(cfg.room_mode);
    // The user chose this PIN, so it must not unlock a board IT locked: with no
    // PIN the receiver refuses room mode instead.
    assert!(cfg.room_admin_pin.is_empty());
}

#[test]
fn users_own_room_mode_keeps_the_users_pin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receiver.toml");
    fs::write(&path, "display_name = \"Room 4.12\"\n").unwrap();
    let user = AppConfig {
        room_mode: true,
        room_admin_pin: "1111".to_string(),
        ..user_config()
    };

    let (cfg, _) = user.with_system_overlay(&path).unwrap();
    assert_eq!(cfg.room_admin_pin, "1111");
}

#[test]
fn system_overlay_missing_file_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, locked) = user_config()
        .with_system_overlay(&dir.path().join("absent.toml"))
        .unwrap();
    assert_eq!(cfg.display_name, "User Name");
    assert_eq!(cfg.port, 9000);
    assert!(locked.is_empty());
}

#[test]
fn system_overlay_is_validated_like_the_user_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receiver.toml");
    for (contents, field) in [
        ("port = 0\n", "port"),
        ("framerate = 999\n", "framerate"),
        ("room_admin_pin = \"12\"\n", "room_admin_pin"),
    ] {
        fs::write(&path, contents).unwrap();
        let err = user_config().with_system_overlay(&path).unwrap_err();
        assert!(matches!(err, OpenPlayError::Config(_)));
        let text = err.to_string();
        assert!(text.contains(field), "{contents:?}: {text}");
        assert!(text.contains("receiver.toml"), "names the file: {text}");
    }

    fs::write(&path, "port = \"not a number\"\n").unwrap();
    assert!(user_config().with_system_overlay(&path).is_err());
    fs::write(&path, "this is not toml").unwrap();
    assert!(user_config().with_system_overlay(&path).is_err());
}

#[test]
fn system_overlay_ignores_unknown_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receiver.toml");
    fs::write(&path, "room_mod = true\nport = 7300\n").unwrap();
    let (cfg, locked) = user_config().with_system_overlay(&path).unwrap();
    assert!(!cfg.room_mode);
    assert_eq!(cfg.port, 7300);
    assert_eq!(locked, ["port"]);
}

#[test]
fn system_receiver_config_path_is_etc_on_linux_only() {
    let path = AppConfig::system_receiver_config_path();
    if cfg!(target_os = "linux") {
        assert_eq!(
            path.as_deref(),
            Some(std::path::Path::new("/etc/openplay/receiver.toml"))
        );
    } else {
        assert!(path.is_none());
    }
}

#[test]
fn reach_names_no_server_by_default() {
    let cfg = AppConfig::default();
    assert_eq!(cfg.reach_relay, "");
    assert_eq!(cfg.reach_stun_server, "");
    assert_eq!(stun_uri(&cfg.reach_stun_server), Ok(None));
}

/// The form is the one `gst-inspect-1.0 webrtcbin` documents for `stun-server`.
#[test]
fn a_stun_server_is_written_the_way_webrtcbin_reads_it() {
    for (typed, uri) in [
        (
            "stun://stun.example.org:19302",
            "stun://stun.example.org:19302",
        ),
        ("stun:192.0.2.7:3478", "stun://192.0.2.7:3478"),
        (" stun.example.org ", "stun://stun.example.org:3478"),
    ] {
        assert_eq!(stun_uri(typed), Ok(Some(uri.to_string())), "{typed}");
    }
    for bad in [
        "turn://stun.example.org",
        "stun://",
        "stun://host:0",
        "stun://host:99999",
        "stun://user@host",
        "stun://host/path",
        "two words",
        "stun://[::1]:3478",
    ] {
        assert!(stun_uri(bad).is_err(), "{bad}");
        let cfg = AppConfig {
            reach_stun_server: bad.into(),
            ..AppConfig::default()
        };
        assert!(cfg.validate().is_err(), "{bad}");
    }
}
fn ui_settings(shortcuts: Vec<(&'static str, Option<String>)>) -> UiSettings<'static> {
    UiSettings {
        reduce_motion: Some(true),
        icon_colour: Some("teal"),
        shortcuts,
        ..Default::default()
    }
}

/// Other programs on the computer can ask for nothing till a person says so.
#[test]
fn local_send_is_off_by_default_and_its_switch_is_saved_alone() {
    let default = AppConfig::default();
    assert!(!default.local_send_enabled);
    assert_eq!(default.local_send_port, 7295);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "port = 7300 # mine\n").unwrap();
    assert!(!AppConfig::load_from(&path).unwrap().local_send_enabled);
    for on in [true, false] {
        let settings = UiSettings {
            local_send_enabled: Some(on),
            ..Default::default()
        };
        save_ui_settings(&path, &settings).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("port = 7300 # mine\nlocal_send_enabled = {on}\n")
        );
    }

    let no_port = AppConfig {
        local_send_port: 0,
        ..default
    };
    assert!(no_port.validate().is_err());
}

#[test]
fn a_bad_look_setting_never_stops_the_app_from_starting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "port = 7300\nreduce_motion = \"maybe\"\nicon_colour = 7\n\
         [shortcuts]\nmute = 5\nstats = \"T\"\n",
    )
    .unwrap();
    let cfg = AppConfig::load_or_create_at(&path).unwrap();
    assert_eq!(cfg.port, 7300);
    assert!(!cfg.reduce_motion);
    assert_eq!(cfg.shortcuts.len(), 1, "the good entry stays");
    assert_eq!(cfg.shortcuts["stats"], "T");

    fs::write(&path, "shortcuts = \"F1\"\n").unwrap();
    assert!(AppConfig::load_or_create_at(&path)
        .unwrap()
        .shortcuts
        .is_empty());
}

#[test]
fn saving_ui_settings_keeps_the_rest_of_the_file_and_its_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "# my file\ndisplay_name = \"Desk\" # the name\n\n# motion\nreduce_motion = false # off\n\
         \n[shortcuts]\n# mine\nmute = \"Q\"\nstats = \"T\"\nfrom_the_future = \"J\"\n",
    )
    .unwrap();
    save_ui_settings(
        &path,
        &ui_settings(vec![("mute", Some("F9".into())), ("stats", None)]),
    )
    .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    for kept in ["# my file", "# the name", "# motion", "# off", "# mine"] {
        assert!(text.contains(kept), "{kept:?} lost:\n{text}");
    }
    let cfg = AppConfig::load_validated_from(&path).unwrap();
    assert_eq!(cfg.display_name, "Desk");
    assert!(cfg.reduce_motion);
    assert_eq!(cfg.icon_colour, "teal");
    assert_eq!(cfg.shortcuts["mute"], "F9");
    assert!(!cfg.shortcuts.contains_key("stats"));
    assert_eq!(cfg.shortcuts["from_the_future"], "J");
}

#[test]
fn ui_settings_go_into_a_default_file_and_into_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    AppConfig::load_or_create_at(&path).unwrap();
    let new = dir.path().join("sub").join("new.toml");
    for path in [path, new] {
        save_ui_settings(&path, &ui_settings(vec![("mute", Some("F9".into()))])).unwrap();
        let cfg = AppConfig::load_validated_from(&path).unwrap();
        assert_eq!(cfg.shortcuts["mute"], "F9");
        assert_eq!(cfg.port, DEFAULT_PORT);
    }
}

#[test]
fn a_broken_file_is_not_overwritten_by_ui_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "not toml = = =").unwrap();
    assert!(save_ui_settings(&path, &ui_settings(vec![])).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "not toml = = =");
}

#[test]
fn system_overlay_can_set_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receiver.toml");
    fs::write(&path, "[shortcuts]\nmute = \"F9\"\n").unwrap();
    let (cfg, locked) = user_config().with_system_overlay(&path).unwrap();
    assert_eq!(cfg.shortcuts["mute"], "F9");
    assert_eq!(locked, ["shortcuts"]);
}

#[test]
fn ui_settings_leave_alone_what_was_not_changed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let before = "reduce_motion = true\nicon_colour = \"lime\"\n\n[shortcuts]\n\
                  stats = \"Enter\" # does not parse\nmute = \"F9\"\nundo = \"F9\"\n";
    fs::write(&path, before).unwrap();
    // Nothing changed: the file is the same, byte for byte.
    save_ui_settings(&path, &UiSettings::default()).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    // One shortcut changed: only its line.
    let only_draw = UiSettings {
        shortcuts: vec![("drawing", Some("F2".into()))],
        ..UiSettings::default()
    };
    save_ui_settings(&path, &only_draw).unwrap();
    let cfg = AppConfig::load_from(&path).unwrap();
    assert!(cfg.reduce_motion);
    assert_eq!(cfg.icon_colour, "lime");
    assert_eq!(cfg.shortcuts.len(), 4);
    assert_eq!(cfg.shortcuts["stats"], "Enter");
}

#[cfg(unix)]
#[test]
fn saving_keeps_a_link_and_the_permissions_and_leaves_no_temporary_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("dotfiles").join("openplay.toml");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    fs::write(&real, "room_admin_pin = \"2468\"\n").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("config.toml");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    save_ui_settings(&link, &ui_settings(vec![("mute", Some("F9".into()))])).unwrap();
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    let mode = fs::metadata(&real).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let cfg = AppConfig::load_from(&real).unwrap();
    assert_eq!(cfg.room_admin_pin, "2468");
    assert_eq!(cfg.shortcuts["mute"], "F9");
    for folder in [dir.path(), real.parent().unwrap()] {
        let names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(
            names.iter().all(|n| !n.to_string_lossy().ends_with(".new")),
            "{names:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_dangling_link_is_followed_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let dotfiles = dir.path().join("dotfiles");
    fs::create_dir(&dotfiles).unwrap();
    let link = dir.path().join("config.toml");
    // Relative, as dotfiles managers make them.
    std::os::unix::fs::symlink("dotfiles/openplay.toml", &link).unwrap();
    save_ui_settings(&link, &ui_settings(vec![("mute", Some("F9".into()))])).unwrap();
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    let cfg = AppConfig::load_from(&dotfiles.join("openplay.toml")).unwrap();
    assert_eq!(cfg.shortcuts["mute"], "F9");
}

#[test]
fn saves_at_the_same_time_lose_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    const NAMES: [&str; 8] = [
        "start_stop_cast",
        "stop_all_casts",
        "toggle_sound",
        "switch_page",
        "mute",
        "stats",
        "drawing",
        "undo",
    ];
    std::thread::scope(|scope| {
        for (i, name) in NAMES.into_iter().enumerate() {
            let path = &path;
            scope.spawn(move || {
                let settings = UiSettings {
                    shortcuts: vec![(name, Some(format!("F{}", i + 1)))],
                    ..UiSettings::default()
                };
                save_ui_settings(path, &settings).unwrap();
            });
        }
    });
    let cfg = AppConfig::load_from(&path).unwrap();
    assert_eq!(cfg.shortcuts.len(), NAMES.len(), "{:?}", cfg.shortcuts);
}

#[cfg(unix)]
#[test]
fn the_new_file_is_never_readable_by_others() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // No old file: owner only from the start.
    save_ui_settings(&path, &ui_settings(vec![])).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_temporary_file_left_by_a_crash_is_cleaned_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let stale = dir.path().join(".config.toml.openplay-save-99999.tmp");
    fs::write(&stale, "room_admin_pin = \"2468\"\n").unwrap();
    let theirs = dir.path().join(".config.toml.swp");
    fs::write(&theirs, "x").unwrap();
    save_ui_settings(&path, &ui_settings(vec![])).unwrap();
    assert!(
        !stale.exists(),
        "the stale copy with the PIN is still there"
    );
    assert!(theirs.exists(), "a file that is not ours was removed");
}

#[cfg(unix)]
#[test]
fn a_read_only_config_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "port = 7300\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    let err = save_ui_settings(&path, &ui_settings(vec![("mute", Some("F9".into()))]))
        .unwrap_err()
        .to_string();
    assert!(err.contains("read only"), "{err}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "port = 7300\n");
    let names: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(names.len(), 1, "a temporary file was left");
}
