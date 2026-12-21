//! Self-update: check GitHub for a newer release and replace the running
//! binary with it. Uses the `curl`/`wget`, `tar` and `sha256sum`/`shasum`
//! CLIs, like `install.sh`, so no HTTP or crypto crates are needed.
//!
//! Everything here is blocking; call it from a worker thread.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub const REPO: &str = "r-dimajo/revisor";

/// A published release.
#[derive(Clone, Debug)]
pub struct Release {
    /// Version without the leading `v`, e.g. "0.2.0".
    pub version: String,
    /// Git tag, e.g. "v0.2.0".
    pub tag: String,
    /// Release page on GitHub.
    pub url: String,
}

/// Version of the running binary.
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Path of the running binary. After the file was replaced, Linux reports
/// "/path/revisor (deleted)": the path itself is what we want.
pub fn exe_path() -> std::io::Result<PathBuf> {
    let p = std::env::current_exe()?;
    let s = p.to_string_lossy();
    Ok(match s.strip_suffix(" (deleted)") {
        Some(t) => PathBuf::from(t),
        None => p,
    })
}

fn user_agent() -> String {
    format!("revisor/{}", current_version())
}

/// GET `url`. Returns the body, or `Ok(None)` on HTTP 404.
fn fetch(url: &str, timeout_secs: u32) -> Result<Option<Vec<u8>>, String> {
    let t = timeout_secs.to_string();
    let curl = Command::new("curl")
        .args(["-sSL", "--connect-timeout", "5", "--max-time", &t, "-A", &user_agent(), "-w", "\n%{http_code}", url])
        .stdin(Stdio::null())
        .output();
    match curl {
        Ok(o) => {
            let mut body = o.stdout;
            let nl = body.iter().rposition(|&b| b == b'\n').unwrap_or(0);
            let code: u32 = String::from_utf8_lossy(&body[(nl + 1).min(body.len())..]).trim().parse().unwrap_or(0);
            body.truncate(nl);
            return match code {
                200..=299 => Ok(Some(body)),
                404 => Ok(None),
                403 | 429 => Err("GitHub rate limit reached, try again later".into()),
                0 => Err(format!("network error: {}", String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("curl: "))),
                c => Err(format!("HTTP {c} for {url}")),
            };
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("curl: {e}")),
        Err(_) => {}
    }
    let o = Command::new("wget")
        .args(["-qO-", &format!("--timeout={t}"), "--tries=1", &format!("--user-agent={}", user_agent()), url])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "neither curl nor wget is installed".to_string() } else { format!("wget: {e}") })?;
    match o.status.code() {
        Some(0) => Ok(Some(o.stdout)),
        Some(8) => Ok(None), // server error response (wget can't tell 404 apart cheaply)
        _ => Err(format!("network error fetching {url}")),
    }
}

fn parse_release(json: &[u8]) -> Result<Release, String> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| format!("bad release JSON: {e}"))?;
    let tag = v["tag_name"].as_str().filter(|s| !s.is_empty()).ok_or("release has no tag_name")?.to_string();
    let url = v["html_url"].as_str().map(String::from).unwrap_or_else(|| format!("https://github.com/{REPO}/releases/tag/{tag}"));
    Ok(Release { version: tag.trim_start_matches('v').to_string(), tag, url })
}

/// Newer release if any. Blocking (call from a background thread).
pub fn check_latest() -> Result<Option<Release>, String> {
    // REVISOR_RELEASE_API (with REVISOR_DOWNLOAD_BASE) points at a mirror or a test server.
    let api = std::env::var("REVISOR_RELEASE_API").unwrap_or_else(|_| format!("https://api.github.com/repos/{REPO}/releases/latest"));
    let Some(body) = fetch(&api, 5)? else {
        return Ok(None); // no releases published yet
    };
    let r = parse_release(&body)?;
    Ok(is_newer(&r.version, current_version()).then_some(r))
}

fn stamp_path() -> PathBuf {
    crate::theme::config_dir().join("last_update_check")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Automatic background check allowed now? No if disabled by config
/// (`check_updates = false`) or `REVISOR_NO_UPDATE_CHECK`, or checked < 1 h ago.
/// For the checks while revisor stays open; at start it always checks.
pub fn should_check_now() -> bool {
    if !checks_enabled() {
        return false;
    }
    let last = std::fs::read_to_string(stamp_path()).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
    now().saturating_sub(last) >= 3600
}

/// Update checks are on: not `check_updates = false`, not `REVISOR_NO_UPDATE_CHECK`.
pub fn checks_enabled() -> bool {
    std::env::var_os("REVISOR_NO_UPDATE_CHECK").is_none() && !matches!(crate::theme::config_get("check_updates"), Some(toml::Value::Boolean(false)))
}

/// Record that a check just happened.
pub fn mark_checked() {
    let _ = std::fs::create_dir_all(crate::theme::config_dir());
    let _ = std::fs::write(stamp_path(), now().to_string());
}

/// Release asset target for this build, as named by install.sh / release.yml.
fn target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("x86_64-unknown-linux-musl"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-musl"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("windows", "x86_64") => Some("x86_64-pc-windows-msvc"),
        ("windows", "aarch64") => Some("aarch64-pc-windows-msvc"),
        _ => None,
    }
}

/// Release archives: .zip on Windows, .tar.gz elsewhere.
const ARCHIVE_EXT: &str = if cfg!(windows) { "zip" } else { "tar.gz" };

/// How to reinstall by hand, for error messages.
fn installer_hint() -> String {
    if cfg!(windows) {
        format!("irm https://raw.githubusercontent.com/{REPO}/main/install.ps1 | iex")
    } else {
        format!("curl -fsSL https://raw.githubusercontent.com/{REPO}/main/install.sh | sh")
    }
}

fn sha256_file(p: &Path) -> Result<String, String> {
    for (cmd, args) in [("sha256sum", &[][..]), ("shasum", &["-a", "256"][..])] {
        if let Ok(o) = Command::new(cmd).args(args).arg(p).stdin(Stdio::null()).output()
            && o.status.success()
        {
            return Ok(String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap_or("").to_lowercase());
        }
    }
    // Windows: "SHA256 hash of <file>:\n<hex>\nCertUtil: ..." (older versions space the hex).
    if let Ok(o) = Command::new("certutil").args(["-hashfile"]).arg(p).arg("SHA256").stdin(Stdio::null()).output()
        && o.status.success()
    {
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        if let Some(hex) = out.lines().map(|l| l.replace(' ', "").to_lowercase()).find(|l| l.len() == 64 && l.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Ok(hex);
        }
    }
    Err("cannot verify download: neither sha256sum, shasum nor certutil is available".into())
}

/// Windows cannot overwrite a running .exe, but can rename it: the previous
/// binary is left as revisor.exe.old and removed here on the next start.
pub fn remove_old_binary() {
    if cfg!(windows)
        && let Ok(exe) = exe_path()
    {
        let _ = std::fs::remove_file(exe.with_extension("exe.old"));
    }
}

/// Removes the directory on drop.
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Download, verify and install `release` over the running binary.
/// Returns the path that was replaced.
pub fn install(release: &Release) -> Result<PathBuf, String> {
    let cargo_hint = format!("build it from source with: cargo install --locked --git https://github.com/{REPO}");
    let target = target().ok_or_else(|| format!("no prebuilt binary for {}/{}; {cargo_hint}", std::env::consts::OS, std::env::consts::ARCH))?;
    let base = std::env::var("REVISOR_DOWNLOAD_BASE").unwrap_or_else(|_| format!("https://github.com/{REPO}/releases/download"));
    let asset = format!("revisor-{target}.{ARCHIVE_EXT}");
    let url = format!("{}/{}/{asset}", base.trim_end_matches('/'), release.tag);

    let tmp = TempDir(std::env::temp_dir().join(format!("revisor-update-{}-{}", std::process::id(), now())));
    std::fs::create_dir_all(&tmp.0).map_err(|e| format!("cannot create temp dir: {e}"))?;
    let archive = tmp.0.join(&asset);

    let data = fetch(&url, 120)?.ok_or_else(|| format!("release {} has no binary for {target}; {cargo_hint}", release.tag))?;
    std::fs::write(&archive, &data).map_err(|e| format!("cannot write {}: {e}", archive.display()))?;
    let sum = fetch(&format!("{url}.sha256"), 30)?.ok_or_else(|| format!("checksum file {asset}.sha256 missing from release"))?;
    let want = String::from_utf8_lossy(&sum).split_whitespace().next().unwrap_or("").to_lowercase();
    let got = sha256_file(&archive)?;
    if want.is_empty() || want != got {
        return Err(format!("checksum mismatch for {asset} (expected {want}, got {got})"));
    }

    let out = tmp.0.join("x");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    // bsdtar (Windows 10+, macOS) reads .zip and .tar.gz alike; GNU tar wants -z.
    let st = Command::new("tar").arg(if cfg!(windows) { "-xf" } else { "-xzf" }).arg(&archive).arg("-C").arg(&out).stdin(Stdio::null()).output().map_err(|e| format!("tar: {e}"))?;
    if !st.status.success() {
        return Err(format!("cannot extract {asset}: {}", String::from_utf8_lossy(&st.stderr).trim()));
    }
    let bin = format!("revisor{}", std::env::consts::EXE_SUFFIX);
    let new_bin = [out.join(&bin), out.join(format!("revisor-{target}")).join(&bin)]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or("archive does not contain an revisor binary")?;

    let exe = exe_path().map(|p| crate::git::canonical(&p)).map_err(|e| format!("cannot locate the running binary: {e}"))?;
    let dir = exe.parent().ok_or("running binary has no parent directory")?;
    let staged = dir.join(format!(".revisor.update.{}", std::process::id()));
    let denied = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!(
                "permission denied writing to {}; re-run the installer ({}) or retry {}",
                dir.display(),
                installer_hint(),
                if cfg!(windows) { "as administrator" } else { "with sudo" }
            )
        } else {
            format!("cannot replace {}: {e}", exe.display())
        }
    };
    std::fs::copy(&new_bin, &staged).map_err(denied)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755));
    }
    #[cfg(windows)]
    let old = {
        let old = exe.with_extension("exe.old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&exe, &old).map_err(|e| {
            let _ = std::fs::remove_file(&staged);
            denied(e)
        })?;
        old
    };
    std::fs::rename(&staged, &exe).map_err(|e| {
        let _ = std::fs::remove_file(&staged);
        #[cfg(windows)]
        let _ = std::fs::rename(&old, &exe);
        denied(e)
    })?;
    Ok(exe)
}

/// Split "v1.2.3-rc.1+build" into ([1, 2, 3], Some("rc.1")).
fn parse_version(v: &str) -> Option<(Vec<u64>, Option<&str>)> {
    let v = v.trim().trim_start_matches('v');
    let v = v.split('+').next().unwrap_or(v);
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let nums = core.split('.').map(|p| p.parse().ok()).collect::<Option<Vec<u64>>>()?;
    Some((nums, pre))
}

/// Is `candidate` a strictly newer version than `current`? Dotted numeric
/// versions, optional leading `v`; a pre-release sorts before its release.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some((mut a, ap)), Some((mut b, bp))) = (parse_version(candidate), parse_version(current)) else {
        return false;
    };
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    match a.cmp(&b) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (ap, bp) {
            (None, Some(_)) => true,
            (Some(x), Some(y)) => cmp_pre(x, y) == std::cmp::Ordering::Greater,
            _ => false,
        },
    }
}

/// Compare pre-release identifiers ("rc.10" > "rc.9", "beta" > "alpha").
fn cmp_pre(x: &str, y: &str) -> std::cmp::Ordering {
    let key = |s: &str| s.split('.').map(|p| p.parse::<u64>().map_err(|_| p.to_string())).collect::<Vec<_>>();
    // Ok(n) < Err(s): numeric identifiers sort before alphanumeric ones, as in semver.
    key(x).cmp(&key(y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("0.2.0", "0.2.0-rc.1"));
        assert!(!is_newer("0.2.0-rc.1", "0.2.0"));
        assert!(is_newer("0.2.0-rc.10", "0.2.0-rc.9"));
        assert!(is_newer("0.2.0-beta", "0.2.0-alpha"));
        assert!(is_newer("0.2.0-rc.1", "0.1.9"));
        assert!(!is_newer("0.2.0+build5", "0.2.0"));
        assert!(!is_newer("garbage", "0.1.0"));
        assert!(!is_newer("", "0.1.0"));
    }

    #[test]
    fn release_json() {
        let json = br#"{"url":"https://api.github.com/repos/r-dimajo/revisor/releases/1","html_url":"https://github.com/r-dimajo/revisor/releases/tag/v0.2.0",
            "tag_name":"v0.2.0","name":"revisor 0.2.0","draft":false,"prerelease":false,"assets":[{"name":"revisor-x86_64-unknown-linux-musl.tar.gz"}]}"#;
        let r = parse_release(json).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.tag, "v0.2.0");
        assert_eq!(r.url, "https://github.com/r-dimajo/revisor/releases/tag/v0.2.0");
        assert!(parse_release(b"{\"message\":\"Not Found\"}").is_err());
        assert!(parse_release(b"<html>").is_err());
    }
}
