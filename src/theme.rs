//! Color themes.
//!
//! A theme is a small TOML table of colors. Only `bg`, `fg` and `accent` are
//! required: everything else is derived (blended) when missing. Built-in
//! themes use the same format as user themes, which live in
//! `~/.config/anygit/themes/<name>.toml`.
//!
//! Colors accept `#rrggbb`, ANSI names (`red`, `lightblue`, `darkgray`, ...),
//! 256-color indexes (`236`) and `reset` (the terminal default).

use ratatui::style::{Color, Modifier, Style};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub bg: Color,
    pub fg: Color,
    pub dim: Color,
    pub faint: Color,
    pub border: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub sel_bg: Color,
    pub sel_dim: Color,
    pub hover: Color,
    pub popup_bg: Color,
    pub input_bg: Color,
    pub green: Color,
    pub yellow: Color,
    pub red: Color,
    pub blue: Color,
    pub purple: Color,
    pub orange: Color,
    pub cyan: Color,
    pub tag: Color,
    pub diff_add_bg: Color,
    pub diff_del_bg: Color,
    pub mode_normal: Color,
    pub mode_resize: Color,
    pub graph: [Color; 12],
}

static CURRENT: RwLock<Option<(String, Theme)>> = RwLock::new(None);

/// The active theme (cheap copy).
pub fn t() -> Theme {
    if let Some((_, th)) = CURRENT.read().unwrap().as_ref() {
        return *th;
    }
    let th = parse(BUILTIN[0].1, None).expect("default theme");
    *CURRENT.write().unwrap() = Some((BUILTIN[0].0.to_string(), th));
    th
}

pub fn current_name() -> String {
    t();
    CURRENT.read().unwrap().as_ref().map(|(n, _)| n.clone()).unwrap_or_default()
}

/// Activate a theme by name. Returns false when unknown.
pub fn set(name: &str) -> bool {
    match load(name) {
        Some(th) => {
            *CURRENT.write().unwrap() = Some((name.to_string(), th));
            true
        }
        None => false,
    }
}

/// True for light backgrounds (icons and accents get darkened for contrast).
pub fn is_light() -> bool {
    let th = t();
    luminance(th.bg) > 0.5 && matches!(th.bg, Color::Rgb(..))
}

pub fn graph_color(i: u8) -> Color {
    let th = t();
    if i == crate::graph::COLOR_UNCOMMITTED { th.dim } else { th.graph[i as usize % th.graph.len()] }
}

pub fn status_color(code: char) -> Color {
    let th = t();
    match code {
        'M' | 'T' => th.yellow,
        'A' | 'U' | 'C' => th.green,
        'D' | '!' => th.red,
        'R' => th.blue,
        _ => th.fg,
    }
}

pub fn fg(c: Color) -> Style {
    Style::new().fg(c)
}
pub fn bold(c: Color) -> Style {
    Style::new().fg(c).add_modifier(Modifier::BOLD)
}

// ---------------------------------------------------------------------------
// Loading / parsing
// ---------------------------------------------------------------------------

pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("anygit")
}

pub fn themes_dir() -> PathBuf {
    config_dir().join("themes")
}

/// All theme names: built-ins first, then user themes.
pub fn list() -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = BUILTIN.iter().map(|(n, _)| (n.to_string(), true)).collect();
    if let Ok(rd) = std::fs::read_dir(themes_dir()) {
        let mut user: Vec<String> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "toml").unwrap_or(false))
            .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .collect();
        user.sort();
        for u in user {
            if let Some(e) = v.iter_mut().find(|(n, _)| *n == u) {
                e.1 = false; // user file overrides the built-in
            } else {
                v.push((u, false));
            }
        }
    }
    v
}

pub fn load(name: &str) -> Option<Theme> {
    let user = themes_dir().join(format!("{name}.toml"));
    if let Ok(src) = std::fs::read_to_string(&user) {
        return parse(&src, Some(name)).ok();
    }
    BUILTIN.iter().find(|(n, _)| *n == name).and_then(|(_, src)| parse(src, None).ok())
}

/// Copy a theme file into the themes dir after validating it.
pub fn install(file: &Path) -> Result<String, String> {
    let src = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    parse(&src, None)?;
    let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).ok_or("invalid file name")?;
    let dir = themes_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{name}.toml")), src).map_err(|e| e.to_string())?;
    Ok(name)
}

/// Dump a theme (built-in or user) as an editable TOML file.
pub fn export(name: &str) -> Option<String> {
    if let Some((_, src)) = BUILTIN.iter().find(|(n, _)| *n == name) {
        return Some(format!("# anygit theme (based on '{name}')\n# Only bg, fg and accent are required; other keys are derived when missing.\n{}\n", src.trim()));
    }
    std::fs::read_to_string(themes_dir().join(format!("{name}.toml"))).ok()
}

fn color(table: &toml::Table, key: &str) -> Result<Option<Color>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) => s.parse::<Color>().map(Some).map_err(|_| format!("invalid color for '{key}': {s}")),
        Some(_) => Err(format!("'{key}' must be a string")),
    }
}

fn rgb(c: Color) -> Option<(f32, f32, f32)> {
    match c {
        Color::Rgb(r, g, b) => Some((r as f32, g as f32, b as f32)),
        _ => None,
    }
}

/// Mix `a` toward `b` by `t` (0 = a, 1 = b). Non-RGB colors are returned as-is.
pub fn blend(a: Color, b: Color, t: f32) -> Color {
    match (rgb(a), rgb(b)) {
        (Some((r1, g1, b1)), Some((r2, g2, b2))) => Color::Rgb((r1 + (r2 - r1) * t) as u8, (g1 + (g2 - g1) * t) as u8, (b1 + (b2 - b1) * t) as u8),
        _ => a,
    }
}

fn luminance(c: Color) -> f32 {
    rgb(c).map(|(r, g, b)| (0.299 * r + 0.587 * g + 0.114 * b) / 255.0).unwrap_or(0.3)
}

pub fn parse(src: &str, name: Option<&str>) -> Result<Theme, String> {
    let table: toml::Table = src.parse().map_err(|e: toml::de::Error| e.to_string())?;
    // `extends = "gruvbox-dark"` starts from another theme.
    let base: Option<Theme> = match table.get("extends").and_then(|v| v.as_str()) {
        Some(b) if Some(b) != name => BUILTIN.iter().find(|(n, _)| *n == b).and_then(|(_, s)| parse(s, Some(b)).ok()),
        _ => None,
    };
    let need = |k: &str, fallback: Option<Color>| -> Result<Color, String> { color(&table, k)?.or(fallback).ok_or_else(|| format!("missing required color '{k}'")) };
    let bg = need("bg", base.map(|b| b.bg))?;
    let fg = need("fg", base.map(|b| b.fg))?;
    let accent = need("accent", base.map(|b| b.accent))?;
    let get = |k: &str, derived: Color, from_base: Option<Color>| -> Result<Color, String> { Ok(color(&table, k)?.or(from_base).unwrap_or(derived)) };
    let b = base;
    let green = get("green", Color::Rgb(0x73, 0xc9, 0x91), b.map(|b| b.green))?;
    let yellow = get("yellow", Color::Rgb(0xe2, 0xc0, 0x8d), b.map(|b| b.yellow))?;
    let red = get("red", Color::Rgb(0xf1, 0x4c, 0x4c), b.map(|b| b.red))?;
    let blue = get("blue", Color::Rgb(0x4d, 0xaa, 0xfc), b.map(|b| b.blue))?;
    let purple = get("purple", Color::Rgb(0xc5, 0x86, 0xc0), b.map(|b| b.purple))?;
    let orange = get("orange", Color::Rgb(0xe8, 0x9d, 0x41), b.map(|b| b.orange))?;
    let cyan = get("cyan", Color::Rgb(0x4e, 0xc9, 0xb0), b.map(|b| b.cyan))?;
    let on_accent_default = if luminance(accent) > 0.6 { blend(bg, Color::Rgb(0, 0, 0), 0.3) } else { Color::Rgb(0xff, 0xff, 0xff) };
    let mut graph = b.map(|b| b.graph).unwrap_or([blue, purple, green, orange, cyan, red, yellow, accent, blend(blue, fg, 0.4), blend(purple, fg, 0.4), blend(green, fg, 0.4), blend(orange, fg, 0.4)]);
    if let Some(v) = table.get("graph") {
        let arr = v.as_array().ok_or("'graph' must be an array of colors")?;
        if arr.is_empty() {
            return Err("'graph' must not be empty".into());
        }
        for (i, slot) in graph.iter_mut().enumerate() {
            let s = arr[i % arr.len()].as_str().ok_or("'graph' entries must be strings")?;
            *slot = s.parse::<Color>().map_err(|_| format!("invalid graph color: {s}"))?;
        }
    }
    Ok(Theme {
        bg,
        fg,
        accent,
        dim: get("dim", blend(fg, bg, 0.35), b.map(|b| b.dim))?,
        faint: get("faint", blend(fg, bg, 0.6), b.map(|b| b.faint))?,
        border: get("border", blend(fg, bg, 0.75), b.map(|b| b.border))?,
        on_accent: get("on_accent", on_accent_default, b.map(|b| b.on_accent))?,
        sel_bg: get("sel_bg", blend(accent, bg, 0.7), b.map(|b| b.sel_bg))?,
        sel_dim: get("sel_dim", blend(fg, bg, 0.88), b.map(|b| b.sel_dim))?,
        hover: get("hover", blend(fg, bg, 0.92), b.map(|b| b.hover))?,
        popup_bg: get("popup_bg", blend(fg, bg, 0.95), b.map(|b| b.popup_bg))?,
        input_bg: get("input_bg", blend(fg, bg, 0.87), b.map(|b| b.input_bg))?,
        green,
        yellow,
        red,
        blue,
        purple,
        orange,
        cyan,
        tag: get("tag", yellow, b.map(|b| b.tag))?,
        diff_add_bg: get("diff_add_bg", blend(green, bg, 0.82), b.map(|b| b.diff_add_bg))?,
        diff_del_bg: get("diff_del_bg", blend(red, bg, 0.8), b.map(|b| b.diff_del_bg))?,
        mode_normal: get("mode_normal", green, b.map(|b| b.mode_normal))?,
        mode_resize: get("mode_resize", yellow, b.map(|b| b.mode_resize))?,
        graph,
    })
}

// ---------------------------------------------------------------------------
// Built-in themes
// ---------------------------------------------------------------------------

pub const BUILTIN: &[(&str, &str)] = &[
    (
        "dark-modern",
        r##"
bg = "#1f1f1f"
fg = "#cccccc"
accent = "#0078d4"
sel_bg = "#04395e"
border = "#3c3c3c"
green = "#73c991"
yellow = "#e2c08d"
red = "#f14c4c"
blue = "#4daafc"
purple = "#c586c0"
orange = "#e89d41"
cyan = "#4ec9b0"
graph = ["#0085d9", "#d9008f", "#00d90a", "#d98500", "#a300d9", "#ff3030", "#00d9cc", "#e138e8", "#85d900", "#dc5b23", "#8f5cf0", "#ffcc00"]
"##,
    ),
    (
        "light-modern",
        r##"
bg = "#ffffff"
fg = "#3b3b3b"
accent = "#005fb8"
sel_bg = "#cce5ff"
sel_dim = "#e4e6f1"
green = "#388a34"
yellow = "#895503"
red = "#c72e0f"
blue = "#0451a5"
purple = "#af00db"
orange = "#b15c00"
cyan = "#0f7b6c"
diff_add_bg = "#dafbe1"
diff_del_bg = "#ffebe9"
graph = ["#0085d9", "#d9008f", "#00a008", "#d98500", "#a300d9", "#e01010", "#00a89e", "#c020c8", "#5f9e00", "#dc5b23", "#6f24d6", "#b08a00"]
"##,
    ),
    (
        "retrowave",
        r##"
bg = "#241b2f"
fg = "#f4eee4"
dim = "#b6b1c4"
faint = "#848bbd"
border = "#495495"
accent = "#ff7edb"
on_accent = "#241b2f"
sel_bg = "#463465"
popup_bg = "#2a2139"
input_bg = "#34294f"
green = "#72f1b8"
yellow = "#fede5d"
red = "#fe4450"
blue = "#36f9f6"
purple = "#b893ce"
orange = "#ff8b39"
cyan = "#03edf9"
tag = "#fede5d"
mode_normal = "#36f9f6"
mode_resize = "#ff7edb"
graph = ["#ff7edb", "#36f9f6", "#fede5d", "#72f1b8", "#f97e72", "#b893ce", "#fe4450", "#03edf9", "#ff8b39", "#e2a0ff", "#2ee2fa", "#ffcc00"]
"##,
    ),
    (
        "gruvbox-dark",
        r##"
bg = "#282828"
fg = "#ebdbb2"
dim = "#a89984"
faint = "#7c6f64"
border = "#504945"
accent = "#fabd2f"
on_accent = "#282828"
sel_bg = "#504945"
sel_dim = "#3c3836"
popup_bg = "#32302f"
input_bg = "#3c3836"
green = "#b8bb26"
yellow = "#fabd2f"
red = "#fb4934"
blue = "#83a598"
purple = "#d3869b"
orange = "#fe8019"
cyan = "#8ec07c"
graph = ["#83a598", "#d3869b", "#b8bb26", "#fe8019", "#8ec07c", "#fb4934", "#fabd2f", "#458588", "#b16286", "#98971a", "#d65d0e", "#689d6a"]
"##,
    ),
    (
        "gruvbox-light",
        r##"
bg = "#fbf1c7"
fg = "#3c3836"
dim = "#7c6f64"
faint = "#a89984"
border = "#d5c4a1"
accent = "#b57614"
sel_bg = "#ebdbb2"
sel_dim = "#f2e5bc"
popup_bg = "#f9f5d7"
input_bg = "#f2e5bc"
green = "#79740e"
yellow = "#b57614"
red = "#9d0006"
blue = "#076678"
purple = "#8f3f71"
orange = "#af3a03"
cyan = "#427b58"
graph = ["#076678", "#8f3f71", "#79740e", "#af3a03", "#427b58", "#9d0006", "#b57614", "#458588", "#b16286", "#98971a", "#d65d0e", "#689d6a"]
"##,
    ),
    (
        "catppuccin-mocha",
        r##"
bg = "#1e1e2e"
fg = "#cdd6f4"
dim = "#a6adc8"
faint = "#6c7086"
border = "#45475a"
accent = "#cba6f7"
on_accent = "#1e1e2e"
sel_bg = "#45475a"
sel_dim = "#313244"
popup_bg = "#181825"
input_bg = "#313244"
green = "#a6e3a1"
yellow = "#f9e2af"
red = "#f38ba8"
blue = "#89b4fa"
purple = "#cba6f7"
orange = "#fab387"
cyan = "#94e2d5"
graph = ["#89b4fa", "#f5c2e7", "#a6e3a1", "#fab387", "#94e2d5", "#f38ba8", "#f9e2af", "#cba6f7", "#89dceb", "#eba0ac", "#b4befe", "#f2cdcd"]
"##,
    ),
    (
        "catppuccin-macchiato",
        r##"
bg = "#24273a"
fg = "#cad3f5"
dim = "#a5adcb"
faint = "#6e738d"
border = "#494d64"
accent = "#c6a0f6"
on_accent = "#24273a"
sel_bg = "#494d64"
sel_dim = "#363a4f"
popup_bg = "#1e2030"
input_bg = "#363a4f"
green = "#a6da95"
yellow = "#eed49f"
red = "#ed8796"
blue = "#8aadf4"
purple = "#c6a0f6"
orange = "#f5a97f"
cyan = "#8bd5ca"
graph = ["#8aadf4", "#f5bde6", "#a6da95", "#f5a97f", "#8bd5ca", "#ed8796", "#eed49f", "#c6a0f6", "#91d7e3", "#ee99a0", "#b7bdf8", "#f0c6c6"]
"##,
    ),
    (
        "catppuccin-frappe",
        r##"
bg = "#303446"
fg = "#c6d0f5"
dim = "#a5adce"
faint = "#737994"
border = "#51576d"
accent = "#ca9ee6"
on_accent = "#303446"
sel_bg = "#51576d"
sel_dim = "#414559"
popup_bg = "#292c3c"
input_bg = "#414559"
green = "#a6d189"
yellow = "#e5c890"
red = "#e78284"
blue = "#8caaee"
purple = "#ca9ee6"
orange = "#ef9f76"
cyan = "#81c8be"
graph = ["#8caaee", "#f4b8e4", "#a6d189", "#ef9f76", "#81c8be", "#e78284", "#e5c890", "#ca9ee6", "#99d1db", "#ea999c", "#babbf1", "#eebebe"]
"##,
    ),
    (
        "catppuccin-latte",
        r##"
bg = "#eff1f5"
fg = "#4c4f69"
dim = "#6c6f85"
faint = "#9ca0b0"
border = "#ccd0da"
accent = "#8839ef"
sel_bg = "#ccd0da"
sel_dim = "#dce0e8"
popup_bg = "#e6e9ef"
input_bg = "#dce0e8"
green = "#40a02b"
yellow = "#df8e1d"
red = "#d20f39"
blue = "#1e66f5"
purple = "#8839ef"
orange = "#fe640b"
cyan = "#179299"
graph = ["#1e66f5", "#ea76cb", "#40a02b", "#fe640b", "#179299", "#d20f39", "#df8e1d", "#8839ef", "#04a5e5", "#e64553", "#7287fd", "#dd7878"]
"##,
    ),
    (
        "ayu-dark",
        r##"
bg = "#0b0e14"
fg = "#bfbdb6"
dim = "#8a8986"
faint = "#565b66"
border = "#1e232b"
accent = "#e6b450"
on_accent = "#0b0e14"
sel_bg = "#1b3a5b"
sel_dim = "#131721"
popup_bg = "#0f131a"
input_bg = "#131721"
green = "#aad94c"
yellow = "#e6b450"
red = "#f07178"
blue = "#59c2ff"
purple = "#d2a6ff"
orange = "#ff8f40"
cyan = "#95e6cb"
graph = ["#59c2ff", "#d2a6ff", "#aad94c", "#ff8f40", "#95e6cb", "#f07178", "#e6b450", "#39bae6", "#ffb454", "#7fd962", "#f29668", "#e6c08a"]
"##,
    ),
    (
        "ayu-mirage",
        r##"
bg = "#1f2430"
fg = "#cccac2"
dim = "#8a8f99"
faint = "#5c6773"
border = "#33415e"
accent = "#ffcc66"
on_accent = "#1f2430"
sel_bg = "#33415e"
sel_dim = "#242936"
popup_bg = "#1c212b"
input_bg = "#242936"
green = "#d5ff80"
yellow = "#ffcc66"
red = "#f28779"
blue = "#73d0ff"
purple = "#dfbfff"
orange = "#ffad66"
cyan = "#95e6cb"
graph = ["#73d0ff", "#dfbfff", "#d5ff80", "#ffad66", "#95e6cb", "#f28779", "#ffcc66", "#5ccfe6", "#ffd173", "#87d96c", "#f29e74", "#ffdfb3"]
"##,
    ),
    (
        "ayu-light",
        r##"
bg = "#fcfcfc"
fg = "#5c6166"
dim = "#8a9199"
faint = "#adaeb1"
border = "#e7eaed"
accent = "#ffaa33"
on_accent = "#1f2430"
sel_bg = "#d6e4f0"
sel_dim = "#eef0f2"
popup_bg = "#f8f9fa"
input_bg = "#eef0f2"
green = "#86b300"
yellow = "#f2ae49"
red = "#f07171"
blue = "#399ee6"
purple = "#a37acc"
orange = "#fa8d3e"
cyan = "#4cbf99"
graph = ["#399ee6", "#a37acc", "#86b300", "#fa8d3e", "#4cbf99", "#f07171", "#f2ae49", "#55b4d4", "#e6ba7e", "#6cbf43", "#ed9366", "#c97bc0"]
"##,
    ),
    (
        "dracula",
        r##"
bg = "#282a36"
fg = "#f8f8f2"
dim = "#bfbfbf"
faint = "#6272a4"
border = "#44475a"
accent = "#bd93f9"
on_accent = "#282a36"
sel_bg = "#44475a"
sel_dim = "#343746"
popup_bg = "#21222c"
input_bg = "#343746"
green = "#50fa7b"
yellow = "#f1fa8c"
red = "#ff5555"
blue = "#8be9fd"
purple = "#bd93f9"
orange = "#ffb86c"
cyan = "#8be9fd"
graph = ["#bd93f9", "#ff79c6", "#50fa7b", "#ffb86c", "#8be9fd", "#ff5555", "#f1fa8c", "#6272a4", "#d6acff", "#ff92df", "#69ff94", "#ffffa5"]
"##,
    ),
    (
        "nord",
        r##"
bg = "#2e3440"
fg = "#d8dee9"
dim = "#a3abb9"
faint = "#616e88"
border = "#4c566a"
accent = "#88c0d0"
on_accent = "#2e3440"
sel_bg = "#434c5e"
sel_dim = "#3b4252"
popup_bg = "#3b4252"
input_bg = "#3b4252"
green = "#a3be8c"
yellow = "#ebcb8b"
red = "#bf616a"
blue = "#81a1c1"
purple = "#b48ead"
orange = "#d08770"
cyan = "#8fbcbb"
graph = ["#88c0d0", "#b48ead", "#a3be8c", "#d08770", "#8fbcbb", "#bf616a", "#ebcb8b", "#81a1c1", "#5e81ac", "#c8a2c8", "#b9d49d", "#e5b17a"]
"##,
    ),
    (
        "tokyo-night",
        r##"
bg = "#1a1b26"
fg = "#c0caf5"
dim = "#a9b1d6"
faint = "#565f89"
border = "#292e42"
accent = "#7aa2f7"
on_accent = "#1a1b26"
sel_bg = "#283457"
sel_dim = "#24283b"
popup_bg = "#16161e"
input_bg = "#24283b"
green = "#9ece6a"
yellow = "#e0af68"
red = "#f7768e"
blue = "#7aa2f7"
purple = "#bb9af7"
orange = "#ff9e64"
cyan = "#7dcfff"
graph = ["#7aa2f7", "#bb9af7", "#9ece6a", "#ff9e64", "#7dcfff", "#f7768e", "#e0af68", "#2ac3de", "#c0a36e", "#73daca", "#ff007c", "#b4f9f8"]
"##,
    ),
    (
        "one-dark",
        r##"
bg = "#282c34"
fg = "#abb2bf"
dim = "#7f848e"
faint = "#5c6370"
border = "#3e4451"
accent = "#61afef"
on_accent = "#282c34"
sel_bg = "#3e4451"
sel_dim = "#2c313c"
popup_bg = "#21252b"
input_bg = "#2c313c"
green = "#98c379"
yellow = "#e5c07b"
red = "#e06c75"
blue = "#61afef"
purple = "#c678dd"
orange = "#d19a66"
cyan = "#56b6c2"
"##,
    ),
    (
        "solarized-dark",
        r##"
bg = "#002b36"
fg = "#93a1a1"
dim = "#839496"
faint = "#586e75"
border = "#0d4a59"
accent = "#268bd2"
sel_bg = "#073642"
sel_dim = "#073642"
popup_bg = "#073642"
input_bg = "#073642"
green = "#859900"
yellow = "#b58900"
red = "#dc322f"
blue = "#268bd2"
purple = "#6c71c4"
orange = "#cb4b16"
cyan = "#2aa198"
graph = ["#268bd2", "#d33682", "#859900", "#cb4b16", "#2aa198", "#dc322f", "#b58900", "#6c71c4"]
"##,
    ),
    (
        "solarized-light",
        r##"
bg = "#fdf6e3"
fg = "#586e75"
dim = "#657b83"
faint = "#93a1a1"
border = "#e3dcc8"
accent = "#268bd2"
sel_bg = "#eee8d5"
sel_dim = "#eee8d5"
popup_bg = "#f5efdc"
input_bg = "#eee8d5"
green = "#859900"
yellow = "#b58900"
red = "#dc322f"
blue = "#268bd2"
purple = "#6c71c4"
orange = "#cb4b16"
cyan = "#2aa198"
graph = ["#268bd2", "#d33682", "#859900", "#cb4b16", "#2aa198", "#dc322f", "#b58900", "#6c71c4"]
"##,
    ),
    (
        "monokai",
        r##"
bg = "#272822"
fg = "#f8f8f2"
dim = "#a59f85"
faint = "#75715e"
border = "#3e3d32"
accent = "#a6e22e"
on_accent = "#272822"
sel_bg = "#49483e"
sel_dim = "#3e3d32"
popup_bg = "#1e1f1c"
input_bg = "#3e3d32"
green = "#a6e22e"
yellow = "#e6db74"
red = "#f92672"
blue = "#66d9ef"
purple = "#ae81ff"
orange = "#fd971f"
cyan = "#66d9ef"
"##,
    ),
    (
        "everforest",
        r##"
bg = "#2d353b"
fg = "#d3c6aa"
dim = "#9da9a0"
faint = "#7a8478"
border = "#475258"
accent = "#a7c080"
on_accent = "#2d353b"
sel_bg = "#475258"
sel_dim = "#343f44"
popup_bg = "#232a2e"
input_bg = "#343f44"
green = "#a7c080"
yellow = "#dbbc7f"
red = "#e67e80"
blue = "#7fbbb3"
purple = "#d699b6"
orange = "#e69875"
cyan = "#83c092"
"##,
    ),
    (
        "rose-pine",
        r##"
bg = "#191724"
fg = "#e0def4"
dim = "#908caa"
faint = "#6e6a86"
border = "#403d52"
accent = "#c4a7e7"
on_accent = "#191724"
sel_bg = "#403d52"
sel_dim = "#26233a"
popup_bg = "#1f1d2e"
input_bg = "#26233a"
green = "#9ccfd8"
yellow = "#f6c177"
red = "#eb6f92"
blue = "#31748f"
purple = "#c4a7e7"
orange = "#ebbcba"
cyan = "#9ccfd8"
graph = ["#c4a7e7", "#eb6f92", "#9ccfd8", "#f6c177", "#ebbcba", "#31748f"]
"##,
    ),
    (
        "kanagawa",
        r##"
bg = "#1f1f28"
fg = "#dcd7ba"
dim = "#a6a69c"
faint = "#727169"
border = "#363646"
accent = "#7e9cd8"
on_accent = "#1f1f28"
sel_bg = "#2d4f67"
sel_dim = "#2a2a37"
popup_bg = "#16161d"
input_bg = "#2a2a37"
green = "#98bb6c"
yellow = "#e6c384"
red = "#e46876"
blue = "#7e9cd8"
purple = "#957fb8"
orange = "#ffa066"
cyan = "#7fb4ca"
graph = ["#7e9cd8", "#957fb8", "#98bb6c", "#ffa066", "#7fb4ca", "#e46876", "#e6c384", "#d27e99", "#6a9589", "#c0a36e", "#a3d4d5", "#ff5d62"]
"##,
    ),
    (
        "terminal",
        r##"
# Uses your terminal's own palette and background.
bg = "reset"
fg = "reset"
dim = "gray"
faint = "darkgray"
border = "darkgray"
accent = "blue"
on_accent = "white"
sel_bg = "darkgray"
sel_dim = "black"
hover = "black"
popup_bg = "black"
input_bg = "black"
green = "green"
yellow = "yellow"
red = "red"
blue = "blue"
purple = "magenta"
orange = "lightred"
cyan = "cyan"
diff_add_bg = "reset"
diff_del_bg = "reset"
graph = ["blue", "magenta", "green", "yellow", "cyan", "red", "lightblue", "lightmagenta", "lightgreen", "lightyellow", "lightcyan", "lightred"]
"##,
    ),
];

// ---------------------------------------------------------------------------
// Persistent config (just the theme for now)
// ---------------------------------------------------------------------------

pub fn config_get(key: &str) -> Option<toml::Value> {
    let s = std::fs::read_to_string(config_dir().join("config.toml")).ok()?;
    let t: toml::Table = s.parse().ok()?;
    t.get(key).cloned()
}

pub fn config_set(key: &str, v: toml::Value) {
    let path = config_dir().join("config.toml");
    let mut t: toml::Table = std::fs::read_to_string(&path).ok().and_then(|s| s.parse().ok()).unwrap_or_default();
    t.insert(key.into(), v);
    let _ = std::fs::create_dir_all(config_dir());
    let _ = std::fs::write(path, toml::to_string(&t).unwrap_or_default());
}

pub fn load_config_theme() -> Option<String> {
    let s = std::fs::read_to_string(config_dir().join("config.toml")).ok()?;
    let t: toml::Table = s.parse().ok()?;
    t.get("theme").and_then(|v| v.as_str()).map(|s| s.to_string())
}

pub fn save_config_theme(name: &str) {
    let path = config_dir().join("config.toml");
    let mut t: toml::Table = std::fs::read_to_string(&path).ok().and_then(|s| s.parse().ok()).unwrap_or_default();
    t.insert("theme".into(), toml::Value::String(name.into()));
    let _ = std::fs::create_dir_all(config_dir());
    let _ = std::fs::write(path, toml::to_string(&t).unwrap_or_default());
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtins_parse() {
        for (n, src) in super::BUILTIN {
            super::parse(src, Some(n)).unwrap_or_else(|e| panic!("{n}: {e}"));
        }
    }
    #[test]
    fn minimal_and_extends() {
        super::parse("bg='#000000'\nfg='#ffffff'\naccent='#ff0000'", None).unwrap();
        let t = super::parse("extends='nord'\naccent='#ff0000'", None).unwrap();
        assert_eq!(t.accent, ratatui::style::Color::Rgb(255, 0, 0));
    }
}
