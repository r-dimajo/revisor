//! Is the terminal's font a Nerd Font? A terminal cannot be asked which font it
//! draws with, so this reads the settings of the terminals that keep them in a
//! file, and knows the ones that carry the Nerd Font symbols themselves.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub enum Font {
    /// A Nerd Font, or a terminal that draws the Nerd Font symbols itself.
    Nerd,
    /// A font known not to be a Nerd Font.
    Plain(String),
    /// The terminal could not be told.
    Unknown,
}

/// The terminal's font, worked out once.
pub fn detect() -> Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    FONT.get_or_init(|| {
        // `nerd_font = true / false` in config.toml settles it by hand.
        if let Some(b) = crate::theme::config_get("nerd_font").and_then(|v| v.as_bool()) {
            return if b { Font::Nerd } else { Font::Plain("your terminal font".into()) };
        }
        from_env(&|k| std::env::var(k).ok())
    })
    .clone()
}

pub fn is_nerd(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("nerd") || n.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "nf" | "nfm" | "nfp"))
}

fn of(name: String) -> Font {
    if is_nerd(&name) { Font::Nerd } else { Font::Plain(name) }
}

fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Font {
    let program = env("TERM_PROGRAM").unwrap_or_default().to_lowercase();
    // These draw the Nerd Font symbols whatever the font.
    if matches!(program.as_str(), "wezterm" | "ghostty") || env("KITTY_WINDOW_ID").is_some() || env("GHOSTTY_RESOURCES_DIR").is_some() {
        return Font::Nerd;
    }
    if env("WT_SESSION").is_some() {
        let profile = env("WT_PROFILE_ID");
        for f in windows_terminal_settings(env) {
            if let Ok(text) = std::fs::read_to_string(&f) {
                if let Some(face) = windows_terminal_face(&text, profile.as_deref()) {
                    return of(face);
                }
            }
        }
        return Font::Unknown;
    }
    if env("ALACRITTY_WINDOW_ID").is_some() || env("ALACRITTY_SOCKET").is_some() {
        let dir = env("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| env("HOME").map(|h| Path::new(&h).join(".config")));
        if let Some(dir) = dir {
            if let Ok(text) = std::fs::read_to_string(dir.join("alacritty/alacritty.toml")) {
                let v: Option<toml::Value> = toml::from_str(&text).ok();
                let family = v.as_ref().and_then(|v| v.get("font")?.get("normal")?.get("family")?.as_str().map(String::from));
                return of(family.unwrap_or_else(|| "monospace".into()));
            }
            return of("monospace".into());
        }
    }
    Font::Unknown
}

/// Where Windows Terminal keeps settings.json: from Windows, or from WSL
/// through the Windows drive.
fn windows_terminal_settings(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    const PACKAGES: [&str; 2] = ["Microsoft.WindowsTerminal_8wekyb3d8bbwe", "Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe"];
    let mut locals: Vec<PathBuf> = vec![];
    if let Some(l) = env("LOCALAPPDATA") {
        locals.push(PathBuf::from(l));
    }
    if env("WSL_DISTRO_NAME").is_some() {
        if let Ok(users) = std::fs::read_dir("/mnt/c/Users") {
            for u in users.flatten() {
                locals.push(u.path().join("AppData/Local"));
            }
        }
    }
    let mut out = vec![];
    for l in locals {
        for p in PACKAGES {
            out.push(l.join("Packages").join(p).join("LocalState/settings.json"));
        }
        out.push(l.join("Microsoft/Windows Terminal/settings.json"));
    }
    out.retain(|p| p.is_file());
    out
}

/// The font face of a profile (by guid), else of the defaults, else
/// Windows Terminal's own default. None when the profile is not in this file.
pub fn windows_terminal_face(text: &str, profile: Option<&str>) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&strip_jsonc(text)).ok()?;
    let face = |p: &serde_json::Value| -> Option<String> {
        p.get("font").and_then(|f| f.get("face")).or_else(|| p.get("fontFace")).and_then(|f| f.as_str()).map(String::from)
    };
    let profiles = v.get("profiles")?;
    let list = profiles.get("list").or(Some(profiles)).and_then(|l| l.as_array()).cloned().unwrap_or_default();
    let want = profile.map(str::to_lowercase).or_else(|| v.get("defaultProfile").and_then(|d| d.as_str()).map(str::to_lowercase));
    let mine = list.iter().find(|p| p.get("guid").and_then(|g| g.as_str()).map(str::to_lowercase) == want);
    if profile.is_some() && mine.is_none() {
        return None;
    }
    let defaults = profiles.get("defaults");
    Some(mine.and_then(face).or_else(|| defaults.and_then(face)).unwrap_or_else(|| "Cascadia Mono".into()))
}

/// settings.json allows comments and trailing commas; JSON does not.
fn strip_jsonc(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let (mut i, mut in_str) = (0, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 1;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        } else if c == ',' {
            // A comma before } or ] goes.
            let next = b[i + 1..].iter().find(|c| !c.is_whitespace());
            if !matches!(next, Some('}') | Some(']')) {
                out.push(c);
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const WT: &str = r#"{
        // comment
        "defaultProfile": "{AAA}",
        "profiles": {
            "defaults": { "font": { "face": "CaskaydiaCove Nerd Font Mono" } },
            "list": [
                { "guid": "{aaa}", "name": "PowerShell" },
                { "guid": "{bbb}", "name": "Ubuntu", "font": { "face": "Consolas" }, },
            ]
        }
    }"#;

    #[test]
    fn nerd_names() {
        assert!(is_nerd("CaskaydiaCove Nerd Font Mono"));
        assert!(is_nerd("JetBrainsMono NFM"));
        assert!(is_nerd("FiraCode NF"));
        assert!(!is_nerd("Cascadia Mono"));
        assert!(!is_nerd("Consolas"));
    }

    #[test]
    fn windows_terminal_profiles() {
        assert_eq!(windows_terminal_face(WT, Some("{AAA}")).as_deref(), Some("CaskaydiaCove Nerd Font Mono"));
        assert_eq!(windows_terminal_face(WT, Some("{bbb}")).as_deref(), Some("Consolas"));
        assert_eq!(windows_terminal_face(WT, None).as_deref(), Some("CaskaydiaCove Nerd Font Mono"));
        assert_eq!(windows_terminal_face(WT, Some("{zzz}")), None);
        let bare = r#"{ "profiles": { "list": [ { "guid": "{x}" } ] } }"#;
        assert_eq!(windows_terminal_face(bare, Some("{x}")).as_deref(), Some("Cascadia Mono"));
    }

    #[test]
    fn terminals_with_symbols() {
        let env = |k: &str| (k == "TERM_PROGRAM").then(|| "WezTerm".to_string());
        assert_eq!(from_env(&env), Font::Nerd);
        let none = |_: &str| None;
        assert_eq!(from_env(&none), Font::Unknown);
    }
}
