//! revisor — a fast terminal Git client for workspaces with many repositories.

mod app;
mod dock;
mod editor;
mod explore;
mod fonts;
mod forge;
mod pulls;
mod git;
mod mcp;
mod graph;
mod review;
mod icons;
mod syntax;
mod sessions;
mod term;
mod theme;
mod tree;
mod ui;
mod update;
mod widgets;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
use ratatui::crossterm::execute;
use std::io::{Write, stdout};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const USAGE: &str = "revisor — Git for multi-repository workspaces

USAGE:
    revisor [PATH | FILE.code-workspace]... [--depth N] [--theme NAME]
    revisor themes                    List available color themes
    revisor theme-install FILE.toml   Install a theme into ~/.config/revisor/themes
    revisor theme-export NAME         Print a theme as TOML (a starting point for your own)
    revisor update [--check]          Update to the latest release (--check: only report)

Each PATH is a repository or a folder scanned for repositories (default: the
current directory). VSCode .code-workspace files are supported.

OPTIONS:
    --depth N      Folder scan depth (default 3)
    --theme NAME   Color theme for this session
    --icons NAME   File icons: seti, material, codicons, dots, none
    --no-icons     Same as --icons none
    -h, --help     Show this help
    -V, --version  Show version
";

fn main() -> Result<()> {
    // Resolved now: once a self-update replaces the file, /proc/self/exe reads "… (deleted)".
    let exe = update::exe_path().ok();
    update::remove_old_binary();
    let mut args = std::env::args().skip(1).peekable();
    let mut paths: Vec<PathBuf> = vec![];
    let mut depth = 3usize;
    let mut theme_arg: Option<String> = None;
    let mut icons_arg: Option<String> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("revisor {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--depth" => depth = args.next().and_then(|d| d.parse().ok()).unwrap_or(depth),
            "--theme" => theme_arg = args.next(),
            "--no-icons" => icons_arg = Some("none".into()),
            "--icons" => icons_arg = args.next(),
            "themes" if paths.is_empty() => {
                let cur = theme::load_config_theme().unwrap_or_else(|| theme::BUILTIN[0].0.into());
                for (n, builtin) in theme::list() {
                    println!("{} {n}{}", if n == cur { "*" } else { " " }, if builtin { "" } else { "  (user)" });
                }
                println!("\nUser themes folder: {}", theme::themes_dir().display());
                return Ok(());
            }
            "theme-install" if paths.is_empty() => {
                let Some(f) = args.next() else {
                    eprintln!("usage: revisor theme-install FILE.toml");
                    std::process::exit(2);
                };
                match theme::install(&PathBuf::from(&f)) {
                    Ok(n) => println!("Installed theme '{n}'. Select it with 'T' inside revisor or `revisor --theme {n}`."),
                    Err(e) => {
                        eprintln!("error: {e}");
                        std::process::exit(1);
                    }
                }
                return Ok(());
            }
            "mcp" if paths.is_empty() => std::process::exit(mcp::serve_stdio()),
            "update" if paths.is_empty() => {
                let check_only = args.next().as_deref() == Some("--check");
                std::process::exit(cli_update(check_only));
            }
            "theme-export" if paths.is_empty() => {
                let n = args.next().unwrap_or_else(theme::current_name);
                match theme::export(&n) {
                    Some(s) => print!("{s}"),
                    None => {
                        eprintln!("error: unknown theme '{n}'");
                        std::process::exit(1);
                    }
                }
                return Ok(());
            }
            _ => paths.push(PathBuf::from(a)),
        }
    }

    // Theme
    let wanted = theme_arg.clone().or_else(theme::load_config_theme);
    if let Some(t) = wanted {
        if !theme::set(&t) {
            eprintln!("warning: unknown theme '{t}', using default (see `revisor themes`)");
            std::thread::sleep(Duration::from_millis(800));
        }
    }

    // File icon set: config (`icons = "material"`, or a legacy bool), then the CLI.
    match theme::config_get("icons") {
        Some(toml::Value::String(s)) => {
            icons::set_style(&s);
        }
        Some(toml::Value::Boolean(false)) => {
            icons::set_style("none");
        }
        // Nerd Font glyphs show as "?" with other fonts, and a terminal program
        // cannot tell the font: start with icons any font has (`I` picks others).
        _ => {
            icons::set_style("dots");
        }
    }
    if let Some(name) = icons_arg {
        if !icons::set_style(&name) {
            anyhow::bail!("unknown icon set '{name}' (choose from: {})", icons::STYLES.join(", "));
        }
    }

    // Workspace discovery
    let cwd = std::env::current_dir()?;
    if paths.is_empty() {
        paths.push(cwd.clone());
    }
    // Resolved like the repositories' paths, or `revisor dir/` would take the
    // repository in `dir` for one outside the workspace.
    let root = git::canonical(paths.first().unwrap_or(&cwd));
    let mut repos = vec![];
    for p in &paths {
        let folders = if p.extension().map(|e| e == "code-workspace").unwrap_or(false) {
            git::read_code_workspace(p)?
        } else {
            vec![p.clone()]
        };
        for f in folders {
            let before = repos.len();
            git::discover(&f, depth, &mut repos);
            if repos.len() == before {
                // Inside a repository but not at its root?
                if let Ok(top) = git::run(&f, &["rev-parse", "--show-toplevel"]) {
                    let top = git::canonical(&PathBuf::from(top.trim()));
                    if !top.as_os_str().is_empty() && !repos.contains(&top) {
                        repos.push(top);
                    }
                }
            }
        }
    }

    // The agent's MCP server finds this revisor through its terminals' environment.
    let bridge = mcp::listen();
    if let Some((_, b)) = &bridge {
        // SAFETY: no other thread runs yet.
        unsafe { std::env::set_var("REVISOR_BRIDGE", b) };
    }
    syntax::warm_up();
    let mut app = app::App::new(repos, root);
    if let Some((listener, b)) = &bridge {
        mcp::serve(listener.try_clone()?, b, app.sender());
    }
    let mut terminal = setup_terminal();
    let res = run(&mut terminal, &mut app);
    if let Some((_, b)) = &bridge {
        mcp::unlisten(b);
    }
    restore_terminal();
    if app.restart && res.is_ok() {
        if let Some(exe) = exe {
            restart(&exe);
        }
    }
    res
}

/// Replace this process with the (just updated) binary, same arguments.
fn restart(exe: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(exe).args(std::env::args_os().skip(1)).exec();
        eprintln!("revisor: could not restart {}: {err}", exe.display());
    }
    // No exec on Windows: run the new binary as a child and pass on its exit code.
    #[cfg(not(unix))]
    match std::process::Command::new(exe).args(std::env::args_os().skip(1)).status() {
        Ok(s) => std::process::exit(s.code().unwrap_or(0)),
        Err(e) => eprintln!("revisor: could not restart {}: {e}", exe.display()),
    }
}

/// `revisor update [--check]`
fn cli_update(check_only: bool) -> i32 {
    let cur = update::current_version();
    println!("revisor {cur}: checking https://github.com/{} for updates…", update::REPO);
    match update::check_latest() {
        Ok(None) => {
            println!("Up to date.");
            0
        }
        Ok(Some(r)) if check_only => {
            println!("revisor {} is available: {}\nRun `revisor update` to install it.", r.version, r.url);
            0
        }
        Ok(Some(r)) => {
            println!("Installing revisor {}…", r.version);
            match update::install(&r) {
                Ok(p) => {
                    println!("Updated {} to {}.", p.display(), r.version);
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn setup_terminal() -> DefaultTerminal {
    let t = ratatui::init();
    let mut out = stdout();
    let _ = execute!(out, EnableMouseCapture, EnableBracketedPaste);
    if ratatui::crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false) {
        let _ = execute!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES));
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev(info);
    }));
    t
}

fn restore_terminal() {
    let mut out = stdout();
    let _ = execute!(out, PopKeyboardEnhancementFlags, DisableBracketedPaste, DisableMouseCapture);
    ratatui::restore();
}

fn run(terminal: &mut DefaultTerminal, app: &mut app::App) -> Result<()> {
    let mut last_tick = Instant::now();
    loop {
        if app.dirty {
            app.dirty = false;
            terminal.draw(|f| ui::draw(f, app))?;
        }
        if event::poll(Duration::from_millis(25))? {
            loop {
                app.on_event(event::read()?);
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        app.drain();
        if last_tick.elapsed() >= Duration::from_millis(100) {
            last_tick = Instant::now();
            app.tick();
        }
        if let Some(fg) = app.foreground.take() {
            run_foreground(terminal, app, fg)?;
        }
        if app.should_quit {
            return Ok(());
        }
    }
}

/// Suspend the TUI, run an interactive program (shell, editor, `git rebase -i`), resume.
fn run_foreground(terminal: &mut DefaultTerminal, app: &mut app::App, fg: app::Foreground) -> Result<()> {
    restore_terminal();
    // Through the shell, so that `editor = "code --wait"` works.
    #[cfg(unix)]
    let status = std::process::Command::new("sh").arg("-c").arg(format!("{} \"$@\"", fg.program)).arg("sh").args(&fg.args).current_dir(&fg.dir).status();
    #[cfg(not(unix))]
    let status = std::process::Command::new("cmd").arg("/C").arg(&fg.program).args(&fg.args).current_dir(&fg.dir).status();
    if fg.pause || status.as_ref().map(|s| !s.success()).unwrap_or(true) {
        if let Err(e) = &status {
            eprintln!("revisor: failed to run {}: {e}", fg.program);
        }
        print!("\n[revisor] Press Enter to return…");
        let _ = stdout().flush();
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
    }
    *terminal = setup_terminal();
    terminal.clear()?;
    if let Some(name) = app.reload_theme_after_fg.take() {
        if !theme::set(&name) {
            app.toast(format!("Theme '{name}' has errors; check the file"), true);
        } else {
            theme::save_config_theme(&name);
        }
    }
    let _ = fg.repo;
    app.refresh_all();
    app.dirty = true;
    Ok(())
}

/// Copy to the system clipboard via OSC 52 (works over SSH and in most terminals),
/// plus wl-copy / xclip when available.
pub fn copy_to_clipboard(text: &str) {
    let b64 = base64(text.as_bytes());
    let seq = if std::env::var_os("TMUX").is_some() { format!("\x1bPtmux;\x1b\x1b]52;c;{b64}\x07\x1b\\") } else { format!("\x1b]52;c;{b64}\x07") };
    let mut out = stdout();
    let _ = out.write_all(seq.as_bytes());
    let _ = out.flush();
    #[cfg(windows)]
    win_clipboard(text);
    #[cfg(windows)]
    let tools: &[(&str, &[&str])] = &[];
    #[cfg(not(windows))]
    let tools: &[(&str, &[&str])] = if std::env::var_os("WAYLAND_DISPLAY").is_some() { &[("wl-copy", &[])] } else { &[("xclip", &["-selection", "clipboard"]), ("xsel", &["-b", "-i"])] };
    for (cmd, args) in tools {
        if let Ok(mut child) = std::process::Command::new(cmd).args(*args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
            if let Some(mut i) = child.stdin.take() {
                let _ = i.write_all(text.as_bytes());
            }
            std::thread::spawn(move || child.wait());
            break;
        }
    }
}

/// Put `text` on the Windows clipboard (terminals without OSC 52, like conhost).
#[cfg(windows)]
fn win_clipboard(text: &str) {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let bytes = wide.len() * 2;
    // SAFETY: standard clipboard sequence; the memory goes to the clipboard on success.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return;
        }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if !h.is_null() {
            let p = GlobalLock(h) as *mut u16;
            if p.is_null() {
                GlobalFree(h);
            } else {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                GlobalUnlock(h);
                if SetClipboardData(CF_UNICODETEXT as u32, h as _).is_null() {
                    GlobalFree(h);
                }
            }
        }
        CloseClipboard();
    }
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}
