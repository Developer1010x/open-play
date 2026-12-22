//! Receivers the user added by address, kept across restarts.
//!
//! One small JSON file in the data directory holds the name, address, port and
//! protocol of each. It holds no secret: never a certificate fingerprint and never
//! a code. A remembered OpenPlay receiver comes back as `ManualOpenPlay`, so it
//! stays unpinned and the sender still goes through Allow and then the 6-digit code.
//! Nothing read from the file, or from the network, can pin or unpin anything.
//!
//! A missing, damaged or oversized file is ignored: the sender starts with no
//! remembered receivers and nothing panics.

use std::io::{self, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::receiver_list::{clean_name, DiscoveredReceiver, MiracastMode, Protocol};

/// File name inside the data directory.
const FILE_NAME: &str = "manual-receivers.json";
/// Most receivers read from the file. Same as the list's own limit.
const MAX_ENTRIES: usize = 64;
/// Largest file we read. 64 short entries are far under this.
const MAX_FILE_BYTES: u64 = 256 * 1024;
/// Longest address text (an IPv6 address is 45 characters, a MAC 17).
const MAX_ADDRESS_CHARS: usize = 64;

/// Where the file lives.
pub(crate) fn default_path() -> PathBuf {
    openplay_common::data_dir().join(FILE_NAME)
}

#[derive(Serialize, Deserialize)]
struct Entry {
    name: String,
    /// "openplay", "airplay" or "miracast".
    protocol: String,
    /// An IP address, or a MAC address for Wi-Fi Direct.
    address: String,
    /// Absent for Wi-Fi Direct.
    port: Option<u16>,
}

#[derive(Serialize, Deserialize, Default)]
struct File {
    #[serde(default)]
    receivers: Vec<serde_json::Value>,
}

fn protocol_name(p: Protocol) -> &'static str {
    match p {
        Protocol::OpenPlay => "openplay",
        Protocol::AirPlay => "airplay",
        Protocol::Miracast => "miracast",
    }
}

fn entry_of(r: &DiscoveredReceiver) -> Option<Entry> {
    if !r.is_manual() {
        return None;
    }
    let protocol = protocol_name(r.protocol()).to_string();
    let name = r.display_name().to_string();
    if let DiscoveredReceiver::Miracast(m) = r {
        if let MiracastMode::WifiDirect { device_address } = &m.mode {
            return Some(Entry {
                name,
                protocol,
                address: device_address.clone(),
                port: None,
            });
        }
    }
    let addr = r.addr()?;
    Some(Entry {
        name,
        protocol,
        address: addr.ip().to_string(),
        port: Some(addr.port()),
    })
}

fn receiver_of(e: Entry) -> Option<DiscoveredReceiver> {
    if e.address.chars().count() > MAX_ADDRESS_CHARS {
        return None;
    }
    let name = clean_name(&e.name);
    let protocol = match e.protocol.as_str() {
        "openplay" => Protocol::OpenPlay,
        "airplay" => Protocol::AirPlay,
        "miracast" => Protocol::Miracast,
        _ => return None,
    };
    if e.port.is_none() {
        // Only a Wi-Fi Direct sink has no port; same check as the add dialog.
        let mac = e.address.trim();
        let ok = protocol == Protocol::Miracast
            && mac.len() >= 11
            && mac.len() <= 17
            && mac.contains(':')
            && mac.chars().all(|c| c.is_ascii_hexdigit() || c == ':');
        return ok.then(|| DiscoveredReceiver::manual_p2p(name, mac.to_string()));
    }
    let port = e.port.filter(|p| *p != 0)?;
    let ip: IpAddr = e.address.trim().parse().ok()?;
    Some(DiscoveredReceiver::manual_ip(protocol, name, ip, port))
}

/// Reads the remembered receivers. Never fails: on any problem it returns what it
/// could use (possibly nothing). A file which does not parse is moved aside so the
/// next save does not overwrite it.
pub(crate) fn load(path: &Path) -> Vec<DiscoveredReceiver> {
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                warn!("Cannot read the remembered receivers: {e}");
            }
            return Vec::new();
        }
    };
    if len > MAX_FILE_BYTES {
        warn!("The remembered receivers file is too large; ignoring it");
        move_aside(path);
        return Vec::new();
    }
    let parsed = std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice::<File>(&b).map_err(|e| e.to_string()));
    let file = match parsed {
        Ok(f) => f,
        Err(e) => {
            warn!("The remembered receivers file is damaged ({e}); ignoring it");
            move_aside(path);
            return Vec::new();
        }
    };
    let mut out: Vec<DiscoveredReceiver> = Vec::new();
    for value in file.receivers.into_iter().take(MAX_ENTRIES) {
        let Some(r) = serde_json::from_value::<Entry>(value)
            .ok()
            .and_then(receiver_of)
        else {
            continue;
        };
        if !out.iter().any(|o| o.key() == r.key()) {
            out.push(r);
        }
    }
    out
}

fn move_aside(path: &Path) {
    let _ = std::fs::rename(path, path.with_extension("bad"));
}

/// Writes the user-added receivers of `receivers` (others are skipped), atomically:
/// a side file first, then a rename, so a crash leaves the old file whole.
pub(crate) fn save<'a>(
    path: &Path,
    receivers: impl IntoIterator<Item = &'a DiscoveredReceiver>,
) -> io::Result<()> {
    let entries: Vec<serde_json::Value> = receivers
        .into_iter()
        .filter_map(entry_of)
        .take(MAX_ENTRIES)
        .map(|e| serde_json::to_value(e).unwrap_or(serde_json::Value::Null))
        .collect();
    let bytes = serde_json::to_vec_pretty(&File { receivers: entries })
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn sample() -> Vec<DiscoveredReceiver> {
        vec![
            DiscoveredReceiver::manual_ip(
                Protocol::OpenPlay,
                "Board".into(),
                ip("192.168.1.5"),
                7290,
            ),
            DiscoveredReceiver::manual_ip(Protocol::AirPlay, "TV".into(), ip("10.0.0.7"), 7000),
            DiscoveredReceiver::manual_ip(Protocol::Miracast, "Sink".into(), ip("fd00::9"), 7236),
            DiscoveredReceiver::manual_p2p("Direct".into(), "aa:bb:cc:dd:ee:ff".into()),
        ]
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        let before = sample();
        save(&path, &before).unwrap();
        let after = load(&path);
        let keys = |v: &[DiscoveredReceiver]| v.iter().map(|r| r.key()).collect::<Vec<_>>();
        assert_eq!(keys(&before), keys(&after));
        assert_eq!(after[0].display_name(), "Board");
        assert_eq!(
            after[0].addr(),
            Some(SocketAddr::new(ip("192.168.1.5"), 7290))
        );
        assert_eq!(after[1].addr().unwrap().port(), 7000);
        assert!(after[3].is_wifi_direct());
        assert!(!path.with_extension("tmp").exists());
    }

    #[test]
    fn a_loaded_openplay_entry_is_manual_and_unpinned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        save(&path, &sample()).unwrap();
        let loaded = load(&path);
        assert!(matches!(
            loaded[0],
            DiscoveredReceiver::ManualOpenPlay { .. }
        ));
        assert_eq!(loaded[0].fingerprint(), None);
        // No secret or fingerprint field is ever written.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("fingerprint") && !text.contains("code"));
        // A hand-edited file cannot add a fingerprint: unknown fields are ignored.
        std::fs::write(
            &path,
            r#"{"receivers":[{"name":"X","protocol":"openplay","address":"10.0.0.2","port":7290,"fingerprint":"ab"}]}"#,
        )
        .unwrap();
        let loaded = load(&path);
        assert!(matches!(
            loaded[0],
            DiscoveredReceiver::ManualOpenPlay { .. }
        ));
        assert_eq!(loaded[0].fingerprint(), None);
    }

    /// A Reach ID works once and is nobody else's business.
    #[test]
    fn a_reach_id_is_never_saved_nor_read_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        let target =
            crate::casting::ReachTarget::typed("relay.example.org", "0000-0000-000", "").unwrap();
        save(&path, &[DiscoveredReceiver::reach(target)]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("0000") && !text.contains("relay"), "{text}");
        std::fs::write(
            &path,
            r#"{"receivers":[{"name":"X","protocol":"reach","address":"0000-0000-000"}]}"#,
        )
        .unwrap();
        assert!(load(&path).is_empty());
    }

    #[test]
    fn only_receivers_added_by_hand_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        let mut list = sample();
        list.push(DiscoveredReceiver::Miracast(
            crate::receiver_list::MiracastReceiver {
                display_name: "Found".into(),
                mode: MiracastMode::Infrastructure {
                    addr: ip("10.0.0.9"),
                    port: 7236,
                },
                discovered_name: Some("found._display._tcp.local.".into()),
            },
        ));
        save(&path, &list).unwrap();
        assert_eq!(load(&path).len(), 4);
    }

    #[test]
    fn missing_file_loads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(&dir.path().join("none.json")).is_empty());
    }

    #[test]
    fn a_damaged_file_is_ignored_and_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        std::fs::write(&path, b"{ this is not json \xff\xfe").unwrap();
        assert!(load(&path).is_empty());
        assert!(!path.exists());
        assert!(path.with_extension("bad").exists());
        // The sender can save again afterwards.
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path).len(), 4);
    }

    #[test]
    fn bad_entries_are_skipped_and_good_ones_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        std::fs::write(
            &path,
            r#"{"receivers":[
              {"name":"ok","protocol":"openplay","address":"10.0.0.2","port":7290},
              {"name":"nope","protocol":"carrier-pigeon","address":"10.0.0.3","port":1},
              {"name":"badip","protocol":"airplay","address":"not an ip","port":7000},
              {"name":"zero","protocol":"airplay","address":"10.0.0.4","port":0},
              {"name":"badmac","protocol":"miracast","address":"zz","port":null},
              {"name":"openplay-p2p","protocol":"openplay","address":"aa:bb:cc:dd:ee:ff"},
              42,
              {"name":"ok","protocol":"openplay","address":"10.0.0.2","port":7290}
            ]}"#,
        )
        .unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.len(), 1, "{loaded:?}");
        assert_eq!(loaded[0].display_name(), "ok");
    }

    #[test]
    fn entries_and_strings_are_capped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        let many: Vec<String> = (0..100)
            .map(|i| {
                format!(
                    r#"{{"name":"n{i}","protocol":"airplay","address":"10.0.{}.{}","port":7000}}"#,
                    i / 200,
                    i + 1
                )
            })
            .collect();
        std::fs::write(&path, format!(r#"{{"receivers":[{}]}}"#, many.join(","))).unwrap();
        assert_eq!(load(&path).len(), MAX_ENTRIES);

        let long = "x".repeat(500);
        std::fs::write(
            &path,
            format!(r#"{{"receivers":[{{"name":"{long}","protocol":"openplay","address":"10.0.0.2","port":1}}]}}"#),
        )
        .unwrap();
        assert_eq!(load(&path)[0].display_name().chars().count(), 64);

        // A name of hidden characters becomes the plain fallback.
        std::fs::write(
            &path,
            r#"{"receivers":[{"name":"\u202e\u200b","protocol":"openplay","address":"10.0.0.2","port":1}]}"#,
        )
        .unwrap();
        assert_eq!(load(&path)[0].display_name(), "Unnamed screen");

        // An oversized file is ignored as a whole.
        std::fs::write(&path, vec![b' '; (MAX_FILE_BYTES + 1) as usize]).unwrap();
        assert!(load(&path).is_empty());
    }

    #[test]
    fn removing_one_and_saving_forgets_only_that_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        let mut list = sample();
        save(&path, &list).unwrap();
        let gone = list.remove(1).key();
        save(&path, &list).unwrap();
        let after = load(&path);
        assert_eq!(after.len(), 3);
        assert!(after.iter().all(|r| r.key() != gone));
    }
}
