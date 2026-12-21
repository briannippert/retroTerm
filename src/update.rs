//! Updates from the GitHub releases: check for a newer version, download the
//! package for this platform and install it over the running copy.
//!
//! Everything here blocks, so the app runs it on a background thread and
//! gets the result back as a `UserEvent::Update`.

use ring::{digest, signature};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

const REPO: &str = "briannippert/retroTerm";
/// Automatic checks happen at most this often.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// A release newer than this build, with the package for this platform.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    digest: Option<String>,
    pub tag: String,
    pub page: String,
    /// Download URL and file name; None if this platform has no package.
    pub asset: Option<(String, String)>,
}

/// What a background update job reports back to the app.
#[derive(Debug)]
pub enum Event {
    /// A check finished. `manual` checks report "up to date" and errors too.
    Checked {
        manual: bool,
        result: Result<Option<Release>, String>,
    },
    /// An install finished.
    Progress(u64),
    Installing,
    Installed(Result<String, String>),
}

/// The version this build was stamped with.
pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut it = s.split('.').map(|p| p.parse::<u64>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

/// The package name for this platform, by its suffix in the release.
fn asset_suffix() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("-macos-universal.dmg")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("-windows-x86_64.zip")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(if linux_deb_install() {
            "_amd64.deb"
        } else {
            "-linux-x86_64.tar.gz"
        })
    } else {
        None
    }
}

/// Installed from the .deb: the binary lives in /usr/bin.
fn linux_deb_install() -> bool {
    std::env::current_exe().is_ok_and(|p| p.starts_with("/usr/bin"))
}

fn agent() -> ureq::Agent {
    // rustls with ring: plain C, so it cross-compiles with just gcc. It's
    // deprecated only for lacking post-quantum key exchange, which a
    // release check doesn't need.
    #[allow(deprecated)]
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent(concat!("retroterm/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

/// The latest release, if it's newer than this build.
pub fn check() -> Result<Option<Release>> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let rel: GhRelease = agent()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("couldn't reach GitHub")?
        .body_mut()
        .read_json()
        .context("unexpected reply from GitHub")?;
    touch_last_check();
    newer(rel, current())
}

fn newer(rel: GhRelease, current: &str) -> Result<Option<Release>> {
    let latest = parse_version(&rel.tag_name)
        .ok_or_else(|| anyhow!("latest release has an odd tag: {}", rel.tag_name))?;
    // A build without a proper version (a local cargo build) still updates.
    if parse_version(current).is_some_and(|c| c >= latest) {
        return Ok(None);
    }
    let mut digest = None;
    let asset = asset_suffix().and_then(|suffix| {
        rel.assets
            .into_iter()
            .find(|a| {
                a.name.ends_with(suffix)
                    && a.name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            })
            .map(|a| {
                digest = a.digest;
                (a.browser_download_url, a.name)
            })
    });
    Ok(Some(Release {
        digest,
        tag: rel.tag_name,
        page: rel.html_url,
        asset,
    }))
}

fn last_check_file() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("retroterm").join("last-update-check"))
}

fn touch_last_check() {
    if let Some(f) = last_check_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
        let _ = std::fs::write(&f, b"");
    }
}

/// Time for an automatic check: none in the last day.
pub fn check_due() -> bool {
    let age = last_check_file()
        .and_then(|f| std::fs::metadata(f).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| SystemTime::now().duration_since(t).ok());
    age.is_none_or(|a| a >= CHECK_EVERY)
}

/// Download the release's package and install it over this copy. Returns a
/// short description of what was done.
pub fn install(rel: &Release, cancel: &AtomicBool, report: impl Fn(Event)) -> Result<String> {
    let (url, name) = rel
        .asset
        .as_ref()
        .ok_or_else(|| anyhow!("{} has no package for this platform", rel.tag))?;
    let exe = std::env::current_exe()?.canonicalize()?;
    let tmp = tempfile::Builder::new()
        .prefix("retroterm-update-")
        .tempdir()?;
    let pkg = tmp.path().join(name);
    download(rel, url, &pkg, cancel, &report)?;
    report(Event::Installing);
    if cancel.load(Ordering::Relaxed) {
        bail!("download cancelled");
    }
    install_package(&pkg, &exe, tmp.path())?;
    Ok(format!("Updated to {}", rel.tag))
}

fn verify_hash(hash: digest::Digest, expected: &str) -> Result<()> {
    let actual = hash
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if expected != format!("sha256:{actual}") {
        bail!("package checksum mismatch");
    }
    Ok(())
}

fn verify_signature(key: &str, message: &[u8], sig: &[u8]) -> Result<()> {
    anyhow::ensure!(key.len() == 64, "invalid update public key");
    let bytes = key
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| Ok(u8::from_str_radix(std::str::from_utf8(p)?, 16)?))
        .collect::<Result<Vec<_>>>()?;
    signature::UnparsedPublicKey::new(&signature::ED25519, bytes)
        .verify(message, sig)
        .map_err(|_| anyhow!("invalid release signature"))
}

fn download(
    rel: &Release,
    url: &str,
    to: &Path,
    cancel: &AtomicBool,
    report: impl Fn(Event),
) -> Result<()> {
    let expected = rel.digest.as_deref().context("missing release checksum")?;
    if let Some(key) = option_env!("RETROTERM_UPDATE_KEY") {
        let name = to.file_name().unwrap().to_string_lossy();
        let message = format!("{} {name} {expected}", rel.tag);
        let sig = agent()
            .get(format!("{url}.sig"))
            .call()?
            .body_mut()
            .with_config()
            .limit(64)
            .read_to_vec()?;
        verify_signature(key, message.as_bytes(), &sig)?;
    }
    let mut resp = agent().get(url).call().context("download failed")?;
    let mut reader = resp.body_mut().as_reader();
    let mut f = File::create_new(to)?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buf = [0; 65536];
    let mut total = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("download cancelled");
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        f.write_all(&buf[..n])?;
        total += n;
        if total % (1 << 20) < n {
            report(Event::Progress((total >> 20) as u64));
        }
    }
    verify_hash(hash.finish(), expected)
}

fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd
        .output()
        .with_context(|| format!("couldn't run {:?}", cmd.get_program()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!(
            "{:?} failed: {}",
            cmd.get_program(),
            err.lines().last().unwrap_or("").trim()
        );
    }
    Ok(())
}

/// Put `new` where `exe` is. The running program keeps its open copy: on
/// Unix the old file is just unlinked; Windows can rename a running .exe
/// but not overwrite it, so it moves aside to `.old`, removed next launch.
fn replace_exe(new: &Path, exe: &Path) -> Result<()> {
    let staging = tempfile::Builder::new()
        .prefix(".retroterm-")
        .tempdir_in(exe.parent().context("missing executable directory")?)?;
    let staged = staging.path().join("new");
    std::fs::copy(new, &staged).with_context(|| format!("can't write to {}", exe.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    }
    if cfg!(windows) {
        let old = exe.with_extension("old");
        let _ = std::fs::remove_file(&old);
        return swap(&staged, exe, &old);
    }
    std::fs::rename(&staged, exe)?;
    Ok(())
}

fn swap(new: &Path, target: &Path, old: &Path) -> Result<()> {
    std::fs::rename(target, old)?;
    if let Err(e) = std::fs::rename(new, target) {
        std::fs::rename(old, target)
            .with_context(|| format!("restore failed after {e}, backup at {}", old.display()))?;
        return Err(e.into());
    }
    Ok(())
}

/// Remove what a Windows update left behind.
pub fn clean_up() {
    if cfg!(windows)
        && let Ok(exe) = std::env::current_exe()
    {
        let _ = std::fs::remove_file(exe.with_extension("old"));
    }
}

/// The one file called `name` under `dir`.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
        if p.is_dir()
            && let Some(f) = find(&p, name)
        {
            return Some(f);
        }
    }
    None
}

fn install_package(pkg: &Path, exe: &Path, tmp: &Path) -> Result<()> {
    let name = pkg.file_name().unwrap_or_default().to_string_lossy();
    if name.ends_with(".deb") {
        // pkexec asks for the password in a desktop dialog.
        run(Command::new("pkexec")
            .args(["apt-get", "install", "-y", "--allow-downgrades"])
            .arg(pkg))
    } else if name.ends_with(".tar.gz") || name.ends_with(".zip") {
        // tar reads both; Windows 10+ ships bsdtar as tar.exe.
        let x = tmp.join("x");
        std::fs::create_dir_all(&x)?;
        run(Command::new("tar").arg("-xf").arg(pkg).arg("-C").arg(&x))?;
        let bin = exe.file_name().unwrap_or_default().to_string_lossy();
        let new = find(&x, &bin).ok_or_else(|| anyhow!("{bin} isn't in {name}"))?;
        replace_exe(&new, exe)
    } else if name.ends_with(".dmg") {
        install_dmg(pkg, exe, tmp)
    } else {
        bail!("don't know how to install {name}")
    }
}

/// Swap the .app bundle this binary is in for the one in the disk image.
fn install_dmg(dmg: &Path, exe: &Path, tmp: &Path) -> Result<()> {
    // .../retroTerm.app/Contents/MacOS/retroterm
    let app = exe
        .ancestors()
        .nth(3)
        .filter(|a| a.extension().is_some_and(|e| e == "app"))
        .ok_or_else(|| anyhow!("not running from a .app bundle"))?;
    let mnt = tmp.join("mnt");
    std::fs::create_dir_all(&mnt)?;
    run(Command::new("hdiutil")
        .args(["attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mnt)
        .arg(dmg))?;
    let result = (|| {
        let src = std::fs::read_dir(&mnt)?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or_else(|| anyhow!("no .app in the disk image"))?;
        let new = app.with_extension("app.new");
        let old = app.with_extension("app.old");
        let _ = std::fs::remove_dir_all(&new);
        let _ = std::fs::remove_dir_all(&old);
        run(Command::new("ditto").arg(&src).arg(&new))?;
        swap(&new, app, &old)?;
        let _ = std::fs::remove_dir_all(&old);
        let _ = Command::new("xattr")
            .args(["-dr", "com.apple.quarantine"])
            .arg(app)
            .status();
        Ok(())
    })();
    let _ = Command::new("hdiutil")
        .args(["detach", "-quiet"])
        .arg(&mnt)
        .status();
    result
}

/// Start the freshly installed copy. The caller then quits.
pub fn relaunch() -> Result<()> {
    let exe = std::env::current_exe()?;
    // Linux shows "(deleted)" on a replaced running binary.
    let exe = PathBuf::from(
        exe.to_string_lossy()
            .trim_end_matches(" (deleted)")
            .to_string(),
    );
    Command::new(exe)
        .stdin(std::process::Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, assets: &[&str]) -> GhRelease {
        GhRelease {
            tag_name: tag.into(),
            html_url: format!("https://example.invalid/{tag}"),
            assets: assets
                .iter()
                .map(|n| GhAsset {
                    digest: None,
                    name: n.to_string(),
                    browser_download_url: format!("https://example.invalid/{n}"),
                })
                .collect(),
        }
    }

    #[test]
    fn staged_update_keeps_unrelated_files() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("retroterm.exe");
        let new = d.path().join("download");
        let other = exe.with_extension("new");
        std::fs::write(&exe, "old").unwrap();
        std::fs::write(&new, "updated").unwrap();
        std::fs::write(&other, "unrelated").unwrap();
        replace_exe(&new, &exe).unwrap();
        assert_eq!(std::fs::read_to_string(exe).unwrap(), "updated");
        assert_eq!(std::fs::read_to_string(other).unwrap(), "unrelated");
    }

    #[test]
    fn failed_swap_restores_original() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app");
        std::fs::write(&target, "original").unwrap();
        assert!(
            swap(
                &dir.path().join("missing"),
                &target,
                &dir.path().join("backup")
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(target).unwrap(), "original");
    }

    #[test]
    fn signed_manifest_binds_version_and_filename() {
        use ring::signature::KeyPair;
        let pair = signature::Ed25519KeyPair::from_seed_unchecked(&[5; 32]).unwrap();
        let key = pair
            .public_key()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let message = b"v1.2.3 retroterm.zip sha256:abc";
        let sig = pair.sign(message);
        verify_signature(&key, message, sig.as_ref()).unwrap();
        assert!(verify_signature(&key, b"v1.2.4 retroterm.zip sha256:abc", sig.as_ref()).is_err());
        assert!(verify_signature(&key, b"v1.2.3 other.zip sha256:abc", sig.as_ref()).is_err());
    }

    #[test]
    fn checksum_rejects_modified_packages() {
        let expected = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_hash(digest::digest(&digest::SHA256, b"abc"), expected).is_ok());
        assert!(verify_hash(digest::digest(&digest::SHA256, b"abd"), expected).is_err());
    }

    #[test]
    fn versions_parse() {
        assert_eq!(parse_version("v0.1.21"), Some((0, 1, 21)));
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("v1.2"), None);
        assert_eq!(parse_version("v1.2.3.4"), None);
        assert_eq!(parse_version("nightly"), None);
    }

    #[test]
    fn only_newer_releases_count() {
        assert_eq!(newer(rel("v0.1.21", &[]), "0.1.21").unwrap(), None);
        assert_eq!(newer(rel("v0.1.9", &[]), "0.1.21").unwrap(), None);
        let r = newer(rel("v0.1.22", &[]), "0.1.21").unwrap().unwrap();
        assert_eq!(r.tag, "v0.1.22");
        assert_eq!(r.asset, None);
        // Numeric, not string, comparison.
        assert!(newer(rel("v0.10.0", &[]), "0.9.99").unwrap().is_some());
        assert!(newer(rel("latest", &[]), "0.1.0").is_err());
    }

    #[test]
    fn picks_this_platforms_package() {
        let all = [
            "retroterm_0.2.0_amd64.deb",
            "retroterm-0.2.0-linux-x86_64.tar.gz",
            "retroTerm-0.2.0-macos-universal.dmg",
            "retroterm-0.2.0-windows-x86_64.zip",
        ];
        let r = newer(rel("v0.2.0", &all), "0.1.0").unwrap().unwrap();
        match asset_suffix() {
            Some(s) => assert!(r.asset.unwrap().1.ends_with(s)),
            None => assert_eq!(r.asset, None),
        }
    }

    /// Talks to GitHub: `cargo test -- --ignored live_update`.
    #[test]
    #[ignore]
    fn live_update_check_and_tarball_install() {
        let rel = newer(
            agent()
                .get(format!(
                    "https://api.github.com/repos/{REPO}/releases/latest"
                ))
                .call()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap(),
            "0.0.1",
        )
        .unwrap()
        .expect("a release newer than 0.0.1");
        let (url, name) = rel.asset.clone().expect("a package for this platform");
        if !name.ends_with(".tar.gz") && !name.ends_with(".zip") {
            return;
        }
        let d = std::env::temp_dir().join(format!("retroterm-live-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join(if cfg!(windows) {
            "retroterm.exe"
        } else {
            "retroterm"
        });
        std::fs::write(&exe, b"old").unwrap();
        let pkg = d.join(&name);
        download(&rel, &url, &pkg, &AtomicBool::new(false), |_| {}).unwrap();
        install_package(&pkg, &exe, &d).unwrap();
        let len = std::fs::metadata(&exe).unwrap().len();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(len > 1_000_000, "replaced binary is {len} bytes");
    }

    #[test]
    fn finds_nested_files() {
        let d = std::env::temp_dir().join(format!("retroterm-find-{}", std::process::id()));
        let sub = d.join("retroterm-0.2.0-linux-x86_64");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("retroterm"), b"x").unwrap();
        assert_eq!(find(&d, "retroterm"), Some(sub.join("retroterm")));
        assert_eq!(find(&d, "nope"), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
