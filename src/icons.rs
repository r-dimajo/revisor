//! File-type icons, with selectable icon sets (like VSCode's "File Icon Theme").
//!
//! * `seti`     – VSCode's default Seti icons, colored (Nerd Font)
//! * `material` – Material Design icons, colored (Nerd Font)
//! * `codicons` – VSCode's minimal monochrome codicons (Nerd Font)
//! * `dots`     – a colored dot per language, works with any font
//! * `none`     – no icons
//!
//! Pick one with `I` (live preview), `icons = "material"` in
//! ~/.config/revisor/config.toml, or `--icons NAME`.

use ratatui::style::Color;
use std::sync::atomic::{AtomicU8, Ordering};

pub const STYLES: [&str; 5] = ["seti", "material", "codicons", "dots", "none"];
pub const STYLE_DESC: [&str; 5] = ["VSCode Seti, colored · needs a Nerd Font", "Material Design, colored · needs a Nerd Font", "VSCode minimal · needs a Nerd Font", "Colored dots, any font (default)", "No icons"];

static STYLE: AtomicU8 = AtomicU8::new(0);

pub fn style() -> &'static str {
    STYLES[STYLE.load(Ordering::Relaxed) as usize % STYLES.len()]
}

/// Set the icon style by name; returns false for an unknown name.
pub fn set_style(name: &str) -> bool {
    match STYLES.iter().position(|s| *s == name) {
        Some(i) => {
            STYLE.store(i as u8, Ordering::Relaxed);
            true
        }
        None => false,
    }
}

/// A glyph to draw; `color: None` means "use the theme's dim text color".
#[derive(Clone, Copy, Debug)]
pub struct Icon {
    pub glyph: &'static str,
    pub color: Option<Color>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cat {
    Code,
    Data,
    Doc,
    Media,
    Archive,
    Lock,
    Git,
    Shell,
    Config,
    Key,
    Package,
    Database,
    Binary,
    Default,
}

impl Cat {
    fn codicon(self) -> &'static str {
        match self {
            Cat::Code => "\u{eae9}",
            Cat::Data => "\u{eb0f}",
            Cat::Doc => "\u{ec5e}",
            Cat::Media => "\u{eaea}",
            Cat::Archive => "\u{eaef}",
            Cat::Lock => "\u{ea75}",
            Cat::Git => "\u{eafc}",
            Cat::Shell => "\u{ea85}",
            Cat::Config => "\u{eb51}",
            Cat::Key => "\u{eb11}",
            Cat::Package => "\u{eb29}",
            Cat::Database => "\u{eace}",
            Cat::Binary => "\u{eae8}",
            Cat::Default => "\u{ea7b}",
        }
    }
    fn material(self) -> &'static str {
        match self {
            Cat::Code => "\u{f022e}",
            Cat::Data => "\u{f0626}",
            Cat::Doc => "\u{f0219}",
            Cat::Media => "\u{f021f}",
            Cat::Archive => "\u{f05c4}",
            Cat::Lock => "\u{f033e}",
            Cat::Git => "\u{f02a2}",
            Cat::Shell => "\u{f018d}",
            Cat::Config => "\u{f107b}",
            Cat::Key => "\u{f0306}",
            Cat::Package => "\u{f06f7}",
            Cat::Database => "\u{f01bc}",
            Cat::Binary => "\u{f061a}",
            Cat::Default => "\u{f0214}",
        }
    }
}

/// One file type: its Seti glyph, Material glyph (empty = category default),
/// category (for codicons) and color.
#[derive(Clone, Copy)]
struct Kind {
    seti: &'static str,
    md: &'static str,
    cat: Cat,
    color: u32,
}

const fn k(seti: &'static str, md: &'static str, cat: Cat, color: u32) -> Kind {
    Kind { seti, md, cat, color }
}

const fn rgb(c: u32) -> Color {
    Color::Rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn render(kd: Kind) -> Option<Icon> {
    let color = Some(rgb(kd.color));
    match style() {
        "seti" => Some(Icon { glyph: kd.seti, color }),
        "material" => Some(Icon { glyph: if kd.md.is_empty() { kd.cat.material() } else { kd.md }, color }),
        "codicons" => Some(Icon { glyph: kd.cat.codicon(), color: None }),
        "dots" => Some(Icon { glyph: if kd.cat == Cat::Default { "○" } else { "●" }, color }),
        _ => None,
    }
}

/// Folder icon for the tree view (None when the style has none).
pub fn folder(open: bool) -> Option<Icon> {
    let color = Some(rgb(0x7d9bd1));
    let glyph = match (style(), open) {
        ("seti", false) => "\u{e5ff}",
        ("seti", true) => "\u{e5fe}",
        ("material", false) => "\u{f024b}",
        ("material", true) => "\u{f0770}",
        ("codicons", false) => return Some(Icon { glyph: "\u{ea83}", color: None }),
        ("codicons", true) => return Some(Icon { glyph: "\u{eaf7}", color: None }),
        _ => return None,
    };
    Some(Icon { glyph, color })
}

/// Icon for a file path in the current style.
pub fn for_path(path: &str) -> Option<Icon> {
    render(kind_of(path))
}

/// A few sample glyphs (rs py js md json folder) to preview a style in the picker.
pub fn sample(name: &str) -> String {
    let prev = style();
    set_style(name);
    let mut out = String::new();
    for p in ["a.rs", "a.py", "a.ts", "a.md", "a.json", "Dockerfile"] {
        if let Some(i) = for_path(p) {
            out.push_str(i.glyph);
            out.push(' ');
        }
    }
    set_style(prev);
    out.trim_end().to_string()
}

// Codepoints checked against the Nerd Fonts glyph table (glyphnames.json).
const RUST: Kind = k("\u{e7a8}", "\u{f1617}", Cat::Code, 0xdea584);
const GO: Kind = k("\u{e627}", "\u{f07d3}", Cat::Code, 0x00add8);
const PYTHON: Kind = k("\u{e606}", "\u{f0320}", Cat::Code, 0xffbc03);
const NOTEBOOK: Kind = k("\u{e678}", "\u{f0c7e}", Cat::Doc, 0xf57d01);
const JS: Kind = k("\u{e60c}", "\u{f031e}", Cat::Code, 0xcbcb41);
const TS: Kind = k("\u{e628}", "\u{f06e6}", Cat::Code, 0x519aba);
const REACT: Kind = k("\u{e625}", "\u{f0708}", Cat::Code, 0x20c2e3);
const REACT_TS: Kind = k("\u{e625}", "\u{f0708}", Cat::Code, 0x3178c6);
const HTML: Kind = k("\u{e736}", "\u{f031d}", Cat::Code, 0xe44d26);
const CSS: Kind = k("\u{e749}", "\u{f031c}", Cat::Code, 0x42a5f5);
const SASS: Kind = k("\u{e603}", "\u{f07ec}", Cat::Code, 0xf55385);
const LESS: Kind = k("\u{e758}", "\u{f031c}", Cat::Code, 0x8a6cc6);
const JSON: Kind = k("\u{e60b}", "\u{f0626}", Cat::Data, 0xcbcb41);
const YAML: Kind = k("\u{e6a8}", "", Cat::Data, 0xa074c4);
const TOML: Kind = k("\u{e6b2}", "", Cat::Data, 0x9c4221);
const MARKDOWN: Kind = k("\u{e73e}", "\u{f0354}", Cat::Doc, 0x519aba);
const C: Kind = k("\u{e61e}", "\u{f0671}", Cat::Code, 0x599eff);
const CPP: Kind = k("\u{e61d}", "\u{f0672}", Cat::Code, 0xf34b7d);
const HEADER: Kind = k("\u{f0fd}", "\u{f0671}", Cat::Code, 0xa074c4);
const CSHARP: Kind = k("\u{e648}", "\u{f031b}", Cat::Code, 0x68217a);
const JAVA: Kind = k("\u{e738}", "\u{f0b37}", Cat::Code, 0xcc3e44);
const KOTLIN: Kind = k("\u{e634}", "\u{f1219}", Cat::Code, 0x7f52ff);
const SWIFT: Kind = k("\u{e755}", "\u{f06e5}", Cat::Code, 0xe37933);
const RUBY: Kind = k("\u{e739}", "\u{f0d2d}", Cat::Code, 0xcc342d);
const PHP: Kind = k("\u{e73d}", "\u{f031f}", Cat::Code, 0xa074c4);
const LUA: Kind = k("\u{e620}", "\u{f08b1}", Cat::Code, 0x51a0cf);
const SHELL: Kind = k("\u{e795}", "\u{f1183}", Cat::Shell, 0x89e051);
const POWERSHELL: Kind = k("\u{e683}", "\u{f0a0a}", Cat::Shell, 0x4273ca);
const DOCKER: Kind = k("\u{f308}", "\u{f0868}", Cat::Config, 0x458ee6);
const MAKE: Kind = k("\u{e673}", "\u{f107b}", Cat::Config, 0x6d8086);
const CMAKE: Kind = k("\u{e794}", "\u{f107b}", Cat::Config, 0x6d8086);
const GIT: Kind = k("\u{e702}", "\u{f02a2}", Cat::Git, 0xf54d27);
const LOCK: Kind = k("\u{f023}", "\u{f033e}", Cat::Lock, 0xbbbbbb);
const IMAGE: Kind = k("\u{e60d}", "\u{f021f}", Cat::Media, 0xa074c4);
const SVG: Kind = k("\u{e698}", "\u{f0721}", Cat::Media, 0xffb13b);
const PDF: Kind = k("\u{f1c1}", "\u{f0226}", Cat::Doc, 0xb30b00);
const ARCHIVE: Kind = k("\u{f410}", "\u{f05c4}", Cat::Archive, 0xeca517);
const VUE: Kind = k("\u{e6a0}", "\u{f0844}", Cat::Code, 0x8dc149);
const SVELTE: Kind = k("\u{e697}", "", Cat::Code, 0xff3e00);
const ASTRO: Kind = k("\u{e6b3}", "", Cat::Code, 0xe23f67);
const DART: Kind = k("\u{e798}", "", Cat::Code, 0x03a9f4);
const ELIXIR: Kind = k("\u{e62d}", "", Cat::Code, 0xa074c4);
const ERLANG: Kind = k("\u{e7b1}", "", Cat::Code, 0xb83998);
const HASKELL: Kind = k("\u{e777}", "\u{f0c92}", Cat::Code, 0xa074c4);
const SCALA: Kind = k("\u{e737}", "", Cat::Code, 0xcc3e44);
const CLOJURE: Kind = k("\u{e768}", "", Cat::Code, 0x8dc149);
const NIX: Kind = k("\u{f313}", "\u{f1105}", Cat::Code, 0x7ebae4);
const ZIG: Kind = k("\u{e6a9}", "", Cat::Code, 0xf69a1b);
const R: Kind = k("\u{f07d4}", "\u{f07d4}", Cat::Code, 0x2266ba);
const JULIA: Kind = k("\u{e624}", "", Cat::Code, 0xa270ba);
const SQL: Kind = k("\u{e706}", "\u{f01bc}", Cat::Database, 0xdad8d8);
const VIM: Kind = k("\u{e62b}", "", Cat::Code, 0x019833);
const XML: Kind = k("\u{e619}", "\u{f05c0}", Cat::Data, 0xe37933);
const TEXT: Kind = k("\u{f0f6}", "\u{f09a8}", Cat::Doc, 0x89e051);
const TERRAFORM: Kind = k("\u{e69a}", "\u{f1062}", Cat::Config, 0x7b42bc);
const PERL: Kind = k("\u{e769}", "", Cat::Code, 0x519aba);
const OCAML: Kind = k("\u{e67a}", "", Cat::Code, 0xe37933);
const LICENSE: Kind = k("\u{e60a}", "\u{f0fc3}", Cat::Doc, 0xd0bf41);
const ENV: Kind = k("\u{f084}", "\u{f0306}", Cat::Key, 0xfaf743);
const CONFIG: Kind = k("\u{e615}", "\u{f107b}", Cat::Config, 0x6d8086);
const GRAPHQL: Kind = k("\u{e662}", "\u{f0877}", Cat::Data, 0xe535ab);
const GROOVY: Kind = k("\u{e775}", "", Cat::Code, 0x4a687c);
const GRADLE: Kind = k("\u{e660}", "", Cat::Config, 0x02303a);
const CSV: Kind = k("\u{e64a}", "\u{f0c7e}", Cat::Data, 0x89e051);
const FONT: Kind = k("\u{e659}", "\u{f06d6}", Cat::Media, 0xececec);
const VIDEO: Kind = k("\u{e69f}", "\u{f0567}", Cat::Media, 0xfd971f);
const AUDIO: Kind = k("\u{e638}", "\u{f075a}", Cat::Media, 0x00afff);
const ELM: Kind = k("\u{e62c}", "", Cat::Code, 0x519aba);
const NIM: Kind = k("\u{e677}", "", Cat::Code, 0xf3d400);
const CRYSTAL: Kind = k("\u{e62f}", "", Cat::Code, 0xc8c8c8);
const D: Kind = k("\u{e651}", "", Cat::Code, 0xb03931);
const FSHARP: Kind = k("\u{e7a7}", "", Cat::Code, 0x378bba);
const TEX: Kind = k("\u{e69b}", "", Cat::Doc, 0x6ec36e);
const ASM: Kind = k("\u{e637}", "", Cat::Code, 0x0091bd);
const SOLIDITY: Kind = k("\u{e8a6}", "", Cat::Code, 0x519aba);
const NPM: Kind = k("\u{e71e}", "\u{f06f7}", Cat::Package, 0xcb3837);
const TSCONFIG: Kind = k("\u{e69d}", "", Cat::Config, 0x519aba);
const ESLINT: Kind = k("\u{e655}", "", Cat::Config, 0x4b32c3);
const BABEL: Kind = k("\u{e639}", "", Cat::Config, 0xcbcb41);
const WEBPACK: Kind = k("\u{e6a3}", "", Cat::Config, 0x519aba);
const VITE: Kind = k("\u{e8d6}", "", Cat::Config, 0xffa800);
const PRISMA: Kind = k("\u{e684}", "", Cat::Data, 0x5a67d8);
const NGINX: Kind = k("\u{e776}", "", Cat::Config, 0x009639);
const BAZEL: Kind = k("\u{e63a}", "", Cat::Config, 0x89e051);
const JINJA: Kind = k("\u{e66f}", "", Cat::Code, 0xb41717);
const ROS: Kind = k("\u{e893}", "", Cat::Config, 0x5c8dd6);
const ARDUINO: Kind = k("\u{e733}", "", Cat::Code, 0x3c9fb1);
const QT: Kind = k("\u{e87d}", "", Cat::Code, 0x40cd52);
const GODOT: Kind = k("\u{e65f}", "", Cat::Code, 0x478cbf);
const FORTRAN: Kind = k("\u{e7de}", "\u{f121a}", Cat::Code, 0x734f96);
const MATLAB: Kind = k("\u{e82a}", "", Cat::Code, 0xe16737);
const HEX: Kind = k("\u{e667}", "\u{f061a}", Cat::Binary, 0x2e63ff);
const LISP: Kind = k("\u{e6b0}", "", Cat::Code, 0x7ebae4);
const GLEAM: Kind = k("\u{e914}", "", Cat::Code, 0xffaff3);
const TYPST: Kind = k("\u{f37f}", "", Cat::Doc, 0x0dbce0);
const DEFAULT: Kind = k("\u{e64e}", "", Cat::Default, 0x8b949e);


/// File type of a path (by exact file name first, then extension).
fn kind_of(path: &str) -> Kind {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    let by_name = match lower.as_str() {
        "dockerfile" | "containerfile" | "docker-compose.yml" | "docker-compose.yaml" | "compose.yml" | "compose.yaml" | ".dockerignore" => Some(DOCKER),
        "makefile" | "gnumakefile" => Some(MAKE),
        "cmakelists.txt" => Some(CMAKE),
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" | ".mailmap" | ".git-blame-ignore-revs" => Some(GIT),
        "cargo.toml" => Some(RUST),
        "cargo.lock" | "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" | "poetry.lock" | "gemfile.lock" | "composer.lock" | "flake.lock" | "go.sum" | "uv.lock" => Some(LOCK),
        "go.mod" | "go.work" => Some(GO),
        "package.json" | ".npmrc" | ".npmignore" => Some(NPM),
        "tsconfig.json" | "jsconfig.json" => Some(TSCONFIG),
        "requirements.txt" | "pyproject.toml" | "setup.py" | "setup.cfg" | "pipfile" | ".python-version" => Some(PYTHON),
        "gemfile" | "rakefile" | ".ruby-version" => Some(RUBY),
        "license" | "license.md" | "license.txt" | "licence" | "copying" => Some(LICENSE),
        "build.gradle" | "settings.gradle" | "build.gradle.kts" | "settings.gradle.kts" | "gradlew" => Some(GRADLE),
        "build" | "build.bazel" | "workspace" | "workspace.bazel" | "module.bazel" | ".bazelrc" => Some(BAZEL),
        "package.xml" => Some(ROS),
        "nginx.conf" => Some(NGINX),
        "flake.nix" | "default.nix" | "shell.nix" => Some(NIX),
        ".vimrc" | "_vimrc" | ".gvimrc" => Some(VIM),
        ".bashrc" | ".zshrc" | ".bash_profile" | ".profile" | ".zprofile" => Some(SHELL),
        ".editorconfig" | ".clang-format" | ".clang-tidy" | ".prettierrc" => Some(CONFIG),
        _ => None,
    };
    if let Some(i) = by_name {
        return i;
    }
    if lower.starts_with(".env") {
        return ENV;
    }
    if lower.starts_with(".eslintrc") || lower.starts_with("eslint.config") {
        return ESLINT;
    }
    if lower.starts_with(".babelrc") || lower.starts_with("babel.config") {
        return BABEL;
    }
    if lower.starts_with("webpack.config") {
        return WEBPACK;
    }
    if lower.starts_with("vite.config") {
        return VITE;
    }
    if lower.starts_with("readme") {
        return MARKDOWN;
    }
    if lower.starts_with("dockerfile") {
        return DOCKER;
    }
    let ext = match lower.rsplit_once('.') {
        Some((_, e)) => e,
        None => return DEFAULT,
    };
    match ext {
        "rs" => RUST,
        "go" => GO,
        "py" | "pyi" | "pyw" | "pyx" | "pxd" => PYTHON,
        "ipynb" => NOTEBOOK,
        "js" | "mjs" | "cjs" => JS,
        "ts" | "mts" | "cts" => TS,
        "jsx" => REACT,
        "tsx" => REACT_TS,
        "html" | "htm" | "xhtml" => HTML,
        "css" => CSS,
        "scss" | "sass" => SASS,
        "less" => LESS,
        "json" | "jsonc" | "json5" | "geojson" => JSON,
        "yaml" | "yml" => YAML,
        "toml" => TOML,
        "md" | "markdown" | "mdx" | "rst" => MARKDOWN,
        "c" => C,
        "h" | "hh" | "hpp" | "hxx" | "inl" => HEADER,
        "cpp" | "cc" | "cxx" | "c++" | "cu" | "ipp" | "tpp" => CPP,
        "cs" | "csx" => CSHARP,
        "java" | "jar" | "class" => JAVA,
        "kt" | "kts" => KOTLIN,
        "swift" => SWIFT,
        "rb" | "erb" | "gemspec" => RUBY,
        "php" => PHP,
        "lua" | "luau" => LUA,
        "sh" | "bash" | "zsh" | "fish" | "ksh" => SHELL,
        "ps1" | "psm1" | "psd1" => POWERSHELL,
        "mk" | "mak" => MAKE,
        "cmake" => CMAKE,
        "lock" => LOCK,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff" | "avif" | "heic" => IMAGE,
        "svg" => SVG,
        "pdf" => PDF,
        "zip" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "7z" | "rar" | "zst" | "deb" | "rpm" => ARCHIVE,
        "vue" => VUE,
        "svelte" => SVELTE,
        "astro" => ASTRO,
        "dart" => DART,
        "ex" | "exs" | "heex" | "eex" => ELIXIR,
        "erl" | "hrl" => ERLANG,
        "hs" | "lhs" => HASKELL,
        "scala" | "sc" | "sbt" => SCALA,
        "clj" | "cljs" | "cljc" | "edn" => CLOJURE,
        "nix" => NIX,
        "zig" | "zon" => ZIG,
        "r" | "rmd" => R,
        "jl" => JULIA,
        "sql" | "sqlite" | "db" | "psql" => SQL,
        "vim" => VIM,
        "xml" | "xsd" | "xsl" | "plist" | "urdf" | "xacro" | "sdf" => XML,
        "txt" | "log" | "out" => TEXT,
        "tf" | "tfvars" | "hcl" => TERRAFORM,
        "pl" | "pm" => PERL,
        "ml" | "mli" => OCAML,
        "conf" | "cfg" | "ini" | "properties" | "env" => CONFIG,
        "graphql" | "gql" => GRAPHQL,
        "groovy" => GROOVY,
        "gradle" => GRADLE,
        "csv" | "tsv" => CSV,
        "ttf" | "otf" | "woff" | "woff2" | "eot" => FONT,
        "mp4" | "mkv" | "webm" | "mov" | "avi" => VIDEO,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" => AUDIO,
        "elm" => ELM,
        "nim" | "nims" | "nimble" => NIM,
        "cr" => CRYSTAL,
        "d" => D,
        "fs" | "fsi" | "fsx" => FSHARP,
        "tex" | "bib" | "sty" | "cls" => TEX,
        "asm" | "s" | "nasm" => ASM,
        "sol" => SOLIDITY,
        "prisma" => PRISMA,
        "bzl" | "bazel" => BAZEL,
        "j2" | "jinja" | "jinja2" => JINJA,
        "launch" | "msg" | "srv" | "action" => ROS,
        "ino" => ARDUINO,
        "qml" | "ui" | "pro" | "qrc" => QT,
        "gd" | "tscn" | "tres" | "godot" => GODOT,
        "f" | "f90" | "f95" | "f03" | "for" => FORTRAN,
        "m" | "mlx" => MATLAB,
        "hex" | "bin" | "elf" => HEX,
        "lisp" | "lsp" | "el" | "scm" | "rkt" => LISP,
        "gleam" => GLEAM,
        "typ" => TYPST,
        "patch" | "diff" => GIT,
        _ => DEFAULT,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lookups() {
        use super::kind_of;
        assert_eq!(kind_of("src/main.rs").seti, "\u{e7a8}");
        assert_eq!(kind_of("a/Dockerfile").seti, "\u{f308}");
        assert_eq!(kind_of("Cargo.lock").seti, "\u{f023}");
        assert_eq!(kind_of("noext").seti, "\u{e64e}");
        assert_eq!(kind_of("x.rs").md, "\u{f1617}");
    }
}
