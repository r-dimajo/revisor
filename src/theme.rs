//! Color themes.
//!
//! A theme is a small TOML table of colors. Only `bg`, `fg` and `accent` are
//! required: everything else is derived (blended) when missing. Built-in
//! themes use the same format as user themes, which live in
//! `~/.config/revisor/themes/<name>.toml`.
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
    /// Code colors, indexed by `syntax::Tok`.
    pub syn: [Color; crate::syntax::N_TOK],
}

/// Keys of the `[syntax]` table of a theme, in `syntax::Tok` order.
pub const SYNTAX_KEYS: [&str; crate::syntax::N_TOK] = [
    "plain", "comment", "keyword", "control", "string", "escape", "regex", "number", "constant", "function", "type", "variable", "property", "parameter", "operator",
    "punctuation", "macro", "attribute", "tag", "heading", "link", "inserted", "deleted",
];

/// Style of a code token in the active theme.
pub fn syn_style(t: crate::syntax::Tok) -> Style {
    use crate::syntax::Tok;
    let s = Style::new().fg(self::t().syn[t as usize]);
    match t {
        Tok::Comment => s.add_modifier(Modifier::ITALIC),
        Tok::Heading => s.add_modifier(Modifier::BOLD),
        Tok::Link => s.add_modifier(Modifier::UNDERLINED),
        _ => s,
    }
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
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| {
        // Windows: %APPDATA%\revisor
        if cfg!(windows)
            && let Some(a) = std::env::var_os("APPDATA")
        {
            return PathBuf::from(a);
        }
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
    });
    let dir = base.join("revisor");
    // revisor used to be called anygit: carry its settings and themes over once.
    let old = base.join("anygit");
    if !dir.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &dir);
    }
    dir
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
        return Some(format!("# revisor theme (based on '{name}')\n# Only bg, fg and accent are required; other keys are derived when missing.\n{}\n", src.trim()));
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

/// Code colors: the `[syntax]` table, else the base theme, else derived from the palette.
fn parse_syntax(table: &toml::Table, base: Option<[Color; crate::syntax::N_TOK]>, fg: Color, bg: Color, pal: [Color; 7]) -> Result<[Color; crate::syntax::N_TOK], String> {
    let [green, yellow, red, blue, purple, orange, cyan] = pal;
    let mix = |a: Color, b: Color, t: f32, fallback: Color| if rgb(a).is_some() && rgb(b).is_some() { blend(a, b, t) } else { fallback };
    let derived = [
        fg,
        mix(fg, bg, 0.45, Color::DarkGray),
        purple,
        purple,
        green,
        orange,
        orange,
        orange,
        orange,
        blue,
        yellow,
        fg,
        mix(cyan, fg, 0.35, cyan),
        mix(orange, fg, 0.35, orange),
        cyan,
        mix(fg, bg, 0.25, fg),
        cyan,
        yellow,
        red,
        blue,
        cyan,
        green,
        red,
    ];
    let mut syn = base.unwrap_or(derived);
    if let Some(v) = table.get("syntax") {
        let t = v.as_table().ok_or("'syntax' must be a table")?;
        for (k, v) in t {
            let i = SYNTAX_KEYS.iter().position(|n| n == k).ok_or_else(|| format!("unknown syntax color '{k}' (known: {})", SYNTAX_KEYS.join(", ")))?;
            let s = v.as_str().ok_or_else(|| format!("syntax.{k} must be a string"))?;
            syn[i] = s.parse::<Color>().map_err(|_| format!("invalid color for syntax.{k}: {s}"))?;
        }
        // `plain` follows `fg` unless given.
        if !t.contains_key("plain") && base.is_none() {
            syn[0] = fg;
        }
    }
    Ok(syn)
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
    let syn = parse_syntax(&table, b.map(|b| b.syn), fg, bg, [green, yellow, red, blue, purple, orange, cyan])?;
    Ok(Theme {
        syn,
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

[syntax]
comment = "#6a9955"
keyword = "#569cd6"
control = "#c586c0"
string = "#ce9178"
escape = "#d7ba7d"
regex = "#d16969"
number = "#b5cea8"
constant = "#4fc1ff"
function = "#dcdcaa"
type = "#4ec9b0"
variable = "#9cdcfe"
property = "#9cdcfe"
parameter = "#9cdcfe"
operator = "#d4d4d4"
punctuation = "#cccccc"
macro = "#dcdcaa"
attribute = "#9cdcfe"
tag = "#569cd6"
heading = "#569cd6"
link = "#3794ff"
inserted = "#b5cea8"
deleted = "#ce9178"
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

[syntax]
comment = "#008000"
keyword = "#0000ff"
control = "#af00db"
string = "#a31515"
escape = "#ee0000"
regex = "#811f3f"
number = "#098658"
constant = "#0070c1"
function = "#795e26"
type = "#267f99"
variable = "#001080"
property = "#001080"
parameter = "#001080"
operator = "#3b3b3b"
punctuation = "#3b3b3b"
macro = "#795e26"
attribute = "#e50000"
tag = "#800000"
heading = "#800000"
link = "#005fb8"
inserted = "#098658"
deleted = "#a31515"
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

[syntax]
comment = "#848bbd"
keyword = "#fede5d"
control = "#fede5d"
string = "#ff8b39"
escape = "#f97e72"
regex = "#f97e72"
number = "#f97e72"
constant = "#f97e72"
function = "#36f9f6"
type = "#fe4450"
variable = "#ff7edb"
property = "#ff7edb"
parameter = "#ff7edb"
operator = "#fede5d"
punctuation = "#b6b1c4"
macro = "#36f9f6"
attribute = "#fede5d"
tag = "#72f1b8"
heading = "#ff7edb"
link = "#03edf9"
inserted = "#72f1b8"
deleted = "#fe4450"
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

[syntax]
comment = "#928374"
keyword = "#fb4934"
control = "#fb4934"
string = "#b8bb26"
escape = "#fe8019"
regex = "#fe8019"
number = "#d3869b"
constant = "#d3869b"
function = "#b8bb26"
type = "#fabd2f"
variable = "#83a598"
property = "#83a598"
parameter = "#83a598"
operator = "#fe8019"
punctuation = "#a89984"
macro = "#8ec07c"
attribute = "#fabd2f"
tag = "#8ec07c"
heading = "#fabd2f"
link = "#83a598"
inserted = "#b8bb26"
deleted = "#fb4934"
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

[syntax]
comment = "#928374"
keyword = "#9d0006"
control = "#9d0006"
string = "#79740e"
escape = "#af3a03"
regex = "#af3a03"
number = "#8f3f71"
constant = "#8f3f71"
function = "#79740e"
type = "#b57614"
variable = "#076678"
property = "#076678"
parameter = "#076678"
operator = "#af3a03"
punctuation = "#7c6f64"
macro = "#427b58"
attribute = "#b57614"
tag = "#427b58"
heading = "#b57614"
link = "#076678"
inserted = "#79740e"
deleted = "#9d0006"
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

[syntax]
comment = "#9399b2"
keyword = "#cba6f7"
control = "#cba6f7"
string = "#a6e3a1"
escape = "#f5c2e7"
regex = "#f5c2e7"
number = "#fab387"
constant = "#fab387"
function = "#89b4fa"
type = "#f9e2af"
variable = "#cdd6f4"
property = "#94e2d5"
parameter = "#eba0ac"
operator = "#94e2d5"
punctuation = "#9399b2"
macro = "#94e2d5"
attribute = "#f9e2af"
tag = "#89b4fa"
heading = "#89b4fa"
link = "#89b4fa"
inserted = "#a6e3a1"
deleted = "#eba0ac"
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

[syntax]
comment = "#939ab7"
keyword = "#c6a0f6"
control = "#c6a0f6"
string = "#a6da95"
escape = "#f5bde6"
regex = "#f5bde6"
number = "#f5a97f"
constant = "#f5a97f"
function = "#8aadf4"
type = "#eed49f"
variable = "#cad3f5"
property = "#8bd5ca"
parameter = "#ee99a0"
operator = "#8bd5ca"
punctuation = "#939ab7"
macro = "#8bd5ca"
attribute = "#eed49f"
tag = "#8aadf4"
heading = "#8aadf4"
link = "#8aadf4"
inserted = "#a6da95"
deleted = "#ee99a0"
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

[syntax]
comment = "#949cbb"
keyword = "#ca9ee6"
control = "#ca9ee6"
string = "#a6d189"
escape = "#f4b8e4"
regex = "#f4b8e4"
number = "#ef9f76"
constant = "#ef9f76"
function = "#8caaee"
type = "#e5c890"
variable = "#c6d0f5"
property = "#81c8be"
parameter = "#ea999c"
operator = "#81c8be"
punctuation = "#949cbb"
macro = "#81c8be"
attribute = "#e5c890"
tag = "#8caaee"
heading = "#8caaee"
link = "#8caaee"
inserted = "#a6d189"
deleted = "#ea999c"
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

[syntax]
comment = "#7c7f93"
keyword = "#8839ef"
control = "#8839ef"
string = "#40a02b"
escape = "#ea76cb"
regex = "#ea76cb"
number = "#fe640b"
constant = "#fe640b"
function = "#1e66f5"
type = "#df8e1d"
variable = "#4c4f69"
property = "#179299"
parameter = "#e64553"
operator = "#179299"
punctuation = "#7c7f93"
macro = "#179299"
attribute = "#df8e1d"
tag = "#1e66f5"
heading = "#1e66f5"
link = "#1e66f5"
inserted = "#40a02b"
deleted = "#e64553"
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

[syntax]
comment = "#5a6673"
keyword = "#ff8f40"
control = "#ff8f40"
string = "#aad94c"
escape = "#95e6cb"
regex = "#95e6cb"
number = "#d2a6ff"
constant = "#d2a6ff"
function = "#ffb454"
type = "#59c2ff"
variable = "#bfbdb6"
property = "#f07178"
parameter = "#d2a6ff"
operator = "#f29668"
punctuation = "#bfbdb6"
macro = "#ffb454"
attribute = "#ffb454"
tag = "#39bae6"
heading = "#ffb454"
link = "#39bae6"
inserted = "#aad94c"
deleted = "#f07178"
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

[syntax]
comment = "#6e7c8f"
keyword = "#ffad66"
control = "#ffad66"
string = "#d5ff80"
escape = "#95e6cb"
regex = "#95e6cb"
number = "#dfbfff"
constant = "#dfbfff"
function = "#ffd173"
type = "#73d0ff"
variable = "#cccac2"
property = "#f28779"
parameter = "#dfbfff"
operator = "#f29e74"
punctuation = "#cccac2"
macro = "#ffd173"
attribute = "#ffd173"
tag = "#5ccfe6"
heading = "#ffd173"
link = "#5ccfe6"
inserted = "#d5ff80"
deleted = "#f28779"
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

[syntax]
comment = "#8a9199"
keyword = "#fa8d3e"
control = "#fa8d3e"
string = "#86b300"
escape = "#4cbf99"
regex = "#4cbf99"
number = "#a37acc"
constant = "#a37acc"
function = "#f2ae49"
type = "#399ee6"
variable = "#5c6166"
property = "#f07171"
parameter = "#a37acc"
operator = "#ed9366"
punctuation = "#5c6166"
macro = "#f2ae49"
attribute = "#f2ae49"
tag = "#55b4d4"
heading = "#f2ae49"
link = "#55b4d4"
inserted = "#86b300"
deleted = "#f07171"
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

[syntax]
comment = "#6272a4"
keyword = "#ff79c6"
control = "#ff79c6"
string = "#f1fa8c"
escape = "#ff79c6"
regex = "#ff5555"
number = "#bd93f9"
constant = "#bd93f9"
function = "#50fa7b"
type = "#8be9fd"
variable = "#f8f8f2"
property = "#f8f8f2"
parameter = "#ffb86c"
operator = "#ff79c6"
punctuation = "#f8f8f2"
macro = "#50fa7b"
attribute = "#50fa7b"
tag = "#ff79c6"
heading = "#bd93f9"
link = "#8be9fd"
inserted = "#50fa7b"
deleted = "#ff5555"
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

[syntax]
comment = "#616e88"
keyword = "#81a1c1"
control = "#81a1c1"
string = "#a3be8c"
escape = "#ebcb8b"
regex = "#ebcb8b"
number = "#b48ead"
constant = "#81a1c1"
function = "#88c0d0"
type = "#8fbcbb"
variable = "#d8dee9"
property = "#d8dee9"
parameter = "#d8dee9"
operator = "#81a1c1"
punctuation = "#eceff4"
macro = "#5e81ac"
attribute = "#d08770"
tag = "#81a1c1"
heading = "#88c0d0"
link = "#88c0d0"
inserted = "#a3be8c"
deleted = "#bf616a"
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

[syntax]
comment = "#565f89"
keyword = "#bb9af7"
control = "#bb9af7"
string = "#9ece6a"
escape = "#89ddff"
regex = "#b4f9f8"
number = "#ff9e64"
constant = "#ff9e64"
function = "#7aa2f7"
type = "#2ac3de"
variable = "#c0caf5"
property = "#73daca"
parameter = "#e0af68"
operator = "#89ddff"
punctuation = "#9abdf5"
macro = "#7dcfff"
attribute = "#bb9af7"
tag = "#f7768e"
heading = "#7aa2f7"
link = "#73daca"
inserted = "#9ece6a"
deleted = "#f7768e"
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

[syntax]
comment = "#7f848e"
keyword = "#c678dd"
control = "#c678dd"
string = "#98c379"
escape = "#56b6c2"
regex = "#56b6c2"
number = "#d19a66"
constant = "#d19a66"
function = "#61afef"
type = "#e5c07b"
variable = "#abb2bf"
property = "#e06c75"
parameter = "#e06c75"
operator = "#56b6c2"
punctuation = "#abb2bf"
macro = "#56b6c2"
attribute = "#d19a66"
tag = "#e06c75"
heading = "#e06c75"
link = "#61afef"
inserted = "#98c379"
deleted = "#e06c75"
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

[syntax]
keyword = "#859900"
control = "#859900"
string = "#2aa198"
escape = "#dc322f"
regex = "#dc322f"
number = "#d33682"
constant = "#cb4b16"
function = "#268bd2"
type = "#b58900"
property = "#268bd2"
parameter = "#268bd2"
operator = "#859900"
macro = "#cb4b16"
attribute = "#b58900"
tag = "#268bd2"
heading = "#268bd2"
link = "#6c71c4"
inserted = "#859900"
deleted = "#dc322f"
comment = "#586e75"
variable = "#839496"
punctuation = "#839496"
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

[syntax]
keyword = "#859900"
control = "#859900"
string = "#2aa198"
escape = "#dc322f"
regex = "#dc322f"
number = "#d33682"
constant = "#cb4b16"
function = "#268bd2"
type = "#b58900"
property = "#268bd2"
parameter = "#268bd2"
operator = "#859900"
macro = "#cb4b16"
attribute = "#b58900"
tag = "#268bd2"
heading = "#268bd2"
link = "#6c71c4"
inserted = "#859900"
deleted = "#dc322f"
comment = "#93a1a1"
variable = "#657b83"
punctuation = "#657b83"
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

[syntax]
comment = "#88846f"
keyword = "#f92672"
control = "#f92672"
string = "#e6db74"
escape = "#ae81ff"
regex = "#e6db74"
number = "#ae81ff"
constant = "#ae81ff"
function = "#a6e22e"
type = "#66d9ef"
variable = "#f8f8f2"
property = "#f8f8f2"
parameter = "#fd971f"
operator = "#f92672"
punctuation = "#f8f8f2"
macro = "#a6e22e"
attribute = "#a6e22e"
tag = "#f92672"
heading = "#a6e22e"
link = "#66d9ef"
inserted = "#a6e22e"
deleted = "#f92672"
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

[syntax]
comment = "#859289"
keyword = "#e67e80"
control = "#e67e80"
string = "#83c092"
escape = "#e69875"
regex = "#e69875"
number = "#d699b6"
constant = "#d699b6"
function = "#a7c080"
type = "#dbbc7f"
variable = "#d3c6aa"
property = "#7fbbb3"
parameter = "#d3c6aa"
operator = "#e69875"
punctuation = "#9da9a0"
macro = "#83c092"
attribute = "#dbbc7f"
tag = "#e67e80"
heading = "#a7c080"
link = "#7fbbb3"
inserted = "#a7c080"
deleted = "#e67e80"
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

[syntax]
comment = "#6e6a86"
keyword = "#31748f"
control = "#31748f"
string = "#f6c177"
escape = "#eb6f92"
regex = "#eb6f92"
number = "#f6c177"
constant = "#ebbcba"
function = "#ebbcba"
type = "#9ccfd8"
variable = "#e0def4"
property = "#9ccfd8"
parameter = "#c4a7e7"
operator = "#908caa"
punctuation = "#908caa"
macro = "#c4a7e7"
attribute = "#c4a7e7"
tag = "#9ccfd8"
heading = "#c4a7e7"
link = "#9ccfd8"
inserted = "#9ccfd8"
deleted = "#eb6f92"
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

[syntax]
comment = "#727169"
keyword = "#957fb8"
control = "#957fb8"
string = "#98bb6c"
escape = "#e6c384"
regex = "#e6c384"
number = "#d27e99"
constant = "#ffa066"
function = "#7e9cd8"
type = "#7aa89f"
variable = "#dcd7ba"
property = "#e6c384"
parameter = "#b8b4d0"
operator = "#c0a36e"
punctuation = "#9cabca"
macro = "#e46876"
attribute = "#e6c384"
tag = "#7fb4ca"
heading = "#7e9cd8"
link = "#7fb4ca"
inserted = "#98bb6c"
deleted = "#e46876"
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
