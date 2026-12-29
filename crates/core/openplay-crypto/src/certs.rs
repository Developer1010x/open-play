//! `CertificateManager`: generates, saves, loads and fingerprints the receiver's
//! self-signed ECDSA P-256 certificate and key. Also sets who may read the key
//! file and the data directory.
use anyhow::{Context, Result};
use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use std::path::{Path, PathBuf};
use tracing::{debug, info, warn};

use crate::certificate_fingerprint;

const CERT_FILENAME: &str = "openplay.crt.pem";
const KEY_FILENAME: &str = "openplay.key.pem";

/// Private key file mode: owner only.
///
/// The certificate fingerprint is the only identity in the whole system, so
/// anyone with a copy of this key can fully impersonate the receiver. No group
/// bits and no other bits, at any point of time, not even between creating the
/// file and writing to it.
#[cfg(unix)]
const KEY_MODE: u32 = 0o600;

/// Data directory mode: owner only.
///
/// If other users can write to the directory, they can put a symlink in place
/// of the key file before it is created. So the directory mode is also part of
/// the key's protection. This also follows the XDG Base Directory spec, which
/// asks for 0700 when a data directory is created on demand.
#[cfg(unix)]
const DATA_DIR_MODE: u32 = 0o700;

/// Handles TLS certificates for OpenPlay.
///
/// First run generates a self-signed ECDSA P-256 certificate and saves it.
/// Later runs load the saved one from disk.
pub struct CertificateManager {
    cert_pem: String,
    key_pem: String,
    cert_der: Vec<u8>,
    fingerprint: String,
}

impl CertificateManager {
    /// Loads the certificate from `data_dir`, or generates a new one.
    pub fn load_or_generate(data_dir: &Path) -> Result<Self> {
        create_data_dir(data_dir)?;

        let cert_path = data_dir.join(CERT_FILENAME);
        let key_path = data_dir.join(KEY_FILENAME);

        if cert_path.exists() && key_path.exists() {
            debug!("Loading existing certificate from {}", cert_path.display());
            Self::load_from_files(&cert_path, &key_path)
        } else {
            if is_half_identity(&cert_path, &key_path) {
                warn!(
                    cert = %cert_path.display(),
                    key = %key_path.display(),
                    "Only one of the certificate and key files exists. Generating a NEW \
                     identity: the fingerprint changes and every sender must pair again."
                );
            }
            info!("Generating new ECDSA P-256 certificate");
            let manager = Self::generate()?;
            manager.save_to_files(&cert_path, &key_path)?;
            Ok(manager)
        }
    }

    /// Generates a new self-signed ECDSA P-256 certificate.
    pub fn generate() -> Result<Self> {
        let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .context("Failed to generate ECDSA key pair")?;

        let mut params = CertificateParams::new(vec!["openplay.local".to_string()])
            .context("Failed to create certificate params")?;
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = rcgen::date_time_ymd(2034, 1, 1);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "OpenPlay Device");

        let cert = params
            .self_signed(&key_pair)
            .context("Failed to sign certificate")?;

        let cert_pem = cert.pem();
        let key_pem = key_pair.serialize_pem();
        let cert_der = cert.der().to_vec();
        let fingerprint = certificate_fingerprint(&cert_der);

        info!(fingerprint = %fingerprint, "Generated new certificate");

        Ok(Self {
            cert_pem,
            key_pem,
            cert_der,
            fingerprint,
        })
    }

    fn load_from_files(cert_path: &Path, key_path: &Path) -> Result<Self> {
        let cert_pem =
            std::fs::read_to_string(cert_path).context("Failed to read certificate file")?;

        // A key not written by this process (restored from backup, unpacked
        // from an archive, or left by an older build) may be at 0644. Check
        // before using it, else an exposed identity gets reused silently for
        // the whole life of the install.
        enforce_key_permissions(key_path)?;

        let key_pem = std::fs::read_to_string(key_path).context("Failed to read key file")?;

        // Parse the PEM and take the DER, for fingerprinting
        let cert_der = {
            let certs = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
                .collect::<Result<Vec<_>, _>>()
                .context("Failed to parse certificate PEM")?;
            certs
                .into_iter()
                .next()
                .context("No certificates found in PEM file")?
                .to_vec()
        };

        let fingerprint = certificate_fingerprint(&cert_der);
        debug!(fingerprint = %fingerprint, "Loaded existing certificate");

        Ok(Self {
            cert_pem,
            key_pem,
            cert_der,
            fingerprint,
        })
    }

    fn save_to_files(&self, cert_path: &Path, key_path: &Path) -> Result<()> {
        // Key first, then certificate. The certificate is what marks an
        // identity as complete, so a crash in between leaves a key only, which
        // is reported as a half identity instead of loading a mismatched pair.
        // The certificate is public, so its default mode is fine.
        write_atomic(key_path, &self.key_pem, true)?;
        write_atomic(cert_path, &self.cert_pem, false)?;

        info!(
            cert = %cert_path.display(),
            key = %key_path.display(),
            "Saved certificate and key"
        );
        Ok(())
    }

    /// The certificate in PEM format.
    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    /// The private key in PEM format.
    pub fn key_pem(&self) -> &str {
        &self.key_pem
    }

    /// The certificate in DER format.
    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    /// SHA-256 fingerprint of the certificate.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Path of the certificate file.
    pub fn cert_path(data_dir: &Path) -> PathBuf {
        data_dir.join(CERT_FILENAME)
    }

    /// Path of the key file.
    pub fn key_path(data_dir: &Path) -> PathBuf {
        data_dir.join(KEY_FILENAME)
    }
}

/// Creates `data_dir`, owner-only on platforms which have file modes.
///
/// On Unix the mode applies to every path component created by this call. All
/// of them are inside the user's own data home, so 0700 is correct for each.
///
/// On Windows nothing is set here: the directory and every file in it take the
/// parent's access list. Both apps pass `openplay_common::data_dir()`, which is
/// `%APPDATA%\openplay\OpenPlay\data`, inside the user's profile (a test in
/// `openplay-common/src/paths.rs` holds it there). A profile as Windows creates
/// it gives access to the user, SYSTEM and Administrators, so that is who can
/// read the key. It is not owner-only: an administrator can read it, `%APPDATA%`
/// is the part of a profile that a domain may copy to a server or redirect to a
/// network share, and a key moved in from another folder keeps the access list
/// it had there. Setting and checking an owner-only list needs the security
/// APIs of the `windows` crate, which this crate does not depend on. Better to
/// say this clearly than to suggest a guarantee which is not there.
fn create_data_dir(data_dir: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(DATA_DIR_MODE);
    }

    builder
        .create(data_dir)
        .with_context(|| format!("Failed to create data dir: {}", data_dir.display()))
}

/// Opens `path` truncated for writing, after *first* making it readable by the
/// owner only.
///
/// The order is the main point here. `std::fs::write` creates with
/// `0o666 & !umask`, which is 0644 with the usual umask. If we chmod after
/// that, any local user can open the key in between, and a descriptor opened at
/// that time keeps working even after the chmod. Passing the mode to `open`
/// closes this gap for new files. The `set_permissions` below closes it for a
/// file which was already there. Both happen before the caller writes anything.
///
/// `create_new` would be even stronger, as `O_EXCL` does not follow a symlink
/// planted by someone else at this path. But we cannot use it, because we also
/// have to overwrite the key of a previous run, and exclusive creation fails
/// in that case. [`create_data_dir`] stops other users from writing to the
/// directory, which closes the same hole from the other side.
///
/// On Windows the file takes the directory's ACL and no owner-only ACL is set.
/// See [`create_data_dir`] for the reason.
fn open_private_file(path: &Path) -> Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(KEY_MODE);
    }

    let file = options
        .open(path)
        .with_context(|| format!("Failed to open {} for writing", path.display()))?;

    // The `mode` above applies only if this call creates the file. A key
    // restored from backup at 0644 keeps that mode, so tighten the descriptor
    // itself. This is fchmod: no second path lookup, so no race.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(KEY_MODE))
            .with_context(|| format!("Failed to restrict permissions on {}", path.display()))?;
    }

    Ok(file)
}

/// Writes `contents` to `path` via a temp file in the same directory: any
/// stale temp (it may be a symlink or have loose permissions) is removed first,
/// the data is synced, and only then renamed over `path`. A crash leaves either
/// the old file or the whole new one, never half of it. A private file is
/// created at 0600 from the start.
fn write_atomic(path: &Path, contents: &str, private: bool) -> Result<()> {
    use std::io::Write;

    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    match std::fs::remove_file(&temp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(e).with_context(|| format!("Failed to remove stale {}", temp.display()))
        }
        _ => {}
    }

    let mut file = if private {
        open_private_file(&temp)?
    } else {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .with_context(|| format!("Failed to create {}", temp.display()))?
    };
    file.write_all(contents.as_bytes())
        .with_context(|| format!("Failed to write {}", temp.display()))?;
    file.sync_all()
        .with_context(|| format!("Failed to flush {}", temp.display()))?;
    drop(file);
    std::fs::rename(&temp, path).with_context(|| format!("Failed to replace {}", path.display()))
}

/// True when exactly one of the two identity files exists. Generating a new
/// identity then changes the fingerprint every sender has pinned, so the
/// caller must say so loudly.
fn is_half_identity(cert_path: &Path, key_path: &Path) -> bool {
    cert_path.exists() != key_path.exists()
}

/// Tightens a key file which other users can read, and logs a clear warning.
///
/// We repair it instead of refusing, so a working receiver keeps working.
/// Refusing would leave a user stuck just for restoring a backup, with manual
/// `chmod` as the only way out. The warning tells what chmod cannot fix: the
/// key may already be copied, and only regenerating it solves that.
#[cfg(unix)]
fn enforce_key_permissions(key_path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = std::fs::metadata(key_path)
        .with_context(|| format!("Failed to stat key file: {}", key_path.display()))?;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 == 0 {
        return Ok(());
    }

    warn!(
        path = %key_path.display(),
        mode = %format!("{mode:04o}"),
        "Private key is accessible to other users. Tightening it to 0600, but \
         it may already have been copied — anyone holding a copy can impersonate \
         this receiver. Delete the key and restart OpenPlay to generate a new \
         identity if this machine has other users."
    );

    std::fs::set_permissions(key_path, std::fs::Permissions::from_mode(KEY_MODE))
        .with_context(|| format!("Failed to restrict permissions on {}", key_path.display()))
}

/// Windows has no mode bits, and the key's access list is not read: a key that
/// other users can read is loaded without a warning. See [`create_data_dir`]
/// for what protects it there.
#[cfg(not(unix))]
fn enforce_key_permissions(_key_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    /// Permission bits of an existing path.
    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path)
            .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()))
            .permissions()
            .mode()
            & 0o777
    }

    /// Sets a file to `mode`, to act like a backup restore, an unpacked archive,
    /// or a key written by an older OpenPlay build.
    #[cfg(unix)]
    fn place_file_with_mode(path: &Path, contents: &str, mode: u32) {
        std::fs::write(path, contents).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(mode_of(path), mode, "test setup did not take effect");
    }

    #[test]
    fn test_generate_certificate() {
        let mgr = CertificateManager::generate().unwrap();
        assert!(!mgr.cert_pem().is_empty());
        assert!(!mgr.key_pem().is_empty());
        assert!(!mgr.cert_der().is_empty());
        assert!(!mgr.fingerprint().is_empty());
        assert!(mgr.cert_pem().contains("BEGIN CERTIFICATE"));
        assert!(mgr.key_pem().contains("BEGIN PRIVATE KEY"));
    }

    #[test]
    fn test_load_or_generate_creates_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = CertificateManager::load_or_generate(tmp.path()).unwrap();
        let fp1 = mgr.fingerprint().to_string();

        // Second load must give the same cert
        let mgr2 = CertificateManager::load_or_generate(tmp.path()).unwrap();
        assert_eq!(fp1, mgr2.fingerprint());
    }

    #[cfg(unix)]
    #[test]
    fn test_key_file_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let _mgr = CertificateManager::load_or_generate(tmp.path()).unwrap();

        let key_path = tmp.path().join(KEY_FILENAME);
        let mode = mode_of(&key_path);

        assert_eq!(
            mode & 0o077,
            0,
            "the key is readable or writable outside its owner: {mode:04o}"
        );
        assert_eq!(mode, 0o600, "the key should be exactly 0600");
    }

    /// Checks the mode with which the key file is *created*, read from the
    /// descriptor before any key material is written.
    ///
    /// At this point the old write-then-chmod code had the key at 0644. A local
    /// user watching the directory could open it then and keep that descriptor
    /// even after the chmod, so the chmod revoked nothing. Checking only the
    /// *final* mode cannot catch this, as the old code also ended at 0600.
    /// Checking on a new empty file fixes the order, and does it every time
    /// without depending on a race.
    #[cfg(unix)]
    #[test]
    fn the_key_file_is_owner_only_before_any_key_material_reaches_it() {
        let tmp = tempfile::tempdir().unwrap();
        let key_path = tmp.path().join(KEY_FILENAME);

        let file = open_private_file(&key_path).unwrap();
        let meta = file.metadata().unwrap();

        assert_eq!(meta.len(), 0, "nothing should have been written yet");
        assert_eq!(
            meta.permissions().mode() & 0o777,
            0o600,
            "the key file must be private from the moment it exists, not from \
             the moment a later chmod runs"
        );
    }

    /// `mode` on `open` applies only when `open` creates the file. So a key left
    /// at 0644 by something else must be tightened on the descriptor before the
    /// new key is written into it.
    #[cfg(unix)]
    #[test]
    fn a_pre_existing_world_readable_key_is_tightened_before_it_is_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let key_path = tmp.path().join(KEY_FILENAME);
        place_file_with_mode(&key_path, "stale key material\n", 0o644);

        let file = open_private_file(&key_path).unwrap();
        let meta = file.metadata().unwrap();

        assert_eq!(meta.len(), 0, "the stale contents should be gone");
        assert_eq!(
            meta.permissions().mode() & 0o777,
            0o600,
            "an inherited 0644 must not survive into the file the new key is \
             written to"
        );
    }

    /// The load path never used to check the mode at all, so a key exposed once
    /// stayed exposed for the life of the install.
    #[cfg(unix)]
    #[test]
    fn loading_a_world_readable_key_repairs_it_and_keeps_the_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let fingerprint = CertificateManager::load_or_generate(tmp.path())
            .unwrap()
            .fingerprint()
            .to_string();

        let key_path = tmp.path().join(KEY_FILENAME);
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let reloaded = CertificateManager::load_or_generate(tmp.path()).unwrap();

        assert_eq!(
            reloaded.fingerprint(),
            fingerprint,
            "repairing the mode must not change the device identity"
        );
        assert_eq!(
            mode_of(&key_path),
            0o600,
            "a key found group/world readable must not be left that way"
        );
    }

    /// A 0600 key is not safe inside a directory which anyone can write: the
    /// file can be replaced by a symlink before it is created.
    #[cfg(unix)]
    #[test]
    fn the_data_dir_is_created_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        // Nested and not yet present, so that we test creation, and not the
        // mode which `tempfile` gives to its own directory.
        let data_dir = tmp.path().join("state").join("openplay");

        CertificateManager::load_or_generate(&data_dir).unwrap();

        assert_eq!(mode_of(&data_dir), 0o700);
        assert_eq!(
            mode_of(data_dir.parent().unwrap()),
            0o700,
            "every component created on the way is inside the user's own data \
             home, so each one gets the same mode"
        );
    }

    #[test]
    fn a_half_written_pair_is_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let (c, k) = (tmp.path().join("c"), tmp.path().join("k"));
        assert!(!is_half_identity(&c, &k));
        std::fs::write(&k, "key").unwrap();
        assert!(is_half_identity(&c, &k));
        std::fs::write(&c, "cert").unwrap();
        assert!(!is_half_identity(&c, &k));
    }

    #[test]
    fn saving_replaces_files_atomically_and_leaves_no_temp() {
        let tmp = tempfile::tempdir().unwrap();
        let m = CertificateManager::load_or_generate(tmp.path()).unwrap();
        // A stale temp, even a symlink, is not written through.
        let victim = tmp.path().join("victim");
        std::fs::write(&victim, "keep").unwrap();
        let stale = tmp.path().join(format!("{KEY_FILENAME}.tmp"));
        #[cfg(unix)]
        std::os::unix::fs::symlink(&victim, &stale).unwrap();
        write_atomic(&CertificateManager::key_path(tmp.path()), m.key_pem(), true).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
        assert!(!stale.exists());
        let again = CertificateManager::load_or_generate(tmp.path()).unwrap();
        assert_eq!(again.fingerprint(), m.fingerprint());
    }
}
