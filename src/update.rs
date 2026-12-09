//! Updates from the GitHub releases: check for a newer version, download the
//! package for this platform and install it over the running copy.
//!
//! Everything here blocks, so the app runs it on a background thread and
//! gets the result back as a `UserEvent::Update`.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

const REPO: &str = "briannippert/retroTerm";
/// Automatic checks happen at most this often.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// A release newer than this build, with the package for this platform.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub page: String,
    /// Download URL and file name; None if this platform has no package.
    pub asset: Option<(String, String)>,
    /// GitHub-provided SHA-256, when available for the asset.
    pub digest: Option<String>,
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
    let selected =
        asset_suffix().and_then(|suffix| rel.assets.into_iter().find(|a| a.name.ends_with(suffix)));
    let digest = selected.as_ref().and_then(|a| a.digest.clone());
    let asset = selected.map(|a| (a.browser_download_url, a.name));
    Ok(Some(Release {
        tag: rel.tag_name,
        page: rel.html_url,
        asset,
        digest,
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
pub fn install(rel: &Release) -> Result<String> {
    let (url, name) = rel
        .asset
        .as_ref()
        .ok_or_else(|| anyhow!("{} has no package for this platform", rel.tag))?;
    let exe = std::env::current_exe()?.canonicalize()?;
    let tmp = std::env::temp_dir().join(format!("retroterm-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let result = (|| {
        let pkg = tmp.join(name);
        download(url, &pkg)?;
        if let Some(digest) = &rel.digest {
            verify_digest(&pkg, digest)?;
        }
        install_package(&pkg, &exe, &tmp)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result.map(|()| format!("Updated to {}", rel.tag))
}

fn download(url: &str, to: &Path) -> Result<()> {
    let mut resp = agent().get(url).call().context("download failed")?;
    let mut f = File::create(to)?;
    io::copy(&mut resp.body_mut().as_reader(), &mut f).context("download failed")?;
    Ok(())
}

fn verify_digest(path: &Path, expected: &str) -> Result<()> {
    let hex = expected
        .strip_prefix("sha256:")
        .ok_or_else(|| anyhow!("unsupported release digest"))?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid SHA-256 release digest");
    }
    let mut file = File::open(path)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let actual = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if !actual.eq_ignore_ascii_case(hex) {
        bail!("downloaded package SHA-256 does not match the release");
    }
    Ok(())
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
    let staged = exe.with_extension("new");
    std::fs::copy(new, &staged).with_context(|| format!("can't write to {}", exe.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    }
    if cfg!(windows) {
        replace_with_backup(&staged, exe)
    } else {
        std::fs::rename(&staged, exe)?;
        Ok(())
    }
}

// Windows cannot overwrite a running executable. Keep a rollback copy until
// the new file is in place; report its location if restoration also fails.
fn replace_with_backup(staged: &Path, exe: &Path) -> Result<()> {
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;
    if let Err(error) = std::fs::rename(staged, exe) {
        if let Err(restore) = std::fs::rename(&old, exe) {
            return Err(anyhow!(
                "install failed: {error}; restoring {} failed: {restore}",
                old.display()
            ));
        }
        let _ = std::fs::remove_file(staged);
        return Err(error.into());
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
        std::fs::rename(app, &old).with_context(|| format!("can't replace {}", app.display()))?;
        if let Err(e) = std::fs::rename(&new, app) {
            let _ = std::fs::rename(&old, app);
            return Err(e.into());
        }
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
                    name: n.to_string(),
                    browser_download_url: format!("https://example.invalid/{n}"),
                    digest: None,
                })
                .collect(),
        }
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
        download(&url, &pkg).unwrap();
        install_package(&pkg, &exe, &d).unwrap();
        let len = std::fs::metadata(&exe).unwrap().len();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(len > 1_000_000, "replaced binary is {len} bytes");
    }

    #[test]
    fn failed_download_and_invalid_package_leave_existing_binary_intact() {
        let d = std::env::temp_dir().join(format!("retroterm-failure-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("retroterm");
        std::fs::write(&exe, b"original").unwrap();
        assert!(download("http://127.0.0.1:0/no-package", &d.join("download")).is_err());
        let pkg = d.join("broken.tar.gz");
        std::fs::write(&pkg, b"not an archive").unwrap();
        assert!(install_package(&pkg, &exe, &d).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"original");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn verifies_release_digest_and_rejects_corruption() {
        let path = std::env::temp_dir().join(format!("retroterm-digest-{}", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        let expected = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_digest(&path, expected).is_ok());
        std::fs::write(&path, b"corrupted").unwrap();
        assert!(verify_digest(&path, expected).is_err());
        assert!(verify_digest(&path, "sha256:bad").is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn failed_swap_restores_the_backup() {
        let d = std::env::temp_dir().join(format!("retroterm-rollback-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("retroterm.exe");
        std::fs::write(&exe, b"original").unwrap();
        assert!(replace_with_backup(&d.join("missing.new"), &exe).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"original");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn failed_staging_preserves_existing_binary() {
        let d = std::env::temp_dir().join(format!("retroterm-stage-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("retroterm");
        std::fs::write(&exe, b"original").unwrap();
        assert!(replace_exe(&d.join("missing"), &exe).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"original");
        std::fs::remove_dir_all(&d).unwrap();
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
