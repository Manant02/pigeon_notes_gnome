//! Self-update from the repo's GitHub releases, like the Android app's `data/update/`. Every push
//! to `main` publishes a release `build-<n>` (n = the commit count) with the app as
//! `pigeon-notes-0.1.<n>-x86_64.tar.gz`. The app is installed for the user under `~/.local`, so it
//! can replace itself without asking for a password.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The releases, newest first, as GitHub's API lists them.
pub const RELEASES_URL: &str = "https://api.github.com/repos/Manant02/pigeon_notes_gnome/releases?per_page=20";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    /// `sha256:<hex>`, computed by GitHub when the file was uploaded.
    #[serde(default)]
    pub digest: Option<String>,
}

/// A build that can be installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub build: u32,
    pub version: String,
    pub url: String,
    pub sha256: String,
}

/// The newest published build above `current`, if any. Drafts, pre-releases, releases without a
/// Linux archive and archives GitHub has no checksum for are passed over.
pub fn choose(releases_json: &str, current: u32) -> Result<Option<Update>, serde_json::Error> {
    let releases: Vec<Release> = serde_json::from_str(releases_json)?;
    Ok(releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let build: u32 = r.tag_name.strip_prefix("build-")?.parse().ok()?;
            let asset = r
                .assets
                .into_iter()
                .find(|a| a.name.starts_with("pigeon-notes-") && a.name.ends_with("-x86_64.tar.gz"))?;
            let sha256 = asset.digest?.strip_prefix("sha256:")?.to_lowercase();
            let version = asset.name.strip_prefix("pigeon-notes-")?.strip_suffix("-x86_64.tar.gz")?.to_string();
            Some(Update { build, version, url: asset.browser_download_url, sha256 })
        })
        .filter(|u| u.build > current)
        .max_by_key(|u| u.build))
}

/// The SHA-256 of `bytes` in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Installs an app archive into `prefix` (normally `~/.local`): `bin/pigeon-notes` and everything
/// under `share/`. Each file is written next to its target and then renamed over it, so a running
/// app keeps working and an interrupted update leaves the old files in place. The desktop file's
/// `Exec=` gets the binary's full path, since `~/.local/bin` is only on the `PATH` after logging in
/// again once it exists. Returns the installed binary.
pub fn install(archive: &[u8], prefix: &Path) -> io::Result<PathBuf> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut files: Vec<(PathBuf, Vec<u8>, u32)> = Vec::new();
    for entry in tar.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?.into_owned();
        // `pigeon-notes/bin/…`: drop the top folder; refuse anything that climbs out of it.
        let rel: PathBuf = path.components().skip(1).collect();
        if rel.as_os_str().is_empty()
            || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_)))
            || !(rel.starts_with("bin") || rel.starts_with("share"))
        {
            continue;
        }
        let mode = entry.header().mode().unwrap_or(0o644);
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut entry, &mut bytes)?;
        files.push((rel, bytes, mode));
    }
    let binary = prefix.join("bin/pigeon-notes");
    if !files.iter().any(|(rel, _, _)| prefix.join(rel) == binary) {
        return Err(io::Error::other("the archive holds no app"));
    }
    for (rel, mut bytes, mode) in files {
        let target = prefix.join(&rel);
        if rel.extension().is_some_and(|e| e == "desktop") {
            let text = String::from_utf8_lossy(&bytes)
                .lines()
                .map(|l| if l.starts_with("Exec=") { format!("Exec={}", binary.display()) } else { l.to_string() })
                .collect::<Vec<_>>()
                .join("\n");
            bytes = (text + "\n").into_bytes();
        }
        write_replacing(&target, &bytes, mode)?;
    }
    Ok(binary)
}

fn write_replacing(target: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir)?;
    }
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.update"));
    fs::write(&tmp, bytes)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode & 0o777))?;
    fs::rename(&tmp, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::TempDir;

    fn release(tag: &str, asset: &str, digest: Option<&str>, prerelease: bool) -> String {
        let digest = digest.map_or("null".to_string(), |d| format!("\"{d}\""));
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":{prerelease},"assets":[{{"name":"{asset}","browser_download_url":"https://x/{asset}","digest":{digest}}}]}}"#
        )
    }

    #[test]
    fn the_newest_published_build_above_the_installed_one_wins() {
        let json = format!(
            "[{},{},{},{}]",
            release("build-14", "pigeon-notes-0.1.14-x86_64.tar.gz", Some("sha256:AB"), true),
            release("build-13", "pigeon-notes-0.1.13-x86_64.tar.gz", None, false),
            release("build-12", "pigeon-notes-0.1.12-x86_64.tar.gz", Some("sha256:CD"), false),
            release("build-11", "pigeon-notes-0.1.11-x86_64.tar.gz", Some("sha256:EF"), false),
        );
        let u = choose(&json, 10).unwrap().unwrap();
        assert_eq!(
            (u.build, u.version.as_str(), u.sha256.as_str()),
            (12, "0.1.12", "cd"),
            "pre-releases and builds without a checksum don't count"
        );
        assert_eq!(choose(&json, 12).unwrap(), None);
        assert_eq!(choose("[]", 1).unwrap(), None);
        assert!(
            choose(&format!("[{}]", release("v1", "pigeon-notes-1-x86_64.tar.gz", Some("sha256:00"), false)), 0)
                .unwrap()
                .is_none()
        );
    }

    fn archive(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for (path, bytes, mode) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(bytes.len() as u64);
            h.set_mode(*mode);
            h.set_cksum();
            tar.append_data(&mut h, path, *bytes).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn installing_replaces_the_app_and_points_the_desktop_file_at_it() {
        let d = TempDir::new();
        d.put("bin/pigeon-notes", "old");
        let a = archive(&[
            ("pigeon-notes/bin/pigeon-notes", b"new", 0o755),
            ("pigeon-notes/share/applications/x.desktop", b"[Desktop Entry]\nExec=pigeon-notes\nName=P\n", 0o644),
            ("pigeon-notes/share/icons/x.svg", b"<svg/>", 0o644),
            ("pigeon-notes/README", b"ignored", 0o644),
        ]);
        let bin = install(&a, &d.0).unwrap();
        assert_eq!(fs::read(&bin).unwrap(), b"new");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(
            d.text("share/applications/x.desktop").unwrap(),
            format!("[Desktop Entry]\nExec={}\nName=P\n", bin.display())
        );
        assert!(d.exists("share/icons/x.svg"));
        assert!(!d.exists("README"));
        assert_eq!(fs::read_dir(d.0.join("bin")).unwrap().count(), 1, "no temporary files are left");
    }

    #[test]
    fn an_archive_without_the_app_changes_nothing() {
        let d = TempDir::new();
        d.put("bin/pigeon-notes", "old");
        let a = archive(&[("pigeon-notes/share/x.svg", b"<svg/>", 0o644)]);
        assert!(install(&a, &d.0).is_err());
        assert_eq!(d.text("bin/pigeon-notes").as_deref(), Some("old"));
        assert!(!d.exists("share/x.svg"));
        assert!(install(b"not an archive", &d.0).is_err());
    }

    #[test]
    fn checksums() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
