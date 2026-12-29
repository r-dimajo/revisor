//! Rendering. Everything is painted straight into the buffer so that every
//! clickable thing can register a precise hit rectangle for the mouse.

use crate::app::{App, Areas, COL_NAMES, DRow, DiffKind, Editing, Hit, Mode, OutBtn, OutKind, Pane, ScmBtn, ScmRow, StateBtn, Tool, UNCOMMITTED};
use crate::git::{Group, NodeKind, RefKind, RepoState};
use crate::graph;
use crate::icons;
use crate::syntax::Tok;
use crate::theme::{self, Theme, bold, fg};
use crate::widgets::{Dialog, Field};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

// ---------------------------------------------------------------------------
// Painting helpers
// ---------------------------------------------------------------------------

/// Write `s` at (x, y) clipped to `maxw` columns. Returns the width written.
fn put(buf: &mut Buffer, x: u16, y: u16, maxw: u16, s: &str, style: Style) -> u16 {
    if maxw == 0 || y >= buf.area.bottom() || x >= buf.area.right() {
        return 0;
    }
    let (ex, _) = buf.set_stringn(x, y, s, maxw as usize, style);
    ex.saturating_sub(x)
}

// Sideways scrolling of the lists. A list scrolled by n columns is painted again
// on a canvas n columns wider, and the part in view is copied to the screen: what
// is aligned to the right stays there, the rest moves (see `draw_sideways`).
thread_local! {
    /// The part of the view being painted that scrolls sideways.
    static LIST: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
    /// Texts that did not fit: position and columns missing.
    static CUTS: std::cell::RefCell<Vec<(u16, u16, u16)>> = const { std::cell::RefCell::new(vec![]) };
    /// Columns the canvas has more than the view (0: painting the screen).
    static WIDER: std::cell::Cell<u16> = const { std::cell::Cell::new(0) };
}

/// Widest sideways offset of a list.
const MAX_SIDE: u16 = 2000;

fn cut(x: u16, y: u16, missing: usize) {
    CUTS.with(|c| c.borrow_mut().push((x, y, missing.min(MAX_SIDE as usize) as u16)));
}

/// Like `put` but ends with an ellipsis when the text does not fit; scrolling the
/// list sideways shows the rest.
fn put_trunc(buf: &mut Buffer, x: u16, y: u16, maxw: u16, s: &str, style: Style) -> u16 {
    if maxw > 0 && s.width() > maxw as usize {
        cut(x, y, s.width() - maxw as usize);
    }
    put_fixed(buf, x, y, maxw, s, style)
}

/// Like `put_trunc`, in a column whose width does not depend on the view's.
fn put_fixed(buf: &mut Buffer, x: u16, y: u16, maxw: u16, s: &str, style: Style) -> u16 {
    if maxw == 0 {
        return 0;
    }
    if s.width() as u16 <= maxw {
        return put(buf, x, y, maxw, s, style);
    }
    let w = put(buf, x, y, maxw - 1, s, style);
    put(buf, x + w, y, 1, "…", style);
    w + 1
}

fn fill(buf: &mut Buffer, r: Rect, style: Style) {
    let r = r.intersection(buf.area);
    for y in r.top()..r.bottom() {
        for x in r.left()..r.right() {
            if let Some(c) = buf.cell_mut(Position { x, y }) {
                c.set_symbol(" ");
                c.set_style(style);
            }
        }
    }
}

fn bg(buf: &mut Buffer, r: Rect, c: Color) {
    buf.set_style(r.intersection(buf.area), Style::new().bg(c));
}

fn hovered(app: &App, r: Rect) -> bool {
    app.hover.map(|(x, y)| r.contains(Position { x, y })).unwrap_or(false)
}

fn row(r: Rect, y: u16) -> Rect {
    Rect { x: r.x, y, width: r.width, height: 1 }
}

/// Rounded box with a title. Returns the inner area.
fn frame_box(buf: &mut Buffer, r: Rect, title: &str, right: &str, focused: bool, th: &Theme) -> Rect {
    if r.width < 2 || r.height < 2 {
        return Rect::default();
    }
    let bc = if focused { th.accent } else { th.border };
    let st = fg(bc);
    let (x0, x1, y0, y1) = (r.x, r.right() - 1, r.y, r.bottom() - 1);
    for x in x0..=x1 {
        put(buf, x, y0, 1, "─", st);
        put(buf, x, y1, 1, "─", st);
    }
    for y in y0..=y1 {
        put(buf, x0, y, 1, "│", st);
        put(buf, x1, y, 1, "│", st);
    }
    put(buf, x0, y0, 1, "╭", st);
    put(buf, x1, y0, 1, "╮", st);
    put(buf, x0, y1, 1, "╰", st);
    put(buf, x1, y1, 1, "╯", st);
    let tstyle = if focused { bold(th.accent) } else { bold(th.dim) };
    if title.is_empty() {
        return Rect { x: r.x + 1, y: r.y + 1, width: r.width - 2, height: r.height - 2 };
    }
    let w = put_trunc(buf, x0 + 2, y0, r.width.saturating_sub(4), &format!(" {title} "), tstyle);
    if !right.is_empty() {
        let rw = right.width() as u16 + 2;
        if x0 + 2 + w + rw + 2 < x1 {
            put(buf, x1 - rw - 1, y0, rw, &format!(" {right} "), fg(th.dim));
        }
    }
    Rect { x: r.x + 1, y: r.y + 1, width: r.width - 2, height: r.height - 2 }
}

/// A pane frame whose title starts with an htop-style section number badge.
/// Title details of a view, after its group's tabs: `suffix` on the left,
/// `right` before the close button. Returns the inner area.
fn pane_box(app: &mut App, buf: &mut Buffer, r: Rect, suffix: &str, right: &str, th: &Theme) -> Rect {
    let inner = Rect { x: r.x + 1, y: r.y + 1, width: r.width.saturating_sub(2), height: r.height.saturating_sub(2) };
    let x = app.tabs_end;
    let end = r.right().saturating_sub(9);
    let mut rx = end;
    if !right.is_empty() {
        let rw = right.width() as u16 + 2;
        if x + rw + 4 < end {
            rx = end - rw;
            put(buf, rx, r.y, rw, &format!(" {right} "), fg(th.dim));
        }
    }
    if !suffix.is_empty() {
        put_trunc(buf, x, r.y, rx.saturating_sub(x + 1), &format!("{suffix} "), fg(th.dim));
    }
    inner
}

/// A collapsed group: a framed line with its tabs (in a column of views), or a
/// framed narrow column with their names written downwards (in a row). The
/// whole strip lights up under the mouse; a click opens it.
fn draw_collapsed(app: &mut App, buf: &mut Buffer, r: Rect, g: &crate::dock::Group, dir: crate::dock::Dir, th: &Theme) {
    if r.width < 3 || r.height < 3 {
        return;
    }
    let hot = hovered(app, r);
    let focused = g.tabs.contains(&app.focus);
    let inner = frame_box(buf, r, "", "", focused || hot, th);
    if hot {
        fill(buf, inner, Style::new().bg(th.hover).fg(th.fg));
    }
    // The whole strip opens the group on its active view; a name opens that one.
    app.hits.push((r, Hit::Expand(g.id, None)));
    let name_st = |app: &App, tr: Rect| {
        if hovered(app, tr) { Style::new().fg(th.accent).add_modifier(Modifier::BOLD) } else if hot { Style::new().fg(th.fg).add_modifier(Modifier::BOLD) } else { fg(th.dim) }
    };
    if dir == crate::dock::Dir::Col {
        let y = inner.y;
        let mut x = inner.x;
        x += put(buf, x, y, 2, "▸ ", fg(if hot { th.accent } else { th.dim }));
        for (k, v) in g.tabs.iter().enumerate() {
            if k > 0 {
                x += put(buf, x, y, 1, "│", fg(th.border));
            }
            let room = inner.right().saturating_sub(x + 3);
            if room < 6 {
                break;
            }
            let name = format!(" {} ", v.title());
            let w = (name.width() as u16).min(room);
            let tr = Rect { x, y, width: w, height: 1 };
            let st = name_st(app, tr);
            put(buf, x, y, w, &name, st);
            app.hits.push((tr, Hit::Expand(g.id, Some(*v))));
            x += w;
        }
        put(buf, inner.right().saturating_sub(2), y, 1, "▢", fg(if hot { th.accent } else { th.dim }));
    } else {
        let x = inner.x;
        let mut y = inner.y;
        put(buf, x, y, 1, "▸", fg(if hot { th.accent } else { th.dim }));
        y += 2;
        for (k, v) in g.tabs.iter().enumerate() {
            if k > 0 && y < inner.bottom() {
                put(buf, x, y, 1, "─", fg(th.border));
                y += 2;
            }
            if y >= inner.bottom() {
                break;
            }
            // Its name, downwards.
            let text: Vec<String> = v.title().chars().map(|c| c.to_string()).collect();
            let n = (text.len() as u16).min(inner.bottom().saturating_sub(y));
            let tr = Rect { x: r.x, y, width: r.width, height: n };
            let st = name_st(app, tr);
            for (k, ch) in text.iter().take(n as usize).enumerate() {
                put(buf, x, y + k as u16, 1, ch, st);
            }
            app.hits.push((tr, Hit::Expand(g.id, Some(*v))));
            y += n + 1;
        }
    }
}

/// A tab's badge: changed files for a tab with Source Control, open requests
/// for one with Pull Requests (of the active repository).
fn tab_badge(app: &App, k: usize) -> Option<usize> {
    let dock = if k == app.tab { Some(&app.dock) } else { app.tabs.get(k).and_then(|t| t.dock.as_ref()) }?;
    let r = app.repo()?;
    if dock.has(Pane::Scm) {
        let n = r.status.as_ref().map(|s| s.staged.len() + s.unstaged.len() + s.conflicts.len()).unwrap_or(0);
        return (n > 0).then_some(n);
    }
    if dock.has(Pane::Pulls) {
        let n = app.pulls.get(&r.id).map(|p| p.list.len()).unwrap_or(0);
        return (n > 0).then_some(n);
    }
    None
}

/// The tabs (Alt+1-9), a + for a new one, and Settings at the end.
fn draw_tabbar(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) {
    if r.area() == 0 {
        return;
    }
    let vertical = r.height > 1;
    fill(buf, r, Style::new().bg(th.popup_bg).fg(th.fg));
    let drawer = " ⚙ Settings ";
    let upd = app.update.as_ref().map(|u| format!(" ⬆ {} ", u.version)).unwrap_or_default();
    let uw = upd.width() as u16;
    let dw = drawer.width() as u16 + if vertical { 0 } else { uw + 1 };
    let mut x = r.x;
    let mut y = r.y;
    for k in 0..app.tabs.len() {
        let name = app.tabs[k].name.clone();
        let badge = tab_badge(app, k).map(|n| format!(" ●{n}")).unwrap_or_default();
        let label = format!(" {} {name}{badge} ", k + 1);
        let w = if vertical { r.width } else { (label.width() as u16).min(r.right().saturating_sub(x + dw + 4)) };
        if w < 4 || (vertical && y >= r.bottom().saturating_sub(3)) {
            break;
        }
        let tr = Rect { x, y, width: w, height: 1 };
        let on = k == app.tab;
        let st = if on {
            Style::new().fg(th.on_accent).bg(th.accent).add_modifier(Modifier::BOLD)
        } else if hovered(app, tr) {
            Style::new().fg(th.fg).bg(th.hover)
        } else {
            Style::new().fg(th.dim).bg(th.popup_bg)
        };
        fill(buf, tr, st);
        put_trunc(buf, x, y, w, &label, st);
        if !badge.is_empty() && !on {
            let bx = x + (format!(" {} {name}", k + 1).width() as u16) + 1;
            put_trunc(buf, bx, y, (x + w).saturating_sub(bx), &badge[1..], Style::new().fg(th.accent).bg(st.bg.unwrap_or(th.popup_bg)));
        }
        app.hits.push((tr, Hit::LTab(k)));
        if vertical {
            y += 1;
        } else {
            x += w;
            x += put(buf, x, y, 1, "│", fg(th.border));
        }
    }
    let plus = " + ";
    let pr = if vertical { Rect { x: r.x, y, width: r.width, height: 1 } } else { Rect { x, y, width: 3, height: 1 } };
    let pst = if hovered(app, pr) { Style::new().fg(th.fg).bg(th.hover) } else { fg(th.dim) };
    put_trunc(buf, pr.x, pr.y, pr.width, if vertical { " + New tab" } else { plus }, pst);
    app.hits.push((pr, Hit::LTabNew));
    let dr = if vertical { Rect { x: r.x, y: r.bottom() - 1, width: r.width, height: 1 } } else { Rect { x: r.right().saturating_sub(dw), y: r.y, width: dw, height: 1 } };
    let dst = if app.settings.is_some() {
        Style::new().fg(th.on_accent).bg(th.accent)
    } else if hovered(app, dr) {
        Style::new().fg(th.fg).bg(th.hover)
    } else {
        Style::new().fg(th.dim).bg(th.sel_dim)
    };
    fill(buf, dr, dst);
    put_trunc(buf, dr.x, dr.y, dr.width, drawer, dst);
    app.hits.push((dr, Hit::Theme));
    // A new release: always in sight, until it is installed.
    if uw > 0 {
        let ur = if vertical { Rect { x: r.x, y: r.bottom().saturating_sub(2), width: r.width, height: 1 } } else { Rect { x: dr.x.saturating_sub(uw + 1), y: r.y, width: uw, height: 1 } };
        let ust = if hovered(app, ur) { Style::new().fg(th.on_accent).bg(th.green) } else { Style::new().fg(th.green).bg(th.sel_dim).add_modifier(Modifier::BOLD) };
        fill(buf, ur, ust);
        put_trunc(buf, ur.x, ur.y, ur.width, &upd, ust);
        app.hits.push((ur, Hit::Update));
    }
}

/// Frame of a group with its tabs on the top border ("1 REPOSITORIES", or
/// several "4 CHANGES  5 OUTPUT  8 TERMINAL") and a × that closes the active view.
fn group_frame(app: &mut App, buf: &mut Buffer, r: Rect, tabs: &[Pane], active: Pane, th: &Theme) -> Rect {
    let focused = tabs.contains(&app.focus) && app.focus == active;
    let inner = frame_box(buf, r, "", "", focused, th);
    let y = r.y;
    let mut x = r.x + 2;
    let errs = app.out.unseen_errors;
    // Labels shrink when the tabs do not fit: full titles, short names, numbers only.
    let label = |v: Pane, level: u8| -> String {
        let base = match level {
            0 => v.title().to_string(),
            1 => v.short().to_uppercase(),
            _ => v.short().chars().take(3).collect::<String>().to_uppercase(),
        };
        if v == Pane::Output && errs > 0 && level < 2 { format!("{base} ✗{errs}") } else { base }
    };
    let room = r.width.saturating_sub(10);
    let width_at = |level: u8| -> u16 { tabs.iter().map(|v| label(*v, level).width() as u16 + 3).sum() };
    let level = (0..3).find(|l| width_at(*l) <= room || *l == 2).unwrap_or(2);
    for v in tabs {
        let v = *v;
        let is_active = v == active;
        if x + 4 > r.right().saturating_sub(4) {
            break;
        }
        let sx = x;
        let l = label(v, if is_active && level == 2 { 1 } else { level });
        if !l.is_empty() {
            let w = l.width() as u16 + 2;
            let tr = Rect { x, y, width: w, height: 1 };
            let dragging_this = app.tab_drag.is_some_and(|(d, _, _, moved)| d == v && moved);
            let st = if dragging_this {
                Style::new().fg(th.on_accent).bg(th.accent)
            } else if is_active {
                let st = Style::new().fg(if focused { th.accent } else { th.fg }).add_modifier(Modifier::BOLD);
                if tabs.len() > 1 { st.add_modifier(Modifier::UNDERLINED) } else { st }
            } else if v == Pane::Output && errs > 0 {
                bold(th.red)
            } else if hovered(app, tr) {
                Style::new().fg(th.fg).bg(th.hover)
            } else {
                fg(th.dim)
            };
            x += put(buf, x, y, w.min(r.right().saturating_sub(x + 4)), &format!(" {l} "), st);
        }
        app.hits.push((Rect { x: sx, y, width: x - sx, height: 1 }, Hit::Tab(v)));
        if v != *tabs.last().unwrap_or(&v) {
            x += put(buf, x, y, 1, "─", fg(if focused { th.accent } else { th.border }));
        }
    }
    app.tabs_end = x;
    // × closes the active view (its number brings it back); _ folds the group.
    if r.width > 24 && app.maximized.is_none() {
        let cx = r.right().saturating_sub(4);
        let close = Rect { x: cx, y, width: 3, height: 1 };
        let st = if hovered(app, close) { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { fg(th.dim) };
        put(buf, cx, y, 3, " × ", st);
        app.hits.push((close, Hit::CloseView(active)));
        if let Some(gid) = app.dock.group_of(active).map(|g| g.id) {
            let fold = Rect { x: cx - 3, y, width: 3, height: 1 };
            let st = if hovered(app, fold) { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { fg(th.dim) };
            put(buf, fold.x, y, 3, " _ ", st);
            app.hits.push((fold, Hit::Collapse(gid)));
        }
    }
    inner
}

/// A clickable text button. Returns its width.
fn button(app: &mut App, buf: &mut Buffer, x: u16, y: u16, maxw: u16, label: &str, hit: Hit, th: &Theme) -> u16 {
    let w = (label.width() as u16 + 2).min(maxw);
    if w == 0 {
        return 0;
    }
    let r = Rect { x, y, width: w, height: 1 };
    let hov = hovered(app, r);
    let st = if hov { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { fg(th.dim) };
    fill(buf, r, st);
    put(buf, x + 1, y, w.saturating_sub(2), label, st);
    app.hits.push((r, hit));
    w
}

thread_local! {
    /// Scrollbars drawn this frame: (bar column, total, visible, offset).
    static BARS: std::cell::RefCell<Vec<crate::app::Bar>> = const { std::cell::RefCell::new(vec![]) };
}

fn scrollbar(buf: &mut Buffer, r: Rect, total: usize, offset: usize, th: &Theme) {
    let h = r.height as usize;
    if total <= h || h == 0 {
        return;
    }
    let bar = Rect { x: r.right() - 1, width: 1, ..r };
    BARS.with(|b| b.borrow_mut().push(crate::app::Bar { rect: bar, total, visible: h, offset: offset.min(total - h) }));
    let thumb = (h * h / total).max(1);
    let max_off = total - h;
    let pos = (offset.min(max_off) * (h - thumb)) / max_off.max(1);
    let x = r.right() - 1;
    for i in 0..h {
        let c = if i >= pos && i < pos + thumb { "▐" } else { " " };
        put(buf, x, r.y + i as u16, 1, c, fg(th.faint));
    }
}

fn fmt_date(t: i64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(t, 0) {
        chrono::LocalResult::Single(d) => d.format("%d %b %Y %H:%M").to_string(),
        _ => String::new(),
    }
}

fn fmt_date_long(t: i64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(t, 0) {
        chrono::LocalResult::Single(d) => d.format("%a %d %b %Y %H:%M:%S").to_string(),
        _ => String::new(),
    }
}

fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut out = vec![];
    for para in s.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            if !line.is_empty() && line.width() + 1 + word.width() > w {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            while line.width() > w && w > 0 {
                let cut: String = line.chars().take(w).collect();
                let rest: String = line.chars().skip(w).collect();
                out.push(cut);
                line = rest;
            }
        }
        out.push(line);
    }
    out
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

fn compute_areas(app: &mut App, area: Rect) -> Areas {
    let mut a = Areas::default();
    let mut main = Rect { height: area.height.saturating_sub(1), ..area };
    // The tab bar: a row on top or at the bottom, or a column on the left.
    match crate::app::tabs_position() {
        "left" => {
            let w = (app.tabs.iter().map(|t| t.name.width()).max().unwrap_or(8) as u16 + 9).clamp(14, 26).min(main.width / 4);
            a.tabbar = Rect { width: w, ..main };
            main = Rect { x: main.x + w, width: main.width - w, ..main };
        }
        "bottom" => {
            a.tabbar = Rect { y: main.bottom().saturating_sub(1), height: 1, ..main };
            main.height = main.height.saturating_sub(1);
        }
        _ => {
            a.tabbar = Rect { height: 1, ..main };
            main = Rect { y: main.y + 1, height: main.height.saturating_sub(1), ..main };
        }
    }
    a.main = main;
    a.status = Rect { y: area.bottom().saturating_sub(1), height: 1, ..area };
    app.placed = match app.maximized.and_then(|m| app.dock.group_of(m).map(|g| g.id)) {
        // Zoom: the focused view's group fills the screen.
        Some(g) => crate::dock::Placed { groups: vec![(g, main)], borders: vec![], collapsed: vec![] },
        None => app.dock.place(main),
    };
    for (gid, r) in app.placed.groups.clone() {
        if let Some(g) = app.dock.group(gid) {
            let v = g.view();
            a.views[v.index()] = r;
        }
    }
    a.repos = a.of(Pane::Repos);
    a.scm = a.of(Pane::Scm);
    a.graph = a.of(Pane::Graph);
    a.diff = a.of(Pane::Changes);
    a
}

/// The most useful keys of the focused view, on its bottom border.
fn pane_keys(app: &App) -> Vec<(&'static str, &'static str)> {
    match app.focus {
        Pane::Repos => vec![("[ ]", "repo"), ("f", "fetch"), ("p", "pull"), ("P", "push"), ("S", "sync")],
        Pane::Scm => vec![("Space", "stage"), ("Ctrl+Enter", "commit"), ("i", "message"), ("d", "discard"), ("Enter", "open")],
        Pane::Graph => vec![("Enter", "details"), ("o", "checkout"), ("b", "branch"), ("t", "tag"), ("/", "find")],
        Pane::Changes if app.show_editor() && app.editor.as_ref().is_some_and(|e| !e.readonly()) => {
            vec![("Ctrl+S", "save"), ("Alt+N", "next change"), ("Alt+S", "stage"), ("Alt+R", "revert"), ("Ctrl+F", "find"), ("Ctrl+W", "close")]
        }
        Pane::Changes if app.show_editor() => vec![("e", "edit"), ("Alt+N", "next change"), ("Alt+X", "patch"), ("Ctrl+F", "find"), ("Ctrl+W", "close")],
        Pane::Changes => vec![("e", "edit"), ("{ }", "hunk"), ("Alt+X", "file view")],
        Pane::Pulls => vec![("Enter", "open"), ("c", "comment"), ("a", "reply"), ("x", "resolve"), ("m", "approve"), ("Esc", "back")],
        Pane::Explorer => vec![("Enter", "open"), ("w", "scope"), ("/", "search"), ("right-click", "new, rename…")],
        Pane::Search => vec![("Alt+C", "case"), ("Alt+W", "word"), ("Alt+R", "regex"), ("Tab", "files to include")],
        Pane::Terminal => vec![("Alt+N", "new shell"), ("Alt+W", "close"), ("Alt+, Alt+.", "switch"), ("Alt+arrows", "leave")],
        Pane::Agents => vec![("Ctrl+click", "open file:line"), ("Alt+A", "comment lines for it"), ("Alt+arrows", "leave")],
        Pane::Output => vec![("y", "copy"), ("m", "menu")],
    }
}

fn draw_pane_keys(app: &App, buf: &mut Buffer, th: &Theme) {
    if app.mode != Mode::Normal || app.editing == Editing::Compose {
        return;
    }
    let r = app.areas.views[app.focus.index()];
    if r.height < 4 || r.width < 20 {
        return;
    }
    let y = r.bottom() - 1;
    let room = r.width.saturating_sub(4);
    let mut used = 0u16;
    let mut parts: Vec<(&str, &str)> = vec![];
    for (k, l) in pane_keys(app) {
        let w = (k.width() + l.width() + 4) as u16;
        if used + w > room {
            break;
        }
        used += w;
        parts.push((k, l));
    }
    let mut x = r.x + 2;
    for (k, l) in parts {
        x += put(buf, x, y, k.width() as u16 + 1, &format!(" {k}"), fg(th.dim).add_modifier(Modifier::BOLD));
        x += put(buf, x, y, l.width() as u16 + 2, &format!(" {l} "), fg(th.faint));
        x += 1;
    }
}

/// Color the frame line characters in `r` (not text drawn over the frame).
fn tint_frame(buf: &mut Buffer, r: Rect, c: Color) {
    for y in r.top()..r.bottom() {
        for x in r.left()..r.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                if matches!(cell.symbol(), "─" | "│" | "╭" | "╮" | "╰" | "╯") {
                    cell.set_fg(c);
                }
            }
        }
    }
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let th = theme::t();
    let area = f.area();
    app.hits.clear();
    BARS.with(|b| b.borrow_mut().clear());
    let buf = f.buffer_mut();
    fill(buf, area, Style::new().bg(th.bg).fg(th.fg));
    let mut a = compute_areas(app, area);
    app.areas = a;
    let mut cursor: Option<(u16, u16)> = None;
    // Hit order (the last one pushed wins): whole groups, then the second frame
    // line of every border (so tabs and buttons drawn on it stay clickable), then
    // the groups' content, then the first frame line of every border.
    for (gid, r) in app.placed.groups.clone() {
        if let Some(g) = app.dock.group(gid) {
            app.hits.push((r, Hit::Pane(g.view())));
        }
    }
    for b in app.placed.borders.clone() {
        app.hits.push((b.rect2, Hit::Splitter(crate::app::Split::Dock(crate::dock::Border { grab: 1, ..b }))));
    }
    for (gid, r) in app.placed.groups.clone() {
        let Some(g) = app.dock.group(gid).cloned() else { continue };
        if let Some(&(_, dir)) = app.placed.collapsed.iter().find(|(c, _)| *c == gid) {
            draw_collapsed(app, buf, r, &g, dir, &th);
            continue;
        }
        if r.width < 4 || r.height < 2 {
            continue;
        }
        let v = g.view();
        group_frame(app, buf, r, &g.tabs, v, &th);
        let first_hit = app.hits.len();
        LIST.set(None);
        CUTS.with(|c| c.borrow_mut().clear());
        let c = draw_view(app, buf, r, &th, &mut a, v);
        if let Some(list) = LIST.take() {
            draw_sideways(app, buf, r, &th, &a, v, list, first_hit);
        }
        if app.focus == v {
            cursor = cursor.or(c);
        }
    }
    app.areas = a;
    // Borders between groups: drag them with the mouse.
    for b in app.placed.borders.clone() {
        app.hits.push((b.rect, Hit::Splitter(crate::app::Split::Dock(b))));
        let dragging = matches!(app.drag, Some(crate::app::Split::Dock(d)) if d.split == b.split && d.k == b.k);
        if dragging || app.hover.is_some_and(|(x, y)| b.rect.contains(Position { x, y }) || b.rect2.contains(Position { x, y }) && matches!(app.hit_at(x, y), Some(Hit::Splitter(_)))) {
            for r in [b.rect, b.rect2] {
                tint_frame(buf, r, th.accent);
            }
        }
    }
    draw_pane_keys(app, buf, &th);
    // A tab being dragged: show where it would land.
    if let (Some((v, _, _, true)), Some((to, r))) = (app.tab_drag, app.drop_target) {
        let tint = theme::blend(th.accent, th.bg, 0.75);
        for yy in r.top()..r.bottom() {
            for xx in r.left()..r.right() {
                if let Some(c) = buf.cell_mut((xx, yy)) {
                    c.set_bg(tint);
                }
            }
        }
        let what = match to {
            crate::dock::Drop::Tab(_) => "as a tab here",
            crate::dock::Drop::Side(..) => "beside",
            crate::dock::Drop::Edge(_) => "along the screen edge",
        };
        let label = format!(" {} {what} ", v.title());
        let lw = (label.width() as u16).min(r.width);
        put(buf, r.x + r.width.saturating_sub(lw) / 2, r.y + r.height / 2, lw, &label, Style::new().fg(th.on_accent).bg(th.accent).add_modifier(Modifier::BOLD));
    }
    draw_status(app, buf, a.status, &th);
    draw_tabbar(app, buf, a.tabbar, &th);
    app.bars = BARS.with(|b| std::mem::take(&mut *b.borrow_mut()));
    if app.help {
        draw_help(app, buf, area, &th);
    }
    if app.settings.is_some() {
        draw_settings(app, buf, area, &th);
    }
    if app.menu.is_some() {
        draw_menu(app, buf, area, &th);
    }
    if app.dialog.is_some() {
        cursor = draw_dialog(app, buf, area, &th);
    }
    if let Some((x, y)) = cursor {
        if app.menu.is_none() {
            f.set_cursor_position(Position { x, y });
        }
    }
}

fn draw_view(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, a: &mut Areas, v: Pane) -> Option<(u16, u16)> {
    match v {
        Pane::Repos => {
            draw_repos(app, buf, r, th);
            None
        }
        Pane::Scm => draw_scm(app, buf, r, th, a),
        Pane::Graph => draw_graph(app, buf, r, th, a),
        Pane::Changes => draw_diff(app, buf, r, th, a),
        Pane::Output => {
            let inner = Rect { x: r.x + 1, y: r.y + 1, width: r.width.saturating_sub(2), height: r.height.saturating_sub(2) };
            let te = app.tabs_end;
            draw_output(app, buf, r, inner, te, th);
            a.out_body = inner;
            None
        }
        Pane::Explorer => draw_explorer(app, buf, r, th),
        Pane::Search => draw_search(app, buf, r, th),
        Pane::Terminal | Pane::Agents => draw_sessions(app, buf, r, th, v),
        Pane::Pulls => {
            draw_pulls(app, buf, r, th);
            None
        }
    }
}

/// The columns missing in the rows of `list`, of what was just painted.
fn missing(list: Rect) -> u16 {
    CUTS.with(|c| std::mem::take(&mut *c.borrow_mut())).into_iter().filter(|(x, y, _)| list.contains(Position { x: *x, y: *y })).map(|c| c.2).max().unwrap_or(0)
}

/// View `v` was just painted in `r`: when its `list` is scrolled sideways, paint
/// it on a wider canvas and show that part instead.
#[allow(clippy::too_many_arguments)]
fn draw_sideways(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, a: &Areas, v: Pane, list: Rect, first_hit: usize) {
    let room = missing(list);
    let side = &mut app.side[v.index()];
    if room == 0 {
        // Everything fits: back to the start.
        *side = Default::default();
        return;
    }
    let off = side.off;
    if off == 0 {
        side.room = room;
        return;
    }
    let mut wide = Buffer::empty(Rect { width: r.width + off, ..r });
    let all = wide.area;
    fill(&mut wide, all, Style::new().bg(th.bg).fg(th.fg));
    let (areas, hover, bars) = (app.areas, app.hover, BARS.with(|b| b.borrow().len()));
    if let Some((x, y)) = hover.filter(|(x, y)| list.contains(Position { x: *x, y: *y })) {
        app.hover = Some((x + off, y));
    }
    let hits = app.hits.len();
    WIDER.set(off);
    draw_view(app, &mut wide, Rect { width: r.width + off, ..r }, th, &mut a.clone(), v);
    WIDER.set(0);
    LIST.set(None);
    (app.areas, app.hover) = (areas, hover);
    BARS.with(|b| b.borrow_mut().truncate(bars));
    app.side[v.index()].room = missing(Rect { width: list.width + off, ..list });
    for y in list.top()..list.bottom() {
        for x in list.left()..list.right() {
            if let (Some(to), Some(from)) = (buf.cell_mut((x, y)), wide.cell((x + off, y))) {
                *to = from.clone();
            }
        }
    }
    // The same for the clickable parts.
    let shown = Rect { x: list.x + off, ..list };
    let moved: Vec<(Rect, Hit)> = app.hits.drain(hits..).map(|(q, h)| (q.intersection(shown), h)).filter(|(q, _)| !q.is_empty()).map(|(q, h)| (Rect { x: q.x - off, ..q }, h)).collect();
    let mut k = 0;
    app.hits.retain(|(q, _)| {
        k += 1;
        k <= first_hit || !q.intersects(list)
    });
    app.hits.extend(moved);
}

// ---------------------------------------------------------------------------
// Repositories
// ---------------------------------------------------------------------------

fn draw_repos(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) {
    let focused = app.focus == Pane::Repos;
    let _ = focused;
    let inner = pane_box(app, buf, r, "", &format!("{}", app.repos.len()), th);
    if inner.height == 0 {
        return;
    }
    let h = inner.height as usize;
    let n = app.repos.len();
    let scroll = app.repos_scroll.min((n + 1).saturating_sub(h));
    app.repos_scroll = scroll;
    LIST.set(Some(inner));
    for (vi, i) in (scroll..n).enumerate() {
        if vi >= h {
            break;
        }
        let y = inner.y + vi as u16;
        let rr = row(inner, y);
        let active = i == app.active;
        let hov = hovered(app, rr);
        if active {
            bg(buf, rr, if focused { th.sel_bg } else { th.sel_dim });
        } else if hov {
            bg(buf, rr, th.hover);
        }
        let repo = &app.repos[i];
        let marker = if active { "▌" } else { " " };
        put(buf, rr.x, y, 1, marker, fg(th.accent));
        // Right side: busy spinner / branch / sync / changes
        let mut right: Vec<(String, Style)> = vec![];
        if !repo.busy.is_empty() {
            right.push((format!("{} {}", SPINNER[app.spinner % SPINNER.len()], repo.busy[0]), fg(th.accent)));
        } else {
            let dirty = repo.status.as_ref().map(|s| s.is_dirty()).unwrap_or(false);
            right.push((format!("⎇ {}{}", repo.branch_label(), if dirty { "*" } else { "" }), fg(th.dim)));
            if let Some(st) = &repo.status {
                let mut sync = String::new();
                if st.behind > 0 {
                    sync.push_str(&format!("{}↓", st.behind));
                }
                if st.ahead > 0 {
                    sync.push_str(&format!("{}{}↑", if sync.is_empty() { "" } else { " " }, st.ahead));
                }
                if !sync.is_empty() {
                    right.push((sync, fg(th.blue)));
                }
                if let Some(s) = st.state {
                    right.push((s.label().to_string(), bold(th.red)));
                }
                let c = st.change_count();
                if c > 0 {
                    right.push((format!(" {c} "), Style::new().fg(th.on_accent).bg(th.accent)));
                }
            }
            if repo.status_err.is_some() {
                right.push(("⚠".into(), fg(th.red)));
            }
        }
        let rw: u16 = right.iter().map(|(s, _)| s.width() as u16 + 1).sum();
        let name_w = inner.width.saturating_sub(2 + rw.min(inner.width / 2 + 4));
        let name_style = if active { bold(th.fg) } else { fg(th.fg) };
        put_trunc(buf, rr.x + 2, y, name_w, &repo.name, name_style);
        let mut x = rr.right().saturating_sub(rw);
        x = x.max(rr.x + 2 + name_w.min(repo.name.width() as u16) + 1);
        for (s, st) in right {
            let w = put_trunc(buf, x, y, rr.right().saturating_sub(x), &s, st);
            x += w + 1;
        }
        app.hits.push((rr, Hit::RepoRow(i)));
    }
    if n.saturating_sub(scroll) < h {
        let y = inner.y + (n - scroll) as u16;
        let rr = row(inner, y);
        let st = if hovered(app, rr) { Style::new().fg(th.fg).bg(th.hover) } else { fg(th.faint) };
        bg(buf, rr, if hovered(app, rr) { th.hover } else { th.bg });
        put(buf, rr.x + 2, y, rr.width.saturating_sub(2), "+ Add Repository…", st);
        app.hits.push((rr, Hit::AddRepo));
    }
}

// ---------------------------------------------------------------------------
// Source control
// ---------------------------------------------------------------------------

fn draw_scm(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, areas: &mut Areas) -> Option<(u16, u16)> {
    let focused = app.focus == Pane::Scm;
    let title = app.repo().map(|rp| format!("· {}", rp.name)).unwrap_or_default();
    let inner = pane_box(app, buf, r, &title, "", th);
    if inner.height < 4 || inner.width < 10 {
        return None;
    }
    let Some(repo) = app.repo() else {
        put(buf, inner.x + 1, inner.y, inner.width - 1, "No repository open.", fg(th.dim));
        return None;
    };
    let mut y = inner.y;
    let x = inner.x + 1;
    let w = inner.width.saturating_sub(2);
    let mut cursor = None;

    // Merge / rebase banner
    let state = repo.status.as_ref().and_then(|s| s.state);
    if let Some(stt) = state {
        let rr = Rect { x, y, width: w, height: 1 };
        bg(buf, rr, theme::blend(th.red, th.bg, 0.75));
        let mut cx = x + put(buf, x, y, w, &format!(" ⚠ {} ", stt.label()), bold(th.red));
        if stt == RepoState::Rebasing {
            cx += button(app, buf, cx, y, rr.right().saturating_sub(cx), "Continue", Hit::State(StateBtn::Continue), th);
            cx += button(app, buf, cx, y, rr.right().saturating_sub(cx), "Skip", Hit::State(StateBtn::Skip), th);
        } else if stt != RepoState::Merging {
            cx += button(app, buf, cx, y, rr.right().saturating_sub(cx), "Continue", Hit::State(StateBtn::Continue), th);
        }
        button(app, buf, cx, y, rr.right().saturating_sub(cx), "Abort", Hit::State(StateBtn::Abort), th);
        y += 1;
    }

    // Commit message box
    let repo = app.repo().unwrap();
    let editing = app.editing == Editing::Message && focused;
    let msg = &repo.scm.msg;
    let lines = msg.lines.len().clamp(1, 6) as u16;
    let boxr = Rect { x, y, width: w, height: lines + 2 };
    let border = if editing { th.accent } else { th.border };
    let input = frame_box(buf, boxr, "", "", editing, th);
    let _ = border;
    fill(buf, input, Style::new().bg(th.input_bg).fg(th.fg));
    let first = msg.row.saturating_sub(lines as usize - 1);
    if msg.is_empty() && !editing {
        let branch = repo.current_branch().map(|b| format!(" on '{b}'")).unwrap_or_default();
        put_trunc(buf, input.x + 1, input.y, input.width.saturating_sub(1), &format!("Message (Ctrl+Enter to commit{branch})"), fg(th.faint));
    } else {
        let cx = msg.cursor_x() as u16;
        let hs = if cx + 2 > input.width { cx + 2 - input.width } else { 0 };
        for (k, l) in msg.lines.iter().skip(first).take(lines as usize).enumerate() {
            let skip: String = skip_cols(l, hs as usize);
            put(buf, input.x + 1, input.y + k as u16, input.width.saturating_sub(1), &skip, fg(th.fg));
            if let Some(cols) = msg.selected_cols(first + k) {
                paint_selection(buf, input.x + 1, input.y + k as u16, input.width.saturating_sub(1), l, hs as usize, cols, th);
            }
        }
        if editing {
            cursor = Some((input.x + 1 + cx - hs, input.y + (msg.row - first) as u16));
        }
    }
    let msg_rect = Rect { x: input.x + 1, width: input.width.saturating_sub(1), ..input };
    areas.msg_box = msg_rect;
    // "✦ Generate" on the box's top border: the agent writes the message.
    if app.configured_agent().is_some() && boxr.width > 16 {
        let label = if app.commit_gen == Some(repo.id) { " ✦ Generating… " } else { " ✦ Generate " };
        let lw = label.width() as u16;
        let br = Rect { x: boxr.right().saturating_sub(lw + 1), y: boxr.y, width: lw, height: 1 };
        let st = if hovered(app, br) { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { fg(th.purple) };
        put(buf, br.x, br.y, lw, label, st);
        app.hits.push((boxr, Hit::MsgBox));
        app.hits.push((br, Hit::AskCommitMsg));
    } else {
        app.hits.push((boxr, Hit::MsgBox));
    }
    y += lines + 2;

    // Primary button + dropdown
    if y < inner.bottom() {
        let (label, _) = app.primary_button();
        let bw = w.saturating_sub(4);
        let br = Rect { x, y, width: bw, height: 1 };
        let dr = Rect { x: x + bw, y, width: w - bw, height: 1 };
        let hov_b = hovered(app, br);
        let hov_d = hovered(app, dr);
        let base = Style::new().fg(th.on_accent).bg(th.accent).add_modifier(Modifier::BOLD);
        let hov = Style::new().fg(th.on_accent).bg(theme::blend(th.accent, th.fg, 0.2)).add_modifier(Modifier::BOLD);
        fill(buf, br, if hov_b { hov } else { base });
        fill(buf, dr, if hov_d { hov } else { base });
        let lw = label.width() as u16;
        put(buf, x + bw.saturating_sub(lw) / 2, y, bw, &label, if hov_b { hov } else { base });
        put(buf, dr.x, y, 1, "│", Style::new().fg(theme::blend(th.on_accent, th.accent, 0.5)).bg(th.accent));
        put(buf, dr.x + 1, y, 3, " ▾", if hov_d { hov } else { base });
        app.hits.push((br, Hit::CommitBtn));
        app.hits.push((dr, Hit::CommitDrop));
        y += 2;
    }

    // Change groups
    let list = Rect { x: inner.x, y, width: inner.width, height: inner.bottom().saturating_sub(y) };
    areas.scm_list = list;
    let rows = app.scm_rows();
    let repo = app.repo().unwrap();
    let Some(st) = repo.status.clone() else {
        put(buf, x, y, w, "Loading…", fg(th.dim));
        return cursor;
    };
    if rows.is_empty() {
        if list.height > 0 {
            put(buf, x, y, w, "No changes.", fg(th.faint));
        }
        return cursor;
    }
    let sel = repo.scm.sel;
    let mut scroll = repo.scm.scroll;
    let h = list.height as usize;
    if h > 0 {
        scroll = scroll.min(rows.len().saturating_sub(h));
    }
    if let Some(rp) = app.repo_mut() {
        rp.scm.scroll = scroll;
    }
    LIST.set(Some(list));
    for (vi, ri) in (scroll..rows.len()).enumerate() {
        if vi >= h {
            break;
        }
        let yy = list.y + vi as u16;
        let rr = row(list, yy);
        let is_sel = ri == sel && focused && app.editing == Editing::None;
        let hov = hovered(app, rr);
        if is_sel {
            bg(buf, rr, th.sel_bg);
        } else if ri == sel {
            bg(buf, rr, th.sel_dim);
        } else if hov {
            bg(buf, rr, th.hover);
        }
        app.hits.push((rr, Hit::ScmRow(ri)));
        let show_btns = hov || is_sel;
        match rows[ri].clone() {
            ScmRow::Header(g) => {
                let gi = match g {
                    Group::Merge => 0,
                    Group::Staged => 1,
                    Group::Changes => 2,
                };
                let collapsed = app.repo().map(|r| r.scm.collapsed[gi]).unwrap_or(false);
                let name = match g {
                    Group::Merge => "Merge Changes",
                    Group::Staged => "Staged Changes",
                    Group::Changes => "Changes",
                };
                let chev = if collapsed { "›" } else { "⌄" };
                put(buf, rr.x + 1, yy, 2, chev, fg(th.dim));
                put(buf, rr.x + 3, yy, rr.width.saturating_sub(10), name, bold(th.fg));
                // "2/5" once some files are reviewed.
                let n_rev = app.repo().map(|r| st.group(g).iter().filter(|f| r.reviewed.is(&f.path)).count()).unwrap_or(0);
                let count = if n_rev > 0 { format!(" ✓{n_rev}/{} ", st.group(g).len()) } else { format!(" {} ", st.group(g).len()) };
                let cw = count.width() as u16;
                let cx = rr.right().saturating_sub(cw + 1);
                put(buf, cx, yy, cw, &count, Style::new().fg(th.fg).bg(th.sel_dim));
                if show_btns {
                    let btns: &[(&str, ScmBtn)] = match g {
                        Group::Staged => &[("−", ScmBtn::Unstage)],
                        Group::Changes => &[("↶", ScmBtn::Discard), ("+", ScmBtn::Stage)],
                        Group::Merge => &[("+", ScmBtn::Stage)],
                    };
                    draw_row_buttons(app, buf, cx, yy, ri, btns, th);
                }
            }
            ScmRow::Dir(g, path, label, depth) => {
                let collapsed = app.repo().map(|r| r.scm.dir_collapsed.contains(&format!("{g:?}/{path}"))).unwrap_or(false);
                let x0 = rr.x + 3 + depth * 2;
                let mut right = rr.right().saturating_sub(1);
                if show_btns {
                    let btns: &[(&str, ScmBtn)] = match g {
                        Group::Staged => &[("−", ScmBtn::Unstage)],
                        Group::Changes => &[("↶", ScmBtn::Discard), ("+", ScmBtn::Stage)],
                        Group::Merge => &[("+", ScmBtn::Stage)],
                    };
                    right = draw_row_buttons(app, buf, right, yy, ri, btns, th);
                }
                put_folder(buf, x0, yy, right.saturating_sub(x0 + 1), &label, collapsed, th);
            }
            ScmRow::File(g, k, depth) => {
                let Some(fe) = st.group(g).get(k) else { continue };
                let tree = app.tree_view;
                // Reviewed checkbox in the left margin.
                let reviewed = app.repo().is_some_and(|r| r.reviewed.is(&fe.path));
                let cb = Rect { x: rr.x, y: yy, width: 3, height: 1 };
                let cb_hov = hovered(app, cb);
                {
                    let st = if reviewed { bold(th.green) } else if cb_hov { bold(th.fg) } else { fg(th.faint) };
                    put(buf, rr.x + 1, yy, 1, if reviewed { "✓" } else { "☐" }, st);
                }
                app.hits.push((cb, Hit::ScmReviewed(ri)));
                let sc = theme::status_color(fe.code);
                let mut name_style = fg(sc);
                if fe.code == 'D' {
                    name_style = name_style.add_modifier(Modifier::CROSSED_OUT);
                }
                if reviewed {
                    name_style = name_style.add_modifier(Modifier::DIM);
                }
                let letter_x = rr.right().saturating_sub(2);
                put(buf, letter_x, yy, 1, &fe.code.to_string(), bold(sc));
                let mut avail = letter_x.saturating_sub(rr.x + 4);
                let btns: &[(&str, ScmBtn)] = match g {
                    Group::Staged => &[("−", ScmBtn::Unstage)],
                    Group::Changes => &[("↶", ScmBtn::Discard), ("+", ScmBtn::Stage)],
                    Group::Merge => &[("+", ScmBtn::Stage)],
                };
                if show_btns {
                    let bx = draw_row_buttons(app, buf, letter_x.saturating_sub(1), yy, ri, btns, th);
                    avail = bx.saturating_sub(rr.x + 4);
                }
                let x0 = rr.x + 3 + if tree { depth * 2 + 2 } else { 0 };
                let avail = avail.saturating_sub(x0 - (rr.x + 3));
                let end = put_file(buf, x0, yy, avail, &fe.path, !tree, name_style, th);
                // Unsaved edits in the file view.
                let mut end = end;
                if g != Group::Staged && app.repo().is_some_and(|r| app.unsaved(r.id, &fe.path)) && end + 2 < x0 + avail {
                    put(buf, end + 1, yy, 1, "●", bold(th.yellow));
                    end += 2;
                }
                // Changed by an agent of the AGENTS view since it started.
                if app.repo().and_then(|r| app.agent_touched.get(&r.id)).is_some_and(|t| t.contains(&fe.path)) && end + 2 < x0 + avail {
                    put(buf, end + 1, yy, 1, "✦", bold(th.purple));
                }
            }
        }
    }
    scrollbar(buf, list, rows.len(), scroll, th);
    cursor
}

/// The PULL REQUESTS view: the open requests, or the one being reviewed.
fn draw_pulls(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) {
    use crate::app::PrAct;
    use crate::pulls::Row;
    let inner = pane_box(app, buf, r, "", "", th);
    if inner.height < 2 || inner.width < 12 {
        return;
    }
    let focused = app.focus == Pane::Pulls;
    let Some(id) = app.repo().map(|r| r.id) else {
        put(buf, inner.x + 1, inner.y, inner.width - 2, "No repository.", fg(th.dim));
        return;
    };
    let w = inner.width;
    // Nothing yet, or no forge.
    let (forge, loading, error) = match app.pulls.get(&id) {
        Some(p) => (p.forge.clone(), p.loading, p.error.clone()),
        None => (None, true, None),
    };
    let forge = match forge {
        Some(Ok(f)) => f,
        Some(Err(e)) => {
            for (k, l) in e.lines().flat_map(|l| wrap(l, w.saturating_sub(2) as usize)).enumerate().take(inner.height as usize) {
                put(buf, inner.x + 1, inner.y + k as u16, w - 2, &l, fg(if k == 0 { th.fg } else { th.dim }));
            }
            return;
        }
        None => {
            put(buf, inner.x + 1, inner.y, w - 2, if loading { "Loading…" } else { "" }, fg(th.dim));
            return;
        }
    };
    // Lay the rows out for this width (thread notes wrap).
    if let Some(rv) = app.pulls.get_mut(&id).and_then(|p| p.open.as_mut()) {
        rv.width = w - WIDER.get();
    }
    let rows = app.pr_rows();
    let open = app.pulls.get(&id).is_some_and(|p| p.open.is_some());
    // Header: where the requests come from.
    let mut list = inner;
    if !open {
        let head = format!("{}  ", forge.label());
        put_trunc(buf, inner.x + 1, inner.y, w.saturating_sub(6), &head, fg(th.dim));
        let rb = Rect { x: inner.right().saturating_sub(4), y: inner.y, width: 3, height: 1 };
        let st = if hovered(app, rb) { Style::new().fg(th.fg).bg(th.hover) } else { fg(th.dim) };
        put(buf, rb.x, rb.y, 3, if loading { " … " } else { " ↻ " }, st);
        app.hits.push((rb, Hit::PrAct(PrAct::Refresh)));
        list = Rect { y: inner.y + 1, height: inner.height - 1, ..inner };
        if let Some(e) = &error {
            let lines: Vec<String> = e.lines().flat_map(|l| wrap(l, w.saturating_sub(2) as usize)).take(list.height as usize).collect();
            for (k, l) in lines.iter().enumerate() {
                put(buf, inner.x + 1, list.y + k as u16, w - 2, l, fg(if k == 0 { th.red } else { th.dim }));
            }
            let n = lines.len() as u16 + 1;
            list = Rect { y: list.y + n, height: list.height.saturating_sub(n), ..list };
        } else if rows.is_empty() && !loading {
            put(buf, inner.x + 1, list.y, w - 2, &format!("No open {}s.", forge.kind.noun()), fg(th.dim));
        }
    }
    let (sel, scroll0) = match app.pulls.get(&id) {
        Some(p) => match &p.open {
            Some(rv) => (rv.sel, rv.scroll),
            None => (p.sel, p.scroll),
        },
        None => (0, 0),
    };
    let h = list.height as usize;
    let scroll = follow(sel, scroll0, h, rows.len());
    if let Some(p) = app.pulls.get_mut(&id) {
        match p.open.as_mut() {
            Some(rv) => rv.scroll = scroll,
            None => p.scroll = scroll,
        }
    }
    LIST.set(Some(list));
    let p = app.pulls.get(&id).expect("pulls");
    let rv = p.open.as_ref();
    let mut buttons: Vec<(Rect, &str, PrAct)> = vec![];
    let mut hits: Vec<(Rect, Hit)> = vec![];
    for (vi, row) in rows.iter().enumerate().skip(scroll).take(h) {
        let y = list.y + (vi - scroll) as u16;
        let rr = Rect { x: list.x, y, width: w.saturating_sub(1), height: 1 };
        let is_sel = vi == sel;
        if is_sel {
            fill(buf, rr, Style::new().bg(if focused { th.sel_bg } else { th.sel_dim }));
        } else if hovered(app, rr) {
            fill(buf, rr, Style::new().bg(th.hover));
        }
        hits.push((rr, Hit::PrRow(vi)));
        let x0 = rr.x + 1;
        let tw = rr.width.saturating_sub(1);
        match row {
            Row::Pr(k) => {
                let pr = &p.list[*k];
                // The title matters most: the author gets what is left, up to a third.
                let when = crate::forge::ago(&pr.updated);
                let room = (tw / 3).saturating_sub(when.width() as u16 + 4) as usize;
                let author: String = if pr.author.width() > room { format!("{}…", pr.author.chars().take(room.saturating_sub(1)).collect::<String>()) } else { pr.author.clone() };
                let right = if room >= 3 { format!(" {author} · {when}") } else { format!(" {when}") };
                let rw = right.width() as u16;
                let mut x = x0;
                let opening = p.opening == Some(pr.number);
                x += put(buf, x, y, tw, &format!("{}{} ", forge.kind.sigil(), pr.number), bold(if opening { th.yellow } else { th.accent }));
                if pr.draft {
                    x += put(buf, x, y, 6, "Draft ", fg(th.dim));
                }
                put_trunc(buf, x, y, (rr.right().saturating_sub(rw + 1)).saturating_sub(x), &pr.title, fg(th.fg));
                put_trunc(buf, rr.right().saturating_sub(rw), y, rw, &right, fg(th.dim));
            }
            Row::Title => {
                let rv = rv.expect("open");
                let back = Rect { x: x0, y, width: 2, height: 1 };
                put(buf, x0, y, 2, "← ", bold(if hovered(app, back) { th.accent } else { th.dim }));
                hits.push((back, Hit::PrAct(PrAct::Back)));
                let t = format!("{}{} {}", forge.kind.sigil(), rv.o.pr.number, rv.o.pr.title);
                put_trunc(buf, x0 + 2, y, tw.saturating_sub(2), &t, bold(th.fg));
            }
            Row::Meta => {
                let rv = rv.expect("open");
                let pr = &rv.o.pr;
                let mut x = x0 + 2;
                x += put_trunc(buf, x, y, rr.right().saturating_sub(x), &pr.source, fg(th.blue));
                x += put(buf, x, y, 3, " → ", fg(th.dim));
                x += put_trunc(buf, x, y, rr.right().saturating_sub(x), &pr.target, fg(th.blue));
                let tail = format!(" · {} · {}{}", pr.author, crate::forge::ago(&pr.updated), if pr.draft { " · Draft" } else { "" });
                put_trunc(buf, x, y, rr.right().saturating_sub(x), &tail, fg(th.dim));
            }
            Row::Actions => {
                let rv = rv.expect("open");
                if let Some(b) = &rv.busy {
                    put_trunc(buf, x0 + 2, y, tw.saturating_sub(2), &format!("{b}…"), fg(th.yellow));
                } else {
                    let mut x = x0 + 1;
                    for (label, a) in [("✓ Approve", PrAct::Approve), ("✗ Request changes", PrAct::RequestChanges), ("💬 Comment", PrAct::Comment), ("↗ Open", PrAct::Browser), ("↻", PrAct::Refresh)] {
                        let bw = label.width() as u16 + 2;
                        if x + bw > rr.right() {
                            break;
                        }
                        buttons.push((Rect { x, y, width: bw, height: 1 }, label, a));
                        x += bw + 1;
                    }
                }
            }
            Row::Section(name, info) => {
                let mut x = x0;
                x += put(buf, x, y, tw, &format!("{} ", name.to_uppercase()), bold(th.fg));
                x += put_trunc(buf, x, y, rr.right().saturating_sub(x), info, fg(th.dim));
                for cx in (x + 1)..rr.right() {
                    put(buf, cx, y, 1, "─", fg(th.border));
                }
            }
            Row::Empty(t) => {
                put_trunc(buf, x0 + 2, y, tw.saturating_sub(2), t, fg(th.faint));
            }
            Row::Thread(t) => {
                let rv = rv.expect("open");
                let th_ = &rv.threads[*t];
                let mut x = x0 + 2;
                let open_t = rv.expanded.contains(t);
                // On lines: an arrow to the file; about the request: fold.
                let arrow = if th_.path.is_some() { "↳ " } else if open_t { "⌄ " } else { "› " };
                x += put(buf, x, y, 2, arrow, fg(th.dim));
                let (mark, mc) = if !th_.resolvable {
                    ("○", th.dim)
                } else if th_.resolved {
                    ("✓", th.green)
                } else {
                    ("●", th.yellow)
                };
                x += put(buf, x, y, 2, &format!("{mark} "), bold(mc));
                if let Some(p) = &th_.path {
                    let name = p.rsplit('/').next().unwrap_or(p);
                    let at = match th_.line {
                        Some(l) => format!("{name}:{}{l} ", if th_.old_side { "−" } else { "" }),
                        None => format!("{name} "),
                    };
                    x += put_fixed(buf, x, y, rr.right().saturating_sub(x).min(30), &at, fg(th.blue));
                }
                let first = th_.notes.first();
                let who = first.map(|n| n.author.clone()).unwrap_or_default();
                x += put_trunc(buf, x, y, rr.right().saturating_sub(x), &format!("{who} "), bold(th.fg));
                let more = th_.notes.len().saturating_sub(1);
                let tail = if more > 0 { format!(" +{more}") } else { String::new() };
                // Expanded, the notes below say it all.
                let body = if open_t { format!("{} comment{}", th_.notes.len(), if th_.notes.len() == 1 { "" } else { "s" }) } else { first.map(|n| n.body.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string()).unwrap_or_default() };
                let bw = rr.right().saturating_sub(x + tail.width() as u16);
                put_trunc(buf, x, y, bw, &body, fg(if th_.resolved { th.dim } else { th.fg }));
                put(buf, rr.right().saturating_sub(tail.width() as u16), y, tail.width() as u16, &tail, fg(th.dim));
            }
            Row::Note(_, text, header) => {
                let ind = 6;
                put(buf, x0 + ind - 2, y, 1, "│", fg(th.border));
                let st = if *header { bold(th.accent) } else { fg(th.fg) };
                put_trunc(buf, x0 + ind, y, tw.saturating_sub(ind), text, st);
            }
            Row::ThreadActions(t) => {
                let rv = rv.expect("open");
                let th_ = &rv.threads[*t];
                let ind = 6;
                put(buf, x0 + ind - 2, y, 1, "╰", fg(th.border));
                let mut x = x0 + ind;
                let mut acts = vec![("↩ Reply", PrAct::Reply(*t))];
                if th_.resolvable {
                    acts.push((if th_.resolved { "↺ Reopen" } else { "✓ Resolve" }, PrAct::Resolve(*t)));
                }
                for (label, a) in acts {
                    let bw = label.width() as u16 + 2;
                    if x + bw > rr.right() {
                        break;
                    }
                    buttons.push((Rect { x, y, width: bw, height: 1 }, label, a));
                    x += bw + 1;
                }
            }
            Row::Dir(path, label, depth) => {
                let rv = rv.expect("open");
                put_folder(buf, x0 + 3 + depth * 2, y, tw.saturating_sub(3 + depth * 2), label, rv.collapsed.contains(path), th);
            }
            Row::File(k, depth) => {
                let rv = rv.expect("open");
                let f = &rv.o.details.files[*k];
                let reviewed = rv.reviewed.contains(&f.path);
                let cb = Rect { x: rr.x, y, width: 3, height: 1 };
                let st = if reviewed { bold(th.green) } else if hovered(app, cb) { bold(th.fg) } else { fg(th.faint) };
                put(buf, rr.x + 1, y, 1, if reviewed { "✓" } else { "☐" }, st);
                hits.push((cb, Hit::PrCheck(vi)));
                let sc = theme::status_color(f.code);
                let mut ns = fg(sc);
                if f.code == 'D' {
                    ns = ns.add_modifier(Modifier::CROSSED_OUT);
                }
                if reviewed {
                    ns = ns.add_modifier(Modifier::DIM);
                }
                let tree = app.tree_view;
                let stats = match (f.added, f.deleted) {
                    (Some(a), Some(d)) => format!("+{a} −{d} "),
                    _ => String::new(),
                };
                let n_threads = rv.on_file(&f.path).len();
                let talk = if n_threads > 0 { format!("💬{n_threads} ") } else { String::new() };
                let right = format!("{talk}{stats}{}", f.code);
                let rw = right.width() as u16;
                let x = x0 + 2 + if tree { depth * 2 + 2 } else { 0 };
                put_file(buf, x, y, rr.right().saturating_sub(x + rw + 1), &f.path, !tree, ns, th);
                put(buf, rr.right().saturating_sub(rw), y, rw, &right, fg(th.dim));
                put(buf, rr.right().saturating_sub(1), y, 1, &f.code.to_string(), bold(sc));
            }
        }
    }
    app.hits.extend(hits);
    for (br, label, a) in buttons {
        let st = if hovered(app, br) { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { Style::new().fg(th.fg).bg(th.sel_dim) };
        fill(buf, br, st);
        put(buf, br.x + 1, br.y, br.width.saturating_sub(2), label, st);
        app.hits.push((br, Hit::PrAct(a)));
    }
    scrollbar(buf, list, rows.len(), scroll, th);
}

/// Draw a file name with its icon. In list mode the directory follows, dimmed.
/// Returns the x after the drawn text.
fn put_file(buf: &mut Buffer, x: u16, y: u16, maxw: u16, path: &str, show_dir: bool, name_style: Style, th: &Theme) -> u16 {
    let (dir, file) = match path.rsplit_once('/') {
        Some((d, f)) => (d, f),
        None => ("", path),
    };
    let mut cx = x;
    let end = x + maxw;
    if maxw > 3 {
        if let Some(ic) = icons::for_path(path) {
            put(buf, cx, y, 1, ic.glyph, fg(icon_color(ic, th)));
            cx += 2;
        }
    }
    cx += put_trunc(buf, cx, y, end.saturating_sub(cx), file, name_style);
    if show_dir && !dir.is_empty() && cx + 3 < end {
        cx += 1;
        cx += put_trunc(buf, cx, y, end.saturating_sub(cx), dir, fg(th.faint));
    } else if show_dir && !dir.is_empty() {
        cut(x, y, dir.width() + 1);
    }
    cx
}

fn icon_color(ic: icons::Icon, th: &Theme) -> Color {
    match ic.color {
        None => th.dim,
        Some(c) if theme::is_light() => theme::blend(c, Color::Rgb(0, 0, 0), 0.35),
        Some(c) => c,
    }
}

fn put_folder(buf: &mut Buffer, x: u16, y: u16, maxw: u16, label: &str, collapsed: bool, th: &Theme) -> u16 {
    let mut cx = x;
    let end = x + maxw;
    put(buf, cx, y, 1, if collapsed { "›" } else { "⌄" }, fg(th.dim));
    cx += 2;
    if let Some(ic) = icons::folder(!collapsed) {
        put(buf, cx, y, 1, ic.glyph, fg(icon_color(ic, th)));
        cx += 2;
    }
    cx + put_trunc(buf, cx, y, end.saturating_sub(cx), label, fg(th.fg))
}

/// Paint a line of code in syntax colors. Tabs are expanded to `tabw`, the first
/// `skip` columns are scrolled away, and the background is left as it is.
/// `dim` blends the colors toward the background (deleted lines).
#[allow(clippy::too_many_arguments)]
pub fn put_code(buf: &mut Buffer, x: u16, y: u16, maxw: u16, text: &str, spans: &[(u32, Tok)], skip: usize, tabw: usize, dim: bool) {
    let th = theme::t();
    let style_of = |t: Tok| {
        let st = theme::syn_style(t);
        if dim { st.fg(theme::blend(st.fg.unwrap_or(th.fg), th.bg, 0.25)) } else { st }
    };
    let maxw = maxw as usize;
    let (mut col, mut si) = (0usize, 0usize);
    let mut run = String::new();
    let mut run_tok = Tok::Plain;
    let mut run_x = 0usize;
    let flush = |buf: &mut Buffer, run: &mut String, run_x: usize, t: Tok| {
        if !run.is_empty() {
            put(buf, x + run_x as u16, y, (maxw - run_x) as u16, run, style_of(t));
            run.clear();
        }
    };
    for (b, ch) in text.char_indices() {
        while si + 1 < spans.len() && spans[si + 1].0 as usize <= b {
            si += 1;
        }
        let t = spans.get(si).filter(|s| s.0 as usize <= b).map(|s| s.1).unwrap_or(Tok::Plain);
        let (w, glyph) = if ch == '\t' { (tabw - col % tabw, ' ') } else { (unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0), ch) };
        if w == 0 && ch != '\t' {
            if col >= skip && !run.is_empty() {
                run.push(ch);
            }
            continue;
        }
        if col + w > skip + maxw {
            break;
        }
        if col >= skip {
            if t != run_tok || run.is_empty() {
                flush(buf, &mut run, run_x, run_tok);
                run_tok = t;
                run_x = col - skip;
            }
            if ch == '\t' || glyph.is_control() {
                run.extend(std::iter::repeat_n(' ', w));
            } else {
                run.push(glyph);
            }
        } else if col + w > skip {
            // A wide char or tab cut by the left edge.
            flush(buf, &mut run, run_x, run_tok);
            run_tok = t;
            run_x = 0;
            run.extend(std::iter::repeat_n(' ', col + w - skip));
        }
        col += w;
    }
    flush(buf, &mut run, run_x, run_tok);
}

fn skip_cols(s: &str, n: usize) -> String {
    let mut w = 0;
    s.chars()
        .skip_while(|c| {
            let skip = w < n;
            w += unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0);
            skip
        })
        .collect()
}

/// Draw small icon buttons ending at `right_x` (exclusive). Returns the left x.
fn draw_row_buttons(app: &mut App, buf: &mut Buffer, right_x: u16, y: u16, ri: usize, btns: &[(&str, ScmBtn)], th: &Theme) -> u16 {
    let mut x = right_x.saturating_sub(3 * btns.len() as u16);
    let left = x;
    for (label, b) in btns {
        let r = Rect { x, y, width: 3, height: 1 };
        let hov = hovered(app, r);
        let st = if hov { Style::new().fg(th.fg).bg(th.border).add_modifier(Modifier::BOLD) } else { bold(th.fg) };
        fill(buf, r, st);
        put(buf, x + 1, y, 1, label, st);
        app.hits.push((r, Hit::ScmRowBtn(ri, *b)));
        x += 3;
    }
    left
}

// ---------------------------------------------------------------------------
// Graph
// ---------------------------------------------------------------------------

struct Cols {
    graph: (u16, u16),
    desc: (u16, u16),
    date: (u16, u16),
    author: (u16, u16),
    commit: (u16, u16),
}

fn columns(inner: Rect, lanes: usize, prefs: [u16; 4]) -> Cols {
    // Scrolled sideways: the same columns, only the description is wider.
    let wider = WIDER.get();
    let w = inner.width - wider;
    let gw = if prefs[0] > 0 { prefs[0].clamp(4, (w * 2 / 3).max(4)) } else { ((lanes as u16) * 2 + 1).clamp(6, (w * 2 / 5).max(6)) };
    let (mut dw, mut aw, mut cw) = (prefs[1], prefs[2], prefs[3]);
    let gap = |c: u16| if c > 0 { 1 } else { 0 };
    let rest = |dw: u16, aw: u16, cw: u16| w.saturating_sub(gw + 1 + dw + gap(dw) + aw + gap(aw) + cw + gap(cw));
    // Too narrow: drop columns from the right, keeping room for the description.
    let mut desc = rest(dw, aw, cw);
    if desc < 20 {
        cw = 0;
        desc = rest(dw, aw, cw);
    }
    if desc < 20 {
        aw = 0;
        desc = rest(dw, aw, cw);
    }
    if desc < 16 {
        dw = 0;
        desc = rest(dw, aw, cw);
    }
    desc += wider;
    let x = inner.x;
    let g = (x, gw);
    let d = (x + gw + 1, desc);
    let da = (d.0 + desc + gap(dw), dw);
    let au = (da.0 + dw + gap(aw), aw);
    let co = (au.0 + aw + gap(cw), cw);
    Cols { graph: g, desc: d, date: da, author: au, commit: co }
}

fn draw_graph(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, areas: &mut Areas) -> Option<(u16, u16)> {
    let focused = app.focus == Pane::Graph;
    let (title, right) = match app.repo() {
        Some(rp) => (format!("· {}", rp.name), format!("⎇ {}", rp.branch_label())),
        None => (String::new(), String::new()),
    };
    let inner = pane_box(app, buf, r, &title, &right, th);
    if inner.height < 3 || inner.width < 20 {
        return None;
    }
    let mut cursor = None;
    let Some(repo) = app.repo() else {
        put(buf, inner.x + 1, inner.y + 1, inner.width - 1, "No Git repositories found. Press 'a' in REPOSITORIES to add one.", fg(th.dim));
        return None;
    };

    // Toolbar
    let y = inner.y;
    let mut x = inner.x;
    let filter = repo.view.branch_filter.clone().unwrap_or_else(|| "Show All".into());
    let show_remotes = repo.view.show_remotes;
    let find = repo.view.find.clone();
    let loading = repo.log_pending;
    let n_nodes = repo.nodes.len();
    if let Some(fe) = &find {
        x += put(buf, x, y, 6, "Find: ", bold(th.fg));
        let fw = 28.min(inner.width.saturating_sub(40));
        let fr = Rect { x, y, width: fw, height: 1 };
        fill(buf, fr, Style::new().bg(th.input_bg).fg(th.fg));
        let txt = fe.text();
        let hs = (fe.cursor_x() as u16 + 1).saturating_sub(fw);
        put(buf, x, y, fw, &skip_cols(&txt, hs as usize), fg(th.fg));
        if app.editing == Editing::Find {
            cursor = Some((x + fe.cursor_x() as u16 - hs, y));
        }
        areas.find_box = fr;
        app.hits.push((fr, Hit::FindBox));
        x += fw + 1;
        x += put(buf, x, y, 30, "Enter/↓ next · ↑ prev · Esc close", fg(th.faint)) + 1;
    } else {
        x += put(buf, x, y, 10, "Branches:", fg(th.dim)) + 1;
        let lbl = format!("{filter} ▾");
        x += button(app, buf, x, y, inner.right().saturating_sub(x), &lbl, Hit::Tool(Tool::Branches), th) + 1;
        let cb = format!("{} Show Remote Branches", if show_remotes { "☑" } else { "☐" });
        x += button(app, buf, x, y, inner.right().saturating_sub(x), &cb, Hit::Tool(Tool::Remotes), th) + 1;
        let cc = format!("{} Compact", if app.graph_compact { "☑" } else { "☐" });
        x += button(app, buf, x, y, inner.right().saturating_sub(x), &cc, Hit::Tool(Tool::Compact), th) + 1;
    }
    let tools: [(&str, Tool); 5] = [("⌕ Find", Tool::Find), ("⟳ Refresh", Tool::Refresh), ("⤓ Fetch", Tool::Fetch), ("↓ Pull", Tool::Pull), ("↑ Push", Tool::Push)];
    let tw: u16 = tools.iter().map(|(l, _)| l.width() as u16 + 2).sum();
    if inner.right() >= x + tw {
        let mut tx = inner.right() - tw;
        if loading {
            put(buf, tx.saturating_sub(2), y, 1, SPINNER[app.spinner % SPINNER.len()], fg(th.accent));
        }
        for (l, t) in tools {
            tx += button(app, buf, tx, y, inner.right().saturating_sub(tx), l, Hit::Tool(t), th);
        }
    }

    // Column headers. The graph column is as wide as the lanes on screen need
    // (not the widest point of the whole history), so descriptions stay close.
    let drows = app.drows();
    let h = inner.height.saturating_sub(2) as usize;
    let repo = app.repo().unwrap();
    let scroll = repo.view.scroll.min(drows.len().saturating_sub(h));
    let vis_lanes = drows
        .iter()
        .skip(scroll)
        .take(h)
        .filter_map(|d| match d {
            DRow::Node(i) | DRow::Trans(i) => repo.layout.rows.get(*i).map(|r| r.cells.len().max(r.trans.len()).div_ceil(2).max(r.after.len())),
            _ => None,
        })
        .max()
        .unwrap_or(1);
    // Keep the last column free for the scrollbar.
    let cols = columns(Rect { width: inner.width.saturating_sub(1), ..inner }, vis_lanes, app.graph_cols);
    app.areas.gcols = [cols.graph, cols.desc, cols.date, cols.author, cols.commit];
    areas.gcols = app.areas.gcols;
    let hy = inner.y + 1;
    // The headers move with their columns.
    LIST.set(Some(Rect { y: hy, height: inner.height - 1, ..inner }));
    let hs = bold(th.dim);
    bg(buf, row(inner, hy), th.sel_dim);
    app.hits.push((row(inner, hy), Hit::GraphHeader));
    put(buf, cols.graph.0 + 1, hy, cols.graph.1.saturating_sub(1), "Graph", hs);
    put(buf, cols.desc.0, hy, cols.desc.1, "Description", hs);
    put(buf, cols.date.0, hy, cols.date.1, "Date", hs);
    put(buf, cols.author.0, hy, cols.author.1, "Author", hs);
    put(buf, cols.commit.0, hy, cols.commit.1, "Commit", hs);
    // Draggable column edges (double-click resets, right-click for column options).
    let edges = [(0usize, cols.graph.0 + cols.graph.1, true), (1, cols.date.0.saturating_sub(1), cols.date.1 > 0), (2, cols.author.0.saturating_sub(1), cols.author.1 > 0), (3, cols.commit.0.saturating_sub(1), cols.commit.1 > 0)];
    for (k, ex, shown) in edges {
        if !shown || ex >= inner.right() {
            continue;
        }
        let er = Rect { x: ex, y: hy, width: 1, height: 1 };
        let active = app.drag == Some(crate::app::Split::Col(k)) || hovered(app, er) || (app.mode == Mode::Resize && app.col_target == k && focused);
        put(buf, ex, hy, 1, "│", if active { bold(th.accent) } else { fg(th.border) });
        app.hits.push((er, Hit::Splitter(crate::app::Split::Col(k))));
    }

    let list = Rect { x: inner.x, y: inner.y + 2, width: inner.width, height: inner.height - 2 };
    areas.graph_list = list;
    app.areas.graph_list = list;
    let repo = app.repo().unwrap();
    if let Some(e) = &repo.log_err {
        put(buf, list.x + 1, list.y, list.width - 1, &format!("Error: {e}"), fg(th.red));
        return cursor;
    }
    if n_nodes == 0 {
        let msg = if repo.log.is_none() { "Loading…" } else { "No commits yet." };
        put(buf, list.x + 1, list.y, list.width - 1, msg, fg(th.dim));
        return cursor;
    }
    let repo = app.repo().unwrap();
    let sel = repo.view.sel;
    let head = repo.log.as_ref().and_then(|l| l.head.clone());
    let head_branch = repo.log.as_ref().and_then(|l| l.head_branch.clone());
    let query = repo.view.find_query.clone();
    let expanded_idx = repo.view.expanded.as_ref().and_then(|e| repo.nodes.iter().position(|n| &n.id == e));
    let dh = app.detail_height();
    let mut hits: Vec<(Rect, Hit)> = vec![];

    for (vi, d) in drows.iter().enumerate().skip(scroll).take(h) {
        let yy = list.y + (vi - scroll) as u16;
        let rr = row(list, yy);
        let repo = app.repo().unwrap();
        match *d {
            DRow::Node(i) => {
                let node = &repo.nodes[i];
                let lrow = &repo.layout.rows[i];
                hits.push((rr, Hit::GraphRow(i)));
                let is_sel = i == sel;
                let hov = hovered(app, rr);
                if is_sel {
                    bg(buf, rr, if focused { th.sel_bg } else { th.sel_dim });
                } else if hov {
                    bg(buf, rr, th.hover);
                }
                // graph cells
                let gx = cols.graph.0 + 1;
                let gmax = cols.graph.1.saturating_sub(1);
                let cells = if app.graph_compact { &lrow.cells } else { &lrow.node };
                for (ci, cell) in cells.iter().enumerate() {
                    let cx = gx + ci as u16;
                    if ci as u16 >= gmax {
                        put(buf, gx + gmax - 1, yy, 1, "…", fg(th.faint));
                        break;
                    }
                    if ci == 2 * lrow.lane {
                        let (ch, col) = match &node.kind {
                            NodeKind::Uncommitted => ("◌", th.dim),
                            NodeKind::Stash { .. } => ("■", th.purple),
                            NodeKind::Commit if Some(&node.id) == head.as_ref() => ("◉", theme::graph_color(lrow.node_color)),
                            NodeKind::Commit => ("●", theme::graph_color(lrow.node_color)),
                        };
                        put(buf, cx, yy, 1, ch, bold(col));
                    } else if cell.mask != 0 {
                        let g = graph::glyph(cell.mask, cell.color);
                        put(buf, cx, yy, 1, &g.to_string(), fg(theme::graph_color(cell.color)));
                    }
                }
                // description: refs + subject
                let mut x = cols.desc.0;
                let dend = cols.desc.0 + cols.desc.1;
                let lane_color = theme::graph_color(lrow.node_color);
                if node.kind == NodeKind::Commit && Some(&node.id) == head.as_ref() && head_branch.is_none() {
                    let s = " HEAD ";
                    let w = put(buf, x, yy, dend.saturating_sub(x), s, Style::new().fg(th.bg).bg(th.fg).add_modifier(Modifier::BOLD));
                    x += w + 1;
                }
                if let NodeKind::Stash { selector } = &node.kind {
                    let w = put(buf, x, yy, dend.saturating_sub(x), &format!(" {selector} "), Style::new().fg(th.bg).bg(th.purple));
                    x += w + 1;
                }
                for (ri, rf) in node.refs.iter().enumerate() {
                    if x + 4 >= dend {
                        break;
                    }
                    let start = x;
                    match &rf.kind {
                        RefKind::Local => {
                            let cur = head_branch.as_deref() == Some(&rf.name);
                            let mut st = Style::new().fg(th.bg).bg(lane_color);
                            if cur {
                                st = st.add_modifier(Modifier::BOLD);
                            }
                            let label = if cur { format!(" ⎇ {} ", rf.name) } else { format!(" {} ", rf.name) };
                            x += put_trunc(buf, x, yy, dend.saturating_sub(x), &label, st);
                            for rem in &rf.merged_remotes {
                                x += put(buf, x, yy, dend.saturating_sub(x), &format!(" {rem} "), Style::new().fg(lane_color).bg(th.sel_dim).add_modifier(Modifier::ITALIC));
                            }
                        }
                        RefKind::Remote { .. } => {
                            x += put_trunc(buf, x, yy, dend.saturating_sub(x), &format!(" {} ", rf.name), Style::new().fg(lane_color).bg(th.sel_dim).add_modifier(Modifier::ITALIC));
                        }
                        RefKind::Tag => {
                            x += put_trunc(buf, x, yy, dend.saturating_sub(x), &format!(" ◇ {} ", rf.name), Style::new().fg(th.bg).bg(th.tag));
                        }
                    }
                    hits.push((Rect { x: start, y: yy, width: x - start, height: 1 }, Hit::GraphRef(i, ri)));
                    x += 1;
                }
                let matched = !query.is_empty() && (node.subject.to_lowercase().contains(&query) || node.author.to_lowercase().contains(&query) || node.id.starts_with(&query));
                let subj_style = match node.kind {
                    NodeKind::Uncommitted => Style::new().fg(th.dim).add_modifier(Modifier::ITALIC),
                    _ if matched => Style::new().fg(th.bg).bg(th.yellow),
                    _ if is_sel => Style::new().fg(th.fg).add_modifier(Modifier::BOLD),
                    _ => fg(th.fg),
                };
                put_trunc(buf, x, yy, dend.saturating_sub(x), &node.subject, subj_style);
                let date = if node.kind == NodeKind::Uncommitted { "*".to_string() } else { fmt_date(node.time) };
                put_fixed(buf, cols.date.0, yy, cols.date.1, &date, fg(th.dim));
                put_fixed(buf, cols.author.0, yy, cols.author.1, &node.author, fg(th.dim));
                let hash = if node.kind == NodeKind::Uncommitted { "*".into() } else { node.id.chars().take(8).collect::<String>() };
                put(buf, cols.commit.0, yy, cols.commit.1, &hash, fg(th.faint));
            }
            DRow::Detail(k) => {
                let Some(ei) = expanded_idx else { continue };
                let lrow = &repo.layout.rows[ei];
                let gx = cols.graph.0 + 1;
                let lanes = if app.graph_compact { &lrow.after } else { &lrow.mid };
                for (li, c) in lanes.iter().enumerate() {
                    if let Some(c) = c {
                        let cx = gx + 2 * li as u16;
                        if cx < gx + cols.graph.1.saturating_sub(1) {
                            put(buf, cx, yy, 1, &graph::glyph(graph::UP | graph::DOWN, *c).to_string(), fg(theme::graph_color(*c)));
                        }
                    }
                }
                draw_detail_line(app, buf, Rect { x: cols.desc.0, y: yy, width: list.right().saturating_sub(cols.desc.0 + 1), height: 1 }, k, dh, th, &mut hits);
            }
            DRow::Trans(i) => {
                let lrow = &repo.layout.rows[i];
                let gx = cols.graph.0 + 1;
                let gmax = cols.graph.1.saturating_sub(1);
                for (ci, cell) in lrow.trans.iter().enumerate() {
                    if ci as u16 >= gmax {
                        break;
                    }
                    if cell.mask != 0 {
                        put(buf, gx + ci as u16, yy, 1, &graph::glyph(cell.mask, cell.color).to_string(), fg(theme::graph_color(cell.color)));
                    }
                }
            }
            DRow::LoadMore => {
                let label = "Load More Commits";
                let bw = label.width() as u16 + 4;
                let bx = list.x + list.width.saturating_sub(bw) / 2;
                let br = Rect { x: bx, y: yy, width: bw, height: 1 };
                let st = if hovered(app, br) { Style::new().fg(th.on_accent).bg(th.accent) } else { Style::new().fg(th.fg).bg(th.sel_dim) };
                fill(buf, br, st);
                put(buf, bx + 2, yy, bw, label, st);
                hits.push((br, Hit::LoadMore));
            }
        }
    }
    app.hits.extend(hits);
    if let Some(rp) = app.repo_mut() {
        rp.view.scroll = scroll;
    }
    scrollbar(buf, list, drows.len(), scroll, th);
    cursor
}

fn draw_detail_line(app: &App, buf: &mut Buffer, r: Rect, k: usize, dh: usize, th: &Theme, hits: &mut Vec<(Rect, Hit)>) {
    let Some(repo) = app.repo() else { return };
    let y = r.y;
    let bc = fg(th.accent);
    let (x0, x1) = (r.x, r.right().saturating_sub(1));
    if r.width < 10 {
        return;
    }
    bg(buf, r, th.popup_bg);
    if k == 0 {
        put(buf, x0, y, 1, "╭", bc);
        for x in x0 + 1..x1 {
            put(buf, x, y, 1, "─", bc);
        }
        put(buf, x1, y, 1, "╮", bc);
        let cr = Rect { x: x1.saturating_sub(4), y, width: 3, height: 1 };
        put(buf, cr.x, y, 3, " ✕ ", if hovered(app, cr) { Style::new().fg(th.on_accent).bg(th.red) } else { bold(th.fg) });
        hits.push((cr, Hit::DetailClose));
        return;
    }
    if k == dh - 1 {
        put(buf, x0, y, 1, "╰", bc);
        for x in x0 + 1..x1 {
            put(buf, x, y, 1, "─", bc);
        }
        put(buf, x1, y, 1, "╯", bc);
        return;
    }
    put(buf, x0, y, 1, "│", bc);
    put(buf, x1, y, 1, "│", bc);
    let inner = Rect { x: x0 + 2, y, width: r.width.saturating_sub(4), height: 1 };
    hits.push((Rect { x: x0, y, width: r.width, height: 1 }, Hit::DetailArea));
    let line = k - 1;
    let Some(d) = &repo.view.details else {
        let msg = repo.view.details_err.clone().map(|e| format!("Error: {e}")).unwrap_or_else(|| "Loading…".into());
        if line == 0 {
            put(buf, inner.x, y, inner.width, &msg, fg(th.dim));
        }
        return;
    };
    let lw = (inner.width * 45 / 100).max(30).min(inner.width);
    let rx = inner.x + lw + 1;
    let rw = inner.right().saturating_sub(rx);
    // Left: metadata + message
    let mut left: Vec<(String, String)> = vec![];
    if d.id == UNCOMMITTED {
        left.push(("".into(), "Uncommitted Changes".into()));
        left.push(("".into(), "Changes in the working tree and index vs HEAD.".into()));
        left.push(("".into(), String::new()));
        left.push(("".into(), "Right-click the row for Stash / Reset / Clean.".into()));
    } else {
        left.push(("Commit".into(), d.id.clone()));
        left.push(("Parents".into(), d.parents.iter().map(|p| p.chars().take(8).collect::<String>()).collect::<Vec<_>>().join(", ")));
        left.push(("Author".into(), format!("{} <{}>", d.author, d.email)));
        left.push(("Date".into(), fmt_date_long(d.atime)));
        if d.committer != d.author || d.cemail != d.email {
            left.push(("Committer".into(), format!("{} <{}>", d.committer, d.cemail)));
        }
        left.push(("".into(), String::new()));
        for l in d.body.lines() {
            left.push(("".into(), l.to_string()));
        }
    }
    if let Some((k, v)) = left.get(line) {
        if k.is_empty() {
            let st = if line == 0 && d.id == UNCOMMITTED { bold(th.fg) } else { fg(th.fg) };
            put_trunc(buf, inner.x, y, lw, v, st);
        } else {
            let kw = put(buf, inner.x, y, lw, &format!("{k}: "), bold(th.dim));
            put_trunc(buf, inner.x + kw, y, lw.saturating_sub(kw), v, fg(th.fg));
        }
    }
    // Separator
    put(buf, inner.x + lw, y, 1, "│", fg(th.border));
    // Right: changed files
    if rw < 8 {
        return;
    }
    if line == 0 {
        let (adds, dels): (u32, u32) = d.files.iter().fold((0, 0), |(a, b), f| (a + f.added.unwrap_or(0), b + f.deleted.unwrap_or(0)));
        let w = put(buf, rx, y, rw, &format!("{} file{} changed", d.files.len(), if d.files.len() == 1 { "" } else { "s" }), bold(th.fg));
        if adds + dels > 0 {
            let w2 = put(buf, rx + w + 2, y, rw.saturating_sub(w + 2), &format!("+{adds}"), fg(th.green));
            put(buf, rx + w + 3 + w2, y, rw.saturating_sub(w + 3 + w2), &format!("−{dels}"), fg(th.red));
        }
        return;
    }
    let rows = app.detail_rows();
    let Some(frow) = rows.get(repo.view.detail_scroll + line - 1) else { return };
    let fr = Rect { x: rx, y, width: rw, height: 1 };
    let (fi, depth) = match frow {
        crate::tree::FRow::Dir { path, label, depth } => {
            if hovered(app, fr) {
                bg(buf, fr, th.hover);
            }
            let x0 = rx + depth * 2;
            put_folder(buf, x0, y, fr.right().saturating_sub(x0), label, repo.view.detail_collapsed.contains(path), th);
            hits.push((fr, Hit::DetailDir(path.clone())));
            return;
        }
        crate::tree::FRow::File { idx, depth } => (*idx, *depth),
    };
    let Some(f) = d.files.get(fi) else { return };
    let tree = app.tree_view;
    if repo.view.detail_sel == Some(fi) {
        bg(buf, fr, th.sel_bg);
    } else if hovered(app, fr) {
        bg(buf, fr, th.hover);
    }
    let sc = theme::status_color(f.code);
    let stats = match (f.added, f.deleted) {
        (Some(a), Some(dl)) => format!("+{a} −{dl}"),
        _ => String::new(),
    };
    let sw = stats.width() as u16;
    // status letter on the right like VSCode, then +/- counts
    let letter_x = fr.right().saturating_sub(1);
    put(buf, letter_x, y, 1, &f.code.to_string(), bold(sc));
    let x0 = rx + if tree { depth * 2 + 2 } else { 0 };
    let pw = letter_x.saturating_sub(x0 + sw + 2);
    let mut name_style = fg(sc);
    if f.code == 'D' {
        name_style = name_style.add_modifier(Modifier::CROSSED_OUT);
    }
    let end = put_file(buf, x0, y, pw, &f.path, !tree, name_style, th);
    if let Some(o) = &f.orig {
        let o = o.rsplit('/').next().unwrap_or(o);
        put_trunc(buf, end + 1, y, (x0 + pw).saturating_sub(end + 1), &format!("← {o}"), fg(th.faint));
    }
    if sw > 0 {
        let sx = letter_x.saturating_sub(sw + 1);
        if let Some((a, dl)) = stats.split_once(' ') {
            put(buf, sx, y, sw, a, fg(th.green));
            put(buf, sx + a.width() as u16 + 1, y, sw, dl, fg(th.red));
        }
    }
    hits.push((fr, Hit::DetailFile(fi)));
}

// ---------------------------------------------------------------------------
// Diff
// ---------------------------------------------------------------------------

/// Bottom-right panel with VSCode-like tabs: CHANGES (diff) and OUTPUT (git log).
fn draw_diff(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, areas: &mut Areas) -> Option<(u16, u16)> {
    let mut inner = Rect { x: r.x + 1, y: r.y + 1, width: r.width.saturating_sub(2), height: r.height.saturating_sub(2) };
    if r.width < 20 {
        areas.diff_body = inner;
        return None;
    }
    // Open files, as tabs, above the text.
    if !app.ed_tabs.is_empty() && inner.height > 3 {
        draw_file_tabs(app, buf, row(inner, inner.y), th);
        inner.y += 1;
        inner.height -= 1;
    }
    areas.diff_body = inner;
    let y = r.y;
    let x = app.tabs_end;
    if app.show_editor() {
        return draw_editor(app, buf, r, inner, x, th, areas);
    }
    // Back to the file view.
    if app.editor.is_some() && r.width > 50 {
        let label = "☑ Patch";
        let bx = r.right().saturating_sub(label.width() as u16 + 20);
        button(app, buf, bx, y, label.width() as u16 + 2, label, Hit::EditorPatch, th);
    }
    let d = &app.diff;
    let (adds, dels) = d.lines.iter().fold((0, 0), |(a, b), l| match l.kind {
        DiffKind::Add => (a + 1, b),
        DiffKind::Del => (a, b + 1),
        _ => (a, b),
    });
    let right = if d.lines.is_empty() { String::new() } else { format!(" +{adds} −{dels} ") };
    let rw = right.width() as u16;
    if !d.title.is_empty() {
        put_trunc(buf, x, y, r.right().saturating_sub(x + rw + 7), &format!(" {} ", d.title), fg(th.dim));
    }
    if rw > 0 && r.width > rw + 4 {
        put(buf, r.right().saturating_sub(rw + 6), y, rw, &right, fg(th.dim));
    }

    if inner.height == 0 {
        return None;
    }
    let d = &app.diff;
    if d.target.is_none() {
        put(buf, inner.x + 1, inner.y, inner.width.saturating_sub(1), "Select a file to see its changes.", fg(th.faint));
        return None;
    }
    if let Some(e) = &d.error {
        put(buf, inner.x + 1, inner.y, inner.width.saturating_sub(1), &format!("Error: {e}"), fg(th.red));
        return None;
    }
    if d.lines.is_empty() {
        put(buf, inner.x + 1, inner.y, inner.width.saturating_sub(1), if d.loading { "Loading…" } else { "No changes (binary or identical)." }, fg(th.faint));
        return None;
    }
    let gutter = 11u16;
    let tw = inner.width.saturating_sub(gutter + 1);
    let h = inner.height as usize;
    let scroll = d.scroll.min(d.lines.len().saturating_sub(1));
    for (vi, l) in d.lines.iter().skip(scroll).take(h).enumerate() {
        let y = inner.y + vi as u16;
        let rr = row(inner, y);
        let num = |n: Option<u32>| n.map(|n| format!("{n:>4}")).unwrap_or_else(|| "    ".into());
        let text: String = l.text.replace('\t', "    ");
        let text = skip_cols(&text, d.hscroll);
        match l.kind {
            DiffKind::Meta => {
                let st = if l.text.starts_with("diff --git") { bold(th.fg) } else { fg(th.faint) };
                put_trunc(buf, rr.x + 1, y, rr.width.saturating_sub(1), &l.text, st);
            }
            DiffKind::Hunk => {
                bg(buf, rr, th.sel_dim);
                put_trunc(buf, rr.x + 1, y, rr.width.saturating_sub(1), &l.text, fg(th.cyan));
            }
            DiffKind::Add | DiffKind::Del | DiffKind::Ctx => {
                let (sign, bgc, sc) = match l.kind {
                    DiffKind::Add => ("+", Some(th.diff_add_bg), th.green),
                    DiffKind::Del => ("-", Some(th.diff_del_bg), th.red),
                    _ => (" ", None, th.fg),
                };
                if let Some(c) = bgc {
                    bg(buf, rr, c);
                }
                put(buf, rr.x, y, 4, &num(l.old), fg(th.faint));
                put(buf, rr.x + 5, y, 4, &num(l.new), fg(th.faint));
                put(buf, rr.x + gutter - 1, y, 1, sign, bold(sc));
                if l.spans.is_empty() {
                    let tc = if l.kind == DiffKind::Ctx { th.fg } else { sc };
                    put(buf, rr.x + gutter + 1, y, tw, &text, fg(tc));
                } else {
                    put_code(buf, rr.x + gutter + 1, y, tw, &l.text, &l.spans, d.hscroll, 4, l.kind == DiffKind::Del);
                }
            }
        }
    }
    scrollbar(buf, inner, d.lines.len(), scroll, th);
    if app.focus == Pane::Changes && inner.height > 1 && r.width > 60 && app.editor.is_some() {
        let hint = " x File view ";
        put(buf, r.right().saturating_sub(hint.width() as u16 + 2), r.bottom() - 1, hint.width() as u16, hint, fg(th.dim));
    }
    None
}

// ---------------------------------------------------------------------------
// Editor
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
/// The editor's file tabs: name (italic while it is a preview), ● when unsaved, ×.
fn draw_file_tabs(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) {
    fill(buf, r, Style::new().bg(th.sel_dim));
    let focused = app.focus == Pane::Changes;
    let cur = app.ed_tab;
    let names: Vec<String> = app.ed_tabs.iter().map(|t| t.path.rsplit('/').next().unwrap_or(&t.path).to_string()).collect();
    let labels: Vec<String> = app
        .ed_tabs
        .iter()
        .enumerate()
        .map(|(k, t)| {
            // Same name twice: add the folder or repository to tell them apart.
            let dup = names.iter().filter(|n| **n == names[k]).count() > 1;
            let mut l = names[k].clone();
            if dup {
                let dir = t.path.rsplit_once('/').map(|(d, _)| d.rsplit('/').next().unwrap_or(d)).unwrap_or("");
                let ws = app.workspace_name();
                let repo = app.repos.iter().find(|r| r.id == t.repo).map(|r| r.name.as_str()).unwrap_or(ws.as_str());
                let same_repo = app.ed_tabs.iter().zip(&names).filter(|(o, n)| **n == names[k] && o.repo == t.repo).count() > 1;
                l = format!("{l} · {}", if same_repo && !dir.is_empty() { dir } else { repo });
            }
            if t.src != "Working Tree" {
                l = format!("{l} ({})", t.src);
            }
            l
        })
        .collect();
    // Tab widths: " icon name ×"; scroll so the shown tab is visible.
    let icon_w = |p: &str| if icons::for_path(p).is_some() { 2 } else { 0 };
    let widths: Vec<u16> = labels.iter().zip(&app.ed_tabs).map(|(l, t)| 1 + icon_w(&t.path) + l.width() as u16 + 3).collect();
    let mut first = 0;
    while first < cur && widths[first..=cur].iter().sum::<u16>() > r.width {
        first += 1;
    }
    let mut x = r.x;
    for k in first..app.ed_tabs.len() {
        let w = widths[k];
        if x + w > r.right() {
            break;
        }
        let t = &app.ed_tabs[k];
        let tr = Rect { x, y: r.y, width: w, height: 1 };
        let active = k == cur;
        let hov = hovered(app, tr);
        let bgc = if active { th.bg } else if hov { th.hover } else { th.sel_dim };
        fill(buf, tr, Style::new().bg(bgc));
        if active {
            put(buf, x, r.y, 1, "▎", fg(if focused { th.accent } else { th.dim }));
        }
        let mut cx = x + 1;
        if let Some(ic) = icons::for_path(&t.path) {
            put(buf, cx, r.y, 1, ic.glyph, Style::new().fg(icon_color(ic, th)).bg(bgc));
            cx += 2;
        }
        let mut st = Style::new().bg(bgc).fg(if active { th.fg } else { th.dim });
        if active {
            st = st.add_modifier(Modifier::BOLD);
        }
        if !t.pinned {
            st = st.add_modifier(Modifier::ITALIC);
        }
        cx += put(buf, cx, r.y, w.saturating_sub(cx - x), &labels[k], st);
        let unsaved = app.unsaved(t.repo, &t.path);
        let close = Rect { x: cx + 1, y: r.y, width: 1, height: 1 };
        app.hits.push((tr, Hit::EdTab(k)));
        if unsaved && !hovered(app, close) {
            put(buf, cx + 1, r.y, 1, "●", Style::new().fg(th.yellow).bg(bgc));
        } else if active || hov {
            let cst = if hovered(app, close) { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { Style::new().fg(th.dim).bg(bgc) };
            put(buf, cx + 1, r.y, 1, "×", cst);
        }
        app.hits.push((close, Hit::EdTabClose(k)));
        x += w;
    }
    if first > 0 {
        put(buf, r.x, r.y, 1, "‹", Style::new().fg(th.dim).bg(th.sel_dim));
    }
}

fn draw_editor(app: &mut App, buf: &mut Buffer, r: Rect, inner: Rect, tabs_end: u16, th: &Theme, areas: &mut Areas) -> Option<(u16, u16)> {
    use crate::editor::{Mark, VRow, disp_col};
    let focused = app.focus == Pane::Changes;
    // Lines with review threads, when this is a file of the open request,
    // and the threads themselves, shown under their lines.
    let talk = app.pr_line_threads();
    let inline_w = app.editor.as_ref().map(|e| e.view_w as u16).filter(|w| *w > 20).unwrap_or(80);
    let inline = app.pr_inline_rows(inline_w);
    let threads: Vec<crate::forge::Thread> = app.repo().and_then(|r| app.pulls.get(&r.id)).and_then(|p| p.open.as_ref()).map(|rv| rv.threads.clone()).unwrap_or_default();
    let compose = app.compose.clone();
    let composing = app.editing == crate::app::Editing::Compose && focused;
    let mut inline_hits: Vec<(Rect, Hit)> = vec![];
    let mut compose_cursor = None;
    let ed = app.editor.as_mut()?;
    ed.set_notes(inline.iter().map(|(l, v)| (*l, v.len() as u16)).collect());
    ed.refresh_diff();
    ed.hl_pending = false;
    ed.hl_deadline = Some(std::time::Instant::now() + std::time::Duration::from_millis(30));
    // Title: path, state, language, versions; toggles and position on the right.
    let (adds, dels) = ed.stats();
    let ro = ed.readonly();
    // "vs Index" for the working tree, "Index vs HEAD", "a1b2c3d4 vs e5f6a7b8"…
    let versions = match ed.src {
        crate::editor::Rev::Work => format!("vs {}", ed.base_rev.label()),
        _ => format!("{} vs {}", ed.src.label(), ed.base_rev.label()),
    };
    let counts = if ed.repo == crate::explore::WORKSPACE { String::new() } else { format!(" +{adds} −{dels} ") };
    let right = format!("{counts} Ln {}, Col {} ", ed.row + 1, disp_col(&ed.lines[ed.row], ed.col, ed.tabw) + 1);
    let toggles = [
        (format!("{} Fold", if ed.fold { "☑" } else { "☐" }), Hit::EditorFold),
        (format!("{} Inline", if ed.inline { "☑" } else { "☐" }), Hit::EditorInline),
        ("☐ Patch".to_string(), Hit::EditorPatch),
    ];
    let tw: u16 = toggles.iter().map(|(l, _)| l.width() as u16 + 2).sum();
    let rw = right.width() as u16;
    // The title comes first: the toggles (also in the F9 menu) only when they fit.
    // The toggles come before the title details: the path gets truncated instead.
    let show_toggles = r.width.saturating_sub(tabs_end - r.x) > rw + tw + 20;
    let reserve = rw + 2 + if show_toggles { tw } else { 0 };
    let mut tx = tabs_end;
    let end = r.right().saturating_sub(reserve + 8);
    if app.repos.len() > 1 {
        if let Some(name) = app.repos.iter().find(|x| x.id == ed.repo).map(|x| x.name.clone()) {
            tx += put(buf, tx, r.y, end.saturating_sub(tx), &format!(" {name} ·"), fg(th.dim));
        }
    }
    tx += put_trunc(buf, tx, r.y, end.saturating_sub(tx), &format!(" {} ", ed.path), bold(th.fg));
    if ed.modified() {
        tx += put(buf, tx, r.y, end.saturating_sub(tx), "● ", bold(th.yellow));
    }
    if ed.disk_changed {
        tx += put(buf, tx, r.y, end.saturating_sub(tx), "⚠ changed on disk ", bold(th.red));
    }
    if ro {
        tx += put(buf, tx, r.y, end.saturating_sub(tx), "read-only ", bold(th.dim));
    }
    put_trunc(buf, tx, r.y, end.saturating_sub(tx), &format!("{} · {versions} ", ed.lang()), fg(th.dim));
    let mut toggle_rects = vec![];
    if show_toggles {
        let mut bx = r.right().saturating_sub(reserve + 7);
        for (label, hit) in toggles {
            let w = label.width() as u16 + 2;
            toggle_rects.push((Rect { x: bx, y: r.y, width: w, height: 1 }, label, hit));
            bx += w;
        }
    }
    if r.width > rw + 20 {
        put(buf, r.right().saturating_sub(rw + 8), r.y, rw, &right, fg(th.dim));
    }
    if inner.height == 0 || inner.width < 10 {
        return None;
    }
    let mut body = inner;
    let find_y = inner.bottom() - 1;
    if ed.find.is_some() && body.height > 1 {
        body.height -= 1;
    }
    let digits = ed.lines.len().max(ed.base.as_ref().map(|b| b.len()).unwrap_or(0)).to_string().len().max(3) as u16;
    // Actions for the change under the cursor, on its first row.
    let acts = crate::app::hunk_actions(ed);
    // Not on a change still being typed: buttons popping up would cover the text.
    let cur_hunk = if ed.base.is_some() && !acts.is_empty() { ed.hunk_at(ed.row).map(|k| ed.hunks[k]).filter(|h| !ed.fresh(h)) } else { None };
    let hunk_row = cur_hunk.map(|h| {
        let first_line = ed.line_vrow.get(h.new_start).copied().unwrap_or(ed.vrows.len());
        if ed.inline && !ed.fresh(&h) { first_line.saturating_sub(h.old_len) } else { first_line }
    });
    let mut hunk_btns: Vec<(Rect, &str, crate::app::HunkAct)> = vec![];
    let gutter = digits + 3;
    let text = Rect { x: body.x + gutter, y: body.y, width: body.width.saturating_sub(gutter + 1), height: body.height };
    ed.view_h = body.height as usize;
    ed.view_w = text.width as usize;
    ed.scroll = ed.scroll.min(ed.vrows.len().saturating_sub(1));
    let sel = ed.selection();
    let match_bg = theme::blend(th.yellow, th.bg, 0.62);
    let mut cursor = None;
    for vi in 0..body.height as usize {
        let v = ed.scroll + vi;
        let Some(vr) = ed.vrows.get(v).copied() else { break };
        let y = body.y + vi as u16;
        let rr = row(body, y);
        match vr {
            VRow::Line(i) => {
                let mark = ed.marks.get(i).copied().flatten();
                let tint = match mark {
                    Some(_) if ed.inline => Some(th.diff_add_bg),
                    _ if i == ed.row && focused => Some(th.hover),
                    _ => None,
                };
                if let Some(c) = tint {
                    bg(buf, Rect { width: rr.width.saturating_sub(1), ..rr }, c);
                }
                let nst = if i == ed.row { fg(th.fg) } else { fg(th.faint) };
                put(buf, body.x, y, digits, &format!("{:>w$}", i + 1, w = digits as usize), nst);
                let (glyph, c) = match mark {
                    Some(Mark::Added) => ("▎", th.green),
                    Some(Mark::Modified) => ("▎", th.blue),
                    None if (!ed.inline || ed.deleted_hidden.contains(&i)) && ed.deleted_above.contains(&i) => ("▔", th.red),
                    None => (" ", th.fg),
                };
                put(buf, body.x + digits + 1, y, 1, glyph, fg(c));
                if let Some(resolved) = talk.get(&(i + 1)) {
                    put(buf, body.x + digits, y, 1, if *resolved { "✓" } else { "●" }, bold(if *resolved { th.green } else { th.yellow }));
                }
                // Find matches and selection backgrounds.
                let line = ed.lines[i].clone();
                let col_of = |b: usize| disp_col(&line, line[..b].chars().count(), ed.tabw);
                let paint = |buf: &mut Buffer, x0: usize, x1: usize, c: Color| {
                    let (s, e) = (x0.max(ed.hscroll), x1.min(ed.hscroll + text.width as usize));
                    if s < e {
                        bg(buf, Rect { x: text.x + (s - ed.hscroll) as u16, y, width: (e - s) as u16, height: 1 }, c);
                    }
                };
                for (s, e) in if ed.find.is_some() { ed.matches_in(i) } else { vec![] } {
                    paint(buf, col_of(s), col_of(e), match_bg);
                }
                if let Some((s, e)) = sel {
                    if s.0 <= i && i <= e.0 {
                        let x0 = if i == s.0 { disp_col(&line, s.1, ed.tabw) } else { 0 };
                        let x1 = if i == e.0 { disp_col(&line, e.1, ed.tabw) } else { disp_col(&line, usize::MAX, ed.tabw) + 1 };
                        paint(buf, x0, x1, th.sel_bg);
                    }
                }
                let spans = ed.spans(i).to_vec();
                put_code(buf, text.x, y, text.width, &line, &spans, ed.hscroll, ed.tabw, false);
                if i == ed.row && focused && ed.find.is_none() {
                    let cx = disp_col(&line, ed.col, ed.tabw);
                    if cx >= ed.hscroll && cx < ed.hscroll + text.width as usize {
                        cursor = Some((text.x + (cx - ed.hscroll) as u16, y));
                    }
                }
            }
            VRow::Deleted(o) => {
                bg(buf, Rect { width: rr.width.saturating_sub(1), ..rr }, th.diff_del_bg);
                put(buf, body.x + digits + 1, y, 1, "−", bold(th.red));
                let line = ed.base.as_ref().and_then(|b| b.get(o)).cloned().unwrap_or_default();
                let spans = ed.base_spans(o).to_vec();
                put_code(buf, text.x, y, text.width, &line, &spans, ed.hscroll, ed.tabw, true);
            }
            VRow::Note(l, k) => {
                let Some(irow) = inline.get(&l).and_then(|v| v.get(k as usize)) else { continue };
                // A box under the line, indented past the gutter.
                let bx = Rect { x: text.x + 1, y, width: text.width.saturating_sub(2), height: 1 };
                bg(buf, bx, th.sel_dim);
                put(buf, bx.x, y, 1, "│", fg(th.accent));
                let x0 = bx.x + 2;
                let w = bx.width.saturating_sub(3);
                let btn = |buf: &mut Buffer, hits: &mut Vec<(Rect, Hit)>, x: u16, label: &str, a: crate::app::IAct| -> u16 {
                    let bw = label.width() as u16 + 2;
                    let r = Rect { x, y, width: bw, height: 1 };
                    put(buf, x, y, bw, &format!(" {label} "), Style::new().fg(th.fg).bg(th.sel_bg));
                    hits.push((r, Hit::Inline(a)));
                    bw + 1
                };
                let state = |t: &crate::forge::Thread| if !t.resolvable { ("○", th.dim) } else if t.resolved { ("✓", th.green) } else { ("●", th.yellow) };
                match irow {
                    crate::pulls::IRow::Folded(t) => {
                        let Some(tr) = threads.get(*t) else { continue };
                        let (m, c) = state(tr);
                        let first = tr.notes.first();
                        let mut x = x0;
                        x += put(buf, x, y, 2, "▸ ", fg(th.dim));
                        x += put(buf, x, y, 2, &format!("{m} "), bold(c));
                        x += put_trunc(buf, x, y, (x0 + w).saturating_sub(x), &format!("{} ", first.map(|n| n.author.as_str()).unwrap_or("")), bold(th.fg));
                        let more = tr.notes.len().saturating_sub(1);
                        let tail = if more > 0 { format!(" +{more}") } else { String::new() };
                        let body = first.and_then(|n| n.body.lines().find(|l| !l.trim().is_empty())).unwrap_or("");
                        put_trunc(buf, x, y, (x0 + w).saturating_sub(x + tail.width() as u16), body, fg(th.dim));
                        put(buf, (x0 + w).saturating_sub(tail.width() as u16), y, tail.width() as u16, &tail, fg(th.dim));
                        inline_hits.push((bx, Hit::Inline(crate::app::IAct::Toggle(*t))));
                    }
                    crate::pulls::IRow::Head(t) => {
                        let Some(tr) = threads.get(*t) else { continue };
                        let (m, c) = state(tr);
                        let mut x = x0;
                        x += put(buf, x, y, 2, "▾ ", fg(th.dim));
                        x += put(buf, x, y, 2, &format!("{m} "), bold(c));
                        let what = match (tr.resolvable, tr.resolved) {
                            (true, true) => "Resolved",
                            (true, false) => "Unresolved",
                            _ => "Comment",
                        };
                        let n = tr.notes.len();
                        put_trunc(buf, x, y, (x0 + w).saturating_sub(x), &format!("{what} · {n} comment{}", if n == 1 { "" } else { "s" }), fg(th.dim));
                        inline_hits.push((bx, Hit::Inline(crate::app::IAct::Toggle(*t))));
                    }
                    crate::pulls::IRow::Text(_, s, header) => {
                        put_trunc(buf, x0, y, w, s, if *header { bold(th.accent) } else { fg(th.fg) });
                    }
                    crate::pulls::IRow::Actions(t) => {
                        let Some(tr) = threads.get(*t) else { continue };
                        let mut x = x0;
                        x += btn(buf, &mut inline_hits, x, "↩ Reply", crate::app::IAct::Reply(*t));
                        if tr.resolvable {
                            x += btn(buf, &mut inline_hits, x, if tr.resolved { "↺ Reopen" } else { "✓ Resolve" }, crate::app::IAct::Resolve(*t));
                        }
                        btn(buf, &mut inline_hits, x, "▴ Hide", crate::app::IAct::Toggle(*t));
                    }
                    crate::pulls::IRow::Compose => {
                        let Some(c) = &compose else { continue };
                        let fr = Rect { x: x0, y, width: w, height: 1 };
                        let placeholder = if c.thread.is_some() { "Write a reply" } else { "Write a review comment" };
                        if let Some(pos) = input_line(buf, fr, &c.edit, placeholder, composing, th) {
                            compose_cursor = Some(pos);
                        }
                        inline_hits.push((fr, Hit::Inline(crate::app::IAct::Focus)));
                    }
                    crate::pulls::IRow::Hint => {
                        let mut x = x0;
                        x += btn(buf, &mut inline_hits, x, if compose.as_ref().is_some_and(|c| c.thread.is_some()) { "↩ Reply" } else { "💬 Comment" }, crate::app::IAct::Send);
                        x += btn(buf, &mut inline_hits, x, "Cancel", crate::app::IAct::Cancel);
                        put_trunc(buf, x, y, (x0 + w).saturating_sub(x), "Enter sends · Esc cancels", fg(th.faint));
                    }
                }
            }
            VRow::Fold(_, len) => {
                bg(buf, Rect { width: rr.width.saturating_sub(1), ..rr }, th.sel_dim);
                put(buf, body.x, y, digits + 2, &format!("{:>w$}", "⋯", w = digits as usize), fg(th.faint));
                let label = format!("{len} unchanged lines   click to show · Alt+C shows all");
                put_trunc(buf, text.x, y, text.width, &label, fg(th.dim));
            }
        }
        if hunk_row == Some(v) && focused {
            let mut bx = text.right();
            for a in acts.iter().rev() {
                let label = match a {
                    crate::app::HunkAct::Stage => "+ Stage",
                    crate::app::HunkAct::Unstage => "− Unstage",
                    crate::app::HunkAct::Revert => "↶ Revert",
                };
                let w = label.width() as u16 + 2;
                bx = bx.saturating_sub(w + 1);
                hunk_btns.push((Rect { x: bx, y, width: w, height: 1 }, label, *a));
            }
        }
    }
    // Scrollbar with change markers (overview ruler).
    let total = ed.vrows.len();
    scrollbar(buf, body, total, ed.scroll, th);
    let h = body.height as usize;
    if total > h && h > 2 {
        let x = body.right() - 1;
        for (v, vr) in ed.vrows.iter().enumerate() {
            let c = match vr {
                VRow::Deleted(_) => th.red,
                VRow::Line(i) => match ed.marks.get(*i).copied().flatten() {
                    Some(Mark::Added) => th.green,
                    Some(Mark::Modified) => th.blue,
                    None => continue,
                },
                VRow::Fold(..) => continue,
                VRow::Note(..) => th.accent,
            };
            if let Some(cell) = buf.cell_mut(Position { x, y: body.y + (v * h / total) as u16 }) {
                cell.set_fg(c);
                if cell.symbol() == " " {
                    cell.set_symbol("▕");
                }
            }
        }
    }
    // Find bar.
    if let Some(f) = &ed.find {
        let rr = row(inner, find_y);
        bg(buf, rr, th.input_bg);
        let n = ed.match_count();
        let label = " Find: ";
        let mut x = rr.x + put(buf, rr.x, find_y, rr.width, label, bold(th.accent));
        let stat = if ed.find_query.is_empty() { String::new() } else if n == 0 { " No results ".into() } else { format!(" {n} matches ") };
        let help = "  Enter/↓ next · ↑ prev · Esc close ";
        let qw = rr.width.saturating_sub(label.width() as u16 + stat.width() as u16 + help.width() as u16).max(10);
        put_trunc(buf, x, find_y, qw, &f.text(), fg(th.fg));
        cursor = Some((x + (f.cursor_x() as u16).min(qw.saturating_sub(1)), find_y));
        x += qw;
        x += put(buf, x, find_y, rr.right().saturating_sub(x), &stat, if n == 0 && !ed.find_query.is_empty() { bold(th.red) } else { fg(th.dim) });
        put(buf, x, find_y, rr.right().saturating_sub(x), help, fg(th.faint));
    }
    ed.hl_deadline = None;
    areas.editor_text = text;
    app.hits.push((Rect { x: body.x, width: body.width.saturating_sub(1), ..body }, Hit::EditorText));
    // Threads under lines: their buttons win over the text.
    for (r, h) in inline_hits {
        app.hits.push((r, h));
    }
    for (rect, label, a) in hunk_btns {
        let st = if hovered(app, rect) { Style::new().fg(th.on_accent).bg(th.accent).add_modifier(Modifier::BOLD) } else { Style::new().fg(th.fg).bg(th.sel_bg).add_modifier(Modifier::BOLD) };
        fill(buf, rect, st);
        put(buf, rect.x + 1, rect.y, rect.width.saturating_sub(2), label, st);
        app.hits.push((rect, Hit::EditorHunk(a)));
    }
    for (rect, label, hit) in toggle_rects {
        let st = if hovered(app, rect) { Style::new().fg(th.fg).bg(th.hover) } else { fg(th.dim) };
        fill(buf, rect, st);
        put(buf, rect.x + 1, rect.y, rect.width.saturating_sub(2), &label, st);
        app.hits.push((rect, hit));
    }
    if composing {
        return compose_cursor;
    }
    cursor.filter(|_| focused)
}

fn draw_output(app: &mut App, buf: &mut Buffer, r: Rect, inner: Rect, tabs_end: u16, th: &Theme) {
    // Toolbar on the border, right side
    let y = r.y;
    let btns: [(String, OutBtn); 3] = [
        (format!("{} Background", if app.out.verbose { "☑" } else { "☐" }), OutBtn::Verbose),
        (format!("{} Follow", if app.out.follow { "☑" } else { "☐" }), OutBtn::Follow),
        ("Clear".into(), OutBtn::Clear),
    ];
    let total: u16 = btns.iter().map(|(l, _)| l.width() as u16 + 3).sum();
    if r.right() > tabs_end + total + 6 {
        let mut bx = r.right() - total - 5;
        for (l, b) in btns {
            bx += button(app, buf, bx, y, r.right().saturating_sub(bx + 1), &l, Hit::Out(b), th) + 1;
        }
    }
    if inner.height == 0 {
        return;
    }
    let o = &app.out;
    if o.lines.is_empty() {
        let msg = if o.verbose { "No git commands yet." } else { "No git commands yet. Actions you run (commit, push, checkout…) and failures appear here; tick Background to see refreshes too." };
        for (i, l) in wrap(msg, inner.width.saturating_sub(2) as usize).iter().enumerate().take(inner.height as usize) {
            put(buf, inner.x + 1, inner.y + i as u16, inner.width.saturating_sub(1), l, fg(th.faint));
        }
        return;
    }
    let h = inner.height as usize;
    let max = o.lines.len().saturating_sub(h);
    let scroll = if o.follow { max } else { o.scroll.min(max) };
    let sel = o.sel.map(|(a, b)| (a.min(b), a.max(b)));
    LIST.set(Some(inner));
    for (vi, l) in o.lines.iter().skip(scroll).take(h).enumerate() {
        let yy = inner.y + vi as u16;
        let rr = row(inner, yy);
        let w = rr.width.saturating_sub(1);
        let selected = sel.is_some_and(|(a, b)| (a..=b).contains(&(scroll + vi)));
        if selected {
            bg(buf, Rect { width: rr.width.saturating_sub(1), ..rr }, th.sel_bg);
        }
        match l.kind {
            OutKind::Ok | OutKind::Failed | OutKind::Background => {
                let (icon, cmd_style) = match l.kind {
                    OutKind::Ok => ("✓", bold(th.fg)),
                    OutKind::Failed => ("✗", bold(th.red)),
                    _ => ("·", fg(th.faint)),
                };
                let icon_style = match l.kind {
                    OutKind::Ok => bold(th.green),
                    OutKind::Failed => bold(th.red),
                    _ => fg(th.faint),
                };
                if l.kind == OutKind::Failed && !selected {
                    bg(buf, rr, th.diff_del_bg);
                }
                let mut x = rr.x + 1;
                x += put(buf, x, yy, w, &l.time, fg(th.faint)) + 1;
                x += put(buf, x, yy, 2, icon, icon_style) + 1;
                x += put_fixed(buf, x, yy, 16.min(rr.right().saturating_sub(x)), &l.repo, fg(th.accent)) + 1;
                let mw = l.meta.width() as u16;
                let cmd_w = rr.right().saturating_sub(x + mw + 2);
                put_trunc(buf, x, yy, cmd_w, &l.text, cmd_style);
                put(buf, rr.right().saturating_sub(mw + 1), yy, mw, &l.meta, fg(if l.kind == OutKind::Failed { th.red } else { th.faint }));
            }
            OutKind::Stdout | OutKind::Stderr | OutKind::StderrFailed => {
                let st = match l.kind {
                    OutKind::Stdout => fg(th.fg),
                    OutKind::Stderr => fg(th.dim),
                    _ => fg(th.red),
                };
                put_trunc(buf, rr.x + 4, yy, rr.width.saturating_sub(5), &l.text.replace('\t', "    "), st);
            }
        }
    }
    app.out.scroll = scroll;
    app.hits.push((Rect { width: inner.width.saturating_sub(1), ..inner }, Hit::OutputBody));
    scrollbar(buf, inner, app.out.lines.len(), scroll, th);
}

// ---------------------------------------------------------------------------
// Explorer, Search, Terminal
// ---------------------------------------------------------------------------

/// Keep row `sel` on screen in a list of height `h`.
fn follow(sel: usize, scroll: usize, h: usize, total: usize) -> usize {
    let mut s = scroll.min(total.saturating_sub(h));
    if h > 0 {
        if sel < s {
            s = sel;
        } else if sel >= s + h {
            s = sel + 1 - h;
        }
    }
    s
}

fn draw_explorer(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) -> Option<(u16, u16)> {
    let repo_mode = app.explorer.repo_mode;
    let title = if repo_mode { app.repo().map(|rp| format!("· {}", rp.name)).unwrap_or_default() } else { format!("· {}", app.workspace_name()) };
    // The switch shows the mode in use; clicking it (or w) changes it.
    let switch = if repo_mode { "⎇ Repository" } else { "▤ Workspace" };
    let inner = pane_box(app, buf, r, &title, "", th);
    if !border_button(app, buf, r, switch, Hit::ExpMode, th) {
        border_button(app, buf, r, if repo_mode { "⎇" } else { "▤" }, Hit::ExpMode, th);
    }
    if inner.height == 0 || inner.width < 6 {
        return None;
    }
    app.ensure_explorer();
    let focused = app.focus == Pane::Explorer;
    let list = Rect { x: inner.x, width: inner.width.saturating_sub(1), ..inner };
    let e = &app.explorer;
    if e.rows.is_empty() {
        let msg = match (&e.error, e.loading) {
            (Some(err), _) => err.clone(),
            (None, true) => "Loading…".into(),
            _ => "No files.".into(),
        };
        put_trunc(buf, list.x + 1, list.y, list.width.saturating_sub(1), &msg, fg(if e.error.is_some() { th.red } else { th.faint }));
        return None;
    }
    // Status letter per file (workspace paths), and the folders holding changes.
    let mut codes: std::collections::HashMap<String, char> = Default::default();
    let mut changed_dirs: std::collections::HashSet<String> = Default::default();
    let mut branches: std::collections::HashMap<u64, String> = Default::default();
    {
        for rp in &app.repos {
            let Some(st) = &rp.status else { continue };
            if let Some(b) = &st.branch {
                branches.insert(rp.id, b.clone());
            }
            for f in st.staged.iter().chain(&st.unstaged) {
                codes.insert(e.workspace_path(rp.id, &f.path), f.code);
            }
            for f in &st.conflicts {
                codes.insert(e.workspace_path(rp.id, &f.path), '!');
            }
        }
        for p in codes.keys() {
            let mut end = 0;
            while let Some(i) = p[end..].find('/') {
                end += i;
                changed_dirs.insert(p[..end].to_string());
                end += 1;
            }
        }
    }
    let h = list.height as usize;
    let total = e.rows.len();
    let scroll = follow(e.sel, e.scroll, h, total);
    app.explorer.scroll = scroll;
    LIST.set(Some(list));
    let e = &app.explorer;
    let sel = e.sel;
    let mut hits = vec![];
    for (vi, ri) in (scroll..total).enumerate().take(h) {
        let yy = list.y + vi as u16;
        let rr = row(list, yy);
        if ri == sel && focused {
            bg(buf, rr, th.sel_bg);
        } else if ri == sel {
            bg(buf, rr, th.sel_dim);
        } else if hovered(app, rr) {
            bg(buf, rr, th.hover);
        }
        hits.push((rr, Hit::ExpRow(ri)));
        match &e.rows[ri] {
            crate::tree::FRow::Dir { path, label, depth } => {
                let x = rr.x + 1 + depth * 2;
                let open = e.open.contains(path);
                let end = put_folder(buf, x, yy, rr.right().saturating_sub(x + 2), label, !open, th);
                // A repository: its branch beside the name.
                if let Some(b) = e.mount_at(path).and_then(|id| branches.get(&id)) {
                    let room = rr.right().saturating_sub(end + 4);
                    if room > 3 {
                        put_trunc(buf, end + 1, yy, room, &format!("⎇ {b}"), fg(th.faint));
                    }
                }
                if changed_dirs.contains(path) && end + 2 < rr.right() {
                    put(buf, rr.right() - 2, yy, 1, "●", fg(th.dim));
                }
            }
            crate::tree::FRow::File { idx, depth } => {
                let path = &e.files[*idx];
                let x = rr.x + 3 + depth * 2;
                let code = codes.get(path).copied();
                let name_st = match code {
                    Some(c) => fg(theme::status_color(c)),
                    None => fg(th.fg),
                };
                put_file(buf, x, yy, rr.right().saturating_sub(x + 3), path, false, name_st, th);
                if let Some(c) = code {
                    put(buf, rr.right() - 2, yy, 1, &c.to_string(), bold(theme::status_color(c)));
                }
            }
        }
    }
    app.hits.extend(hits);
    scrollbar(buf, inner, total, scroll, th);
    None
}

/// Highlight the selected chars `cols` of `line`, drawn at x with `hs` columns
/// scrolled away. A selection past the line's end shows one cell (its newline).
fn paint_selection(buf: &mut Buffer, x: u16, y: u16, w: u16, line: &str, hs: usize, cols: (usize, usize), th: &Theme) {
    let width_to = |n: usize| -> usize { line.chars().take(n).map(|c| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)).sum() };
    let len = line.chars().count();
    let a = width_to(cols.0);
    let b = width_to(cols.1.min(len)) + usize::from(cols.1 > len);
    for cx in a.max(hs)..b {
        let px = cx - hs;
        if px >= w as usize {
            break;
        }
        if let Some(cell) = buf.cell_mut((x + px as u16, y)) {
            cell.set_bg(th.sel_bg);
        }
    }
}

/// A one-line input with a placeholder. Returns the cursor when `focused`.
fn input_line(buf: &mut Buffer, r: Rect, edit: &crate::widgets::TextEdit, placeholder: &str, focused: bool, th: &Theme) -> Option<(u16, u16)> {
    fill(buf, r, Style::new().bg(th.input_bg).fg(th.fg));
    if focused {
        put(buf, r.x, r.y, 1, "▏", fg(th.accent));
    }
    let txt = edit.text();
    if txt.is_empty() {
        put_trunc(buf, r.x + 1, r.y, r.width.saturating_sub(1), placeholder, fg(th.faint));
        return focused.then_some((r.x + 1, r.y));
    }
    let cx = edit.cursor_x() as u16;
    let hs = (cx + 2).saturating_sub(r.width.saturating_sub(1));
    put(buf, r.x + 1, r.y, r.width.saturating_sub(1), &skip_cols(&txt, hs as usize), fg(th.fg));
    if let Some(cols) = edit.selected_cols(0) {
        paint_selection(buf, r.x + 1, r.y, r.width.saturating_sub(1), &txt, hs as usize, cols, th);
    }
    focused.then_some((r.x + 1 + cx - hs, r.y))
}

fn draw_search(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) -> Option<(u16, u16)> {
    use crate::explore::{SField, SRow};
    let inner = pane_box(app, buf, r, "", "", th);
    if inner.height < 3 || inner.width < 16 {
        return None;
    }
    let focused = app.focus == Pane::Search;
    let mut cursor = None;
    let w = inner.width.saturating_sub(1);
    // Query field with the option toggles inside, like VSCode.
    let opts = [("Aa", app.search.case, "Match Case (Alt+C)"), ("ab", app.search.word, "Whole Word (Alt+W)"), (".*", app.search.regex, "Regular Expression (Alt+R)")];
    let ow = opts.len() as u16 * 3;
    let qr = Rect { x: inner.x + 1, y: inner.y, width: w.saturating_sub(1 + ow), height: 1 };
    let foc_q = focused && app.search.field == Some(SField::Query);
    cursor = cursor.or(input_line(buf, qr, &app.search.query, "Search", foc_q, th));
    app.hits.push((qr, Hit::SearchField(SField::Query)));
    let mut ox = qr.right();
    for (i, (label, on, _)) in opts.iter().enumerate() {
        let orr = Rect { x: ox, y: inner.y, width: 3, height: 1 };
        let st = if *on {
            Style::new().fg(th.on_accent).bg(th.accent).add_modifier(Modifier::BOLD)
        } else if hovered(app, orr) {
            Style::new().fg(th.fg).bg(th.hover)
        } else {
            Style::new().fg(th.dim).bg(th.input_bg)
        };
        put(buf, ox, inner.y, 3, &format!("{label} "), st);
        app.hits.push((orr, Hit::SearchOpt(i as u8)));
        ox += 3;
    }
    let ir = Rect { x: inner.x + 1, y: inner.y + 1, width: w.saturating_sub(1), height: 1 };
    let foc_i = focused && app.search.field == Some(SField::Include);
    cursor = cursor.or(input_line(buf, ir, &app.search.include, "files to include: *.rs, src/**, !*.md", foc_i, th));
    app.hits.push((ir, Hit::SearchField(SField::Include)));
    // Summary line, with the scope toggle.
    let sy = inner.y + 2;
    let s = &app.search;
    let (summary, sst) = if let Some(e) = &s.error {
        (e.lines().next().unwrap_or("").to_string(), fg(th.red))
    } else if s.running {
        ("Searching…".into(), fg(th.dim))
    } else if s.query.text().is_empty() {
        (String::new(), fg(th.dim))
    } else if s.total == 0 {
        ("No results.".into(), fg(th.dim))
    } else {
        let files = s.results.len();
        let more = if s.truncated { "+" } else { "" };
        (format!("{}{more} result{} in {files} file{}", s.total, if s.total == 1 { "" } else { "s" }, if files == 1 { "" } else { "s" }), fg(th.dim))
    };
    // Right side: tree or list, collapse or expand all, all repositories.
    let wide = w > 60;
    let has = !s.results.is_empty();
    let view = match (s.tree, wide) {
        (true, true) => "≡ List",
        (false, true) => "⊢ Tree",
        (true, false) => "≡",
        (false, false) => "⊢",
    };
    let fold = match (s.all_collapsed(), wide) {
        (true, true) => "⊞ Expand",
        (false, true) => "⊟ Collapse",
        (true, false) => "⊞",
        (false, false) => "⊟",
    };
    let scope = match (s.all, wide) {
        (true, true) => "☑ All repos",
        (false, true) => "☐ All repos",
        (true, false) => "☑ All",
        (false, false) => "☐ All",
    };
    let mut btns: Vec<(&str, Hit)> = vec![];
    if has {
        btns.push((view, Hit::SearchOpt(4)));
        btns.push((fold, Hit::SearchOpt(5)));
    }
    btns.push((scope, Hit::SearchOpt(3)));
    let bw: u16 = btns.iter().map(|(l, _)| l.width() as u16 + 2).sum::<u16>() + btns.len() as u16 - 1;
    put_trunc(buf, inner.x + 1, sy, w.saturating_sub(bw + 2), &summary, sst);
    if w > bw + 6 {
        let mut sx = inner.x + w - bw;
        for (l, h) in btns {
            sx += button(app, buf, sx, sy, l.width() as u16 + 2, l, h, th) + 1;
        }
    }
    // Results.
    let list = Rect { x: inner.x, y: inner.y + 3, width: w, height: inner.height - 3 };
    let total = app.search.rows.len();
    let h = list.height as usize;
    let scroll = follow(app.search.sel, app.search.scroll, h, total);
    app.search.scroll = scroll;
    LIST.set(Some(list));
    let s = &app.search;
    let mut hits = vec![];
    let hl = Style::new().fg(th.fg).bg(theme::blend(th.yellow, th.bg, 0.45)).add_modifier(Modifier::BOLD);
    for (vi, ri) in (scroll..total).enumerate().take(h) {
        let yy = list.y + vi as u16;
        let rr = row(list, yy);
        let is_sel = ri == s.sel && focused && s.field.is_none();
        if is_sel {
            bg(buf, rr, th.sel_bg);
        } else if ri == s.sel {
            bg(buf, rr, th.sel_dim);
        } else if hovered(app, rr) {
            bg(buf, rr, th.hover);
        }
        hits.push((rr, Hit::SearchRow(ri)));
        match s.rows[ri].clone() {
            SRow::Repo(fi) => {
                put_trunc(buf, rr.x + 1, yy, rr.width.saturating_sub(1), &s.results[fi].repo_name, bold(th.accent));
            }
            SRow::Dir(_, _, label, depth) => {
                let x = rr.x + 1 + depth * 2;
                let collapsed = matches!(s.rows.get(ri + 1), None | Some(SRow::Repo(_))) || match &s.rows[ri + 1] {
                    SRow::Dir(.., d) | SRow::File(_, d) | SRow::Match(.., d) => *d <= depth,
                    _ => true,
                };
                put_folder(buf, x, yy, rr.right().saturating_sub(x + 1), &label, collapsed, th);
            }
            SRow::File(fi, depth) => {
                let f = &s.results[fi];
                let collapsed = s.collapsed.contains(&(f.repo, f.path.clone()));
                let x = rr.x + 1 + depth * 2;
                put(buf, x, yy, 1, if collapsed { "›" } else { "⌄" }, fg(th.dim));
                let n = format!("{}", f.matches.len());
                let nw = n.width() as u16 + 2;
                // In the tree the folders are above; in the list the folder follows the name.
                put_file(buf, x + 2, yy, rr.right().saturating_sub(x + 3 + nw), &f.path, !s.tree, fg(th.fg), th);
                put(buf, rr.right().saturating_sub(nw), yy, nw, &format!(" {n} "), Style::new().fg(th.fg).bg(th.sel_dim));
            }
            SRow::Match(fi, mi, depth) => {
                let m = &s.results[fi].matches[mi];
                let x0 = rr.x + 3 + depth * 2;
                let lw = rr.right().saturating_sub(x0 + 1 + WIDER.get()) as usize;
                // Leading blanks off; start a little before the first match if it is far.
                let lead = m.text.len() - m.text.trim_start().len();
                let first = m.ranges.first().map(|r| r.0).unwrap_or(lead);
                let mut start = lead;
                if m.text[lead..first.max(lead)].width() + 8 > lw {
                    let mut b = first.saturating_sub(12);
                    while !m.text.is_char_boundary(b) {
                        b -= 1;
                    }
                    start = b.max(lead);
                }
                let mut x = x0;
                if start > lead {
                    x += put(buf, x, yy, 1, "…", fg(th.faint));
                }
                let mut pos = start;
                let end_x = rr.right().saturating_sub(1);
                let mut pieces: Vec<(usize, usize, bool)> = vec![];
                for &(a, b) in &m.ranges {
                    let (a, b) = (a.max(pos), b.max(pos));
                    if a > pos {
                        pieces.push((pos, a, false));
                    }
                    if b > a {
                        pieces.push((a, b, true));
                    }
                    pos = b;
                }
                pieces.push((pos, m.text.len(), false));
                for (a, b, on) in pieces {
                    if x >= end_x {
                        break;
                    }
                    let t = m.text[a..b].replace('\t', " ");
                    x += put_trunc(buf, x, yy, end_x - x, &t, if on { hl } else { fg(th.dim) });
                }
            }
        }
    }
    app.hits.extend(hits);
    scrollbar(buf, Rect { width: inner.width, ..list }, total, scroll, th);
    if !focused {
        cursor = None;
    }
    cursor
}

/// A button on a pane's top border, left of its ×; returns false when it does not fit.
fn border_button(app: &mut App, buf: &mut Buffer, r: Rect, label: &str, hit: Hit, th: &Theme) -> bool {
    let w = label.width() as u16 + 2;
    let end = r.right().saturating_sub(9);
    if app.tabs_end + w + 4 >= end {
        return false;
    }
    let br = Rect { x: end - w, y: r.y, width: w, height: 1 };
    let st = if hovered(app, br) { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { fg(th.dim) };
    put(buf, br.x, br.y, w, &format!(" {label} "), st);
    app.hits.push((br, hit));
    true
}

/// TERMINAL (shells, listed on the right when there are several) and AGENTS
/// (the one agent of the workspace).
fn draw_sessions(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, p: Pane) -> Option<(u16, u16)> {
    let agents = p == Pane::Agents;
    let configured = agents && app.configured_agent().is_some();
    let suffix = match app.sessions(p).current() {
        Some(s) if agents => format!("· {} · {}", s.title, crate::app::short_home(&s.dir)),
        Some(s) => format!("· {}", s.title),
        None => String::new(),
    };
    // Room for the border button.
    let button = if agents { (configured || !app.agents.list.is_empty()).then_some("⇄ Change agent") } else { Some("+ New") };
    let inner = pane_box(app, buf, r, &suffix, button.unwrap_or(""), th);
    if let Some(label) = button {
        border_button(app, buf, r, label, if agents { Hit::AgentChange } else { Hit::SessNew(p) }, th);
    }
    if inner.width < 4 || inner.height < 2 {
        return None;
    }
    if agents && app.agents.list.is_empty() {
        app.ensure_session(p, inner.height, inner.width);
        if app.agents.list.is_empty() {
            draw_launcher(app, buf, inner, th);
            return None;
        }
    }
    // Several shells: their list on the right, VSCode style.
    let mut area = inner;
    if !agents && app.shells.list.len() > 1 {
        let longest = app.shells.list.iter().map(|s| s.title.width()).max().unwrap_or(4) as u16;
        let lw = (longest + 5).clamp(12, (inner.width / 3).max(12));
        if inner.width > lw + 20 {
            area.width = inner.width - lw - 1;
            let list = Rect { x: area.right() + 1, width: lw, ..inner };
            for y in inner.y..inner.bottom() {
                put(buf, area.right(), y, 1, "│", fg(th.border));
            }
            draw_session_list(app, buf, list, th, p);
        }
    }
    app.ensure_session(p, area.height, area.width);
    app.hits.push((area, Hit::TermText(p, area.x, area.y)));
    let focused = app.focus == p;
    let s = app.sessions(p).current()?;
    if let Some(e) = &s.error {
        put(buf, area.x + 1, area.y, area.width.saturating_sub(2), e, fg(th.red));
        let msg = " Enter tries again ";
        put(buf, area.x, area.bottom() - 1, area.width, msg, Style::new().fg(th.on_accent).bg(th.accent));
        return None;
    }
    let what = if agents { s.title.clone() } else { "The shell".into() };
    draw_vt(s.term.as_ref()?, buf, area, th, focused, &what)
}

/// The shells, one per line: click to switch, × to close.
fn draw_session_list(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, p: Pane) {
    let focused = app.focus == p;
    let cur = app.sessions(p).active;
    let rows: Vec<(String, bool)> = app.sessions(p).list.iter().map(|s| (s.title.clone(), s.exited())).collect();
    let scroll = cur.saturating_sub(r.height.saturating_sub(1) as usize);
    for (k, (title, exited)) in rows.iter().enumerate().skip(scroll) {
        let y = r.y + (k - scroll) as u16;
        if y >= r.bottom() {
            break;
        }
        let row = Rect { x: r.x, y, width: r.width, height: 1 };
        let active = k == cur;
        let hov = hovered(app, row);
        if active {
            bg(buf, row, if focused { th.sel_bg } else { th.sel_dim });
        } else if hov {
            bg(buf, row, th.hover);
        }
        let mut st = fg(if active { th.fg } else { th.dim });
        if active {
            st = st.add_modifier(Modifier::BOLD);
        }
        if *exited {
            st = st.add_modifier(Modifier::ITALIC | Modifier::DIM);
        }
        put(buf, r.x + 1, y, r.width.saturating_sub(4), title, st);
        app.hits.push((row, Hit::SessTab(p, k)));
        let close = Rect { x: r.right().saturating_sub(2), y, width: 1, height: 1 };
        if active || hov {
            let cst = if hovered(app, close) { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { fg(th.dim) };
            put(buf, close.x, y, 1, "×", cst);
        }
        app.hits.push((close, Hit::SessClose(p, k)));
    }
}

/// AGENTS with no session yet: the agents that can be started.
fn draw_launcher(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) {
    let agents = crate::sessions::agents();
    let sel = app.agents.launcher.min(agents.len().saturating_sub(1));
    let focused = app.focus == Pane::Agents;
    let mut y = r.y;
    // A configured agent that is not installed (any more).
    if let Some(a) = app.configured_agent() {
        put(buf, r.x + 1, y, r.width.saturating_sub(2), &format!("{} is not installed: pick another agent, or install it.", a.name), fg(th.yellow));
        y += 1;
    }
    put(buf, r.x + 1, y, r.width.saturating_sub(2), "Which coding agent do you use?", bold(th.fg));
    y += 2;
    let name_w = agents.iter().map(|a| a.name.width()).max().unwrap_or(0) as u16 + 3;
    let cmd_of = |a: &crate::sessions::Agent| crate::sessions::split_command(&a.command).into_iter().next().unwrap_or_default();
    let cmd_w = agents.iter().map(|a| cmd_of(a).width()).max().unwrap_or(0) as u16 + 3;
    for (k, a) in agents.iter().enumerate() {
        if y >= r.bottom() {
            return;
        }
        let row = Rect { x: r.x, y, width: r.width, height: 1 };
        let hov = hovered(app, row);
        if k == sel && focused {
            bg(buf, row, th.sel_bg);
        } else if hov || k == sel {
            bg(buf, row, th.hover);
        }
        app.hits.push((row, Hit::Launch(k)));
        let cmd = cmd_of(a);
        let found = crate::sessions::find_program(&cmd).is_some();
        put(buf, r.x + 1, y, 2, if k == sel { "▸" } else { " " }, fg(th.accent));
        put(buf, r.x + 3, y, name_w, &a.name, if found { bold(th.fg) } else { fg(th.dim) });
        let mut x = r.x + 3 + name_w;
        put(buf, x, y, r.right().saturating_sub(x), &cmd, fg(th.dim));
        x += cmd_w;
        let (mark, c) = if found { ("● installed", th.green) } else { ("not found", th.faint) };
        put(buf, x, y, r.right().saturating_sub(x), mark, fg(c));
        y += 1;
    }
    y += 1;
    let note = "revisor remembers it and starts it here, in the workspace folder, every time; \
                ⇄ Change agent (or right-click) switches. It is your own CLI, run as a terminal would run it. \
                Ctrl+click a file:line in its output to open it; the files it changes get a ✦ in Source Control. \
                Others: [[agents]] in config.toml.";
    let w = r.width.saturating_sub(2) as usize;
    let mut line = String::new();
    for word in note.split_whitespace() {
        if !line.is_empty() && line.width() + 1 + word.width() > w {
            if y >= r.bottom() {
                return;
            }
            put(buf, r.x + 1, y, w as u16, &line, fg(th.faint));
            y += 1;
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() && y < r.bottom() {
        put(buf, r.x + 1, y, w as u16, &line, fg(th.faint));
    }
}

/// Draw a vt100 screen; returns the cursor when the view has the focus.
fn draw_vt(t: &crate::term::Terminal, buf: &mut Buffer, inner: Rect, th: &Theme, focused: bool, what: &str) -> Option<(u16, u16)> {
    let scr = t.parser.screen();
    let conv = |c: vt100::Color, dflt: Color| match c {
        vt100::Color::Default => dflt,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    };
    for row in 0..inner.height {
        for col in 0..inner.width {
            let Some(cell) = scr.cell(row, col) else { continue };
            if cell.is_wide_continuation() {
                continue;
            }
            let (mut f, mut b) = (conv(cell.fgcolor(), th.fg), conv(cell.bgcolor(), th.bg));
            if cell.inverse() {
                std::mem::swap(&mut f, &mut b);
            }
            let mut st = Style::new().fg(f).bg(b);
            if cell.bold() {
                st = st.add_modifier(Modifier::BOLD);
            }
            if cell.italic() {
                st = st.add_modifier(Modifier::ITALIC);
            }
            if cell.underline() {
                st = st.add_modifier(Modifier::UNDERLINED);
            }
            if cell.dim() {
                st = st.add_modifier(Modifier::DIM);
            }
            if t.is_selected(row, col) {
                st = st.bg(th.sel_bg);
            }
            let text = if cell.has_contents() { cell.contents() } else { " " };
            put(buf, inner.x + col, inner.y + row, if cell.is_wide() { 2 } else { 1 }, text, st);
        }
    }
    if t.exited {
        let msg = format!(" {what} exited · Enter starts it again · Alt+W closes ");
        put(buf, inner.x, inner.bottom() - 1, inner.width, &msg, Style::new().fg(th.on_accent).bg(th.accent));
        return None;
    }
    if t.scrolled > 0 {
        let msg = format!(" ↑ {} lines back · scroll down or type to return ", t.scrolled);
        let w = (msg.width() as u16).min(inner.width);
        put(buf, inner.right() - w, inner.y, w, &msg, Style::new().fg(th.on_accent).bg(th.accent));
        return None;
    }
    if focused && !scr.hide_cursor() {
        let (cy, cx) = scr.cursor_position();
        if cy < inner.height && cx < inner.width {
            return Some((inner.x + cx, inner.y + cy));
        }
    }
    None
}


// ---------------------------------------------------------------------------
// Status bar (zellij style)
// ---------------------------------------------------------------------------

fn draw_status(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) {
    fill(buf, r, Style::new().bg(th.popup_bg).fg(th.fg));
    let (mode, mc) = match app.mode {
        Mode::Normal => (" NORMAL ", th.mode_normal),
        Mode::Resize => (" RESIZE ", th.mode_resize),
        Mode::Pane => (" PANE ", th.accent),
    };
    let mut x = r.x;
    x += put(buf, x, r.y, r.width, mode, Style::new().fg(th.bg).bg(mc).add_modifier(Modifier::BOLD));
    x += 1;
    // Like zellij: in normal mode only the modes and a few entries; a mode
    // shows its own keys. Pane actions live in the menu (m / F9), all keys in F1.
    use crate::app::BarAct as B;
    let modes = [("Ctrl+p", "Pane", Some(B::PaneMode)), ("Ctrl+n", "Resize", Some(B::ResizeMode))];
    let mut hints: Vec<(&str, &str, Option<B>)> = vec![];
    match (app.mode, app.editing) {
        (Mode::Pane, _) => hints.extend([
            ("a", "Add view", None),
            ("HJKL", "Move view", None),
            ("x", "Close", Some(B::Close)),
            ("s", "Side bar", Some(B::SideBar)),
            ("z", "Zoom", Some(B::Zoom)),
            ("hjkl", "Focus", None),
            ("Esc", "Done", Some(B::Done)),
        ]),
        (Mode::Resize, _) if app.focus == Pane::Graph => hints.extend([("hjkl", "Border", None), ("+ -", "Grow", None), ("c", COL_NAMES[app.col_target], None), ("< >", "Width", None), ("Esc", "Done", Some(B::Done))]),
        (Mode::Resize, _) => hints.extend([("hjkl", "Move border", None), ("+ -", "Grow/Shrink", None), ("Tab", "Pane", None), ("c", "Graph columns", None), ("Esc", "Done", Some(B::Done))]),
        (_, Editing::Message) => hints.extend([("Ctrl+Enter", "Commit", None), ("Esc", "Done", None)]),
        (_, Editing::Find) => hints.extend([("Enter", "Next", None), ("↑", "Prev", None), ("Esc", "Close", None)]),
        (_, Editing::Compose) => hints.extend([("Enter", "Send comment", None), ("Esc", "Cancel", None)]),
        _ if app.editor_focused() => {
            if app.editor.as_ref().is_some_and(|e| !e.readonly()) {
                hints.push(("Ctrl+S", "Save", Some(B::Save)));
            }
            hints.push(("F9", "Menu", Some(B::Menu)));
            hints.extend(modes);
        }
        _ => {
            hints.push(("m", "Menu", Some(B::Menu)));
            hints.extend(modes);
            hints.extend([("F1", "Help", Some(B::Help)), ("q", "Quit", Some(B::Quit))]);
        }
    }
    // Right side first so hints get truncated, not the message.
    let mut right_w = 0;
    let msg: Option<(String, Style)> = if let Some(t) = &app.toast {
        Some((t.text.clone(), if t.error { bold(th.red) } else { fg(th.green) }))
    } else {
        let busy: Vec<String> = app.repos.iter().flat_map(|rp| rp.busy.iter().map(move |b| format!("{b} ({})", rp.name))).collect();
        if busy.is_empty() { None } else { Some((format!("{} {}", SPINNER[app.spinner % SPINNER.len()], busy.join(", ")), fg(th.accent))) }
    };
    let msg = msg.or_else(|| {
        if app.update_running {
            Some((format!("{} Updating revisor…", SPINNER[app.spinner % SPINNER.len()]), fg(th.accent)))
        } else {
            None
        }
    });
    if let Some((m, st)) = msg {
        let w = (m.width() as u16 + 2).min(r.width / 2);
        right_w = w;
        put_trunc(buf, r.right() - w, r.y, w - 1, &m, st);
    }
    let limit = r.right().saturating_sub(right_w + 1);
    for (k, l, act) in hints {
        let need = (k.width() + l.width() + 4) as u16;
        if x + need > limit {
            break;
        }
        let rect = Rect { x, y: r.y, width: need, height: 1 };
        let hov = act.is_some() && hovered(app, rect);
        x += put(buf, x, r.y, need, &format!(" {k} "), Style::new().fg(th.fg).bg(if hov { th.hover } else { th.sel_dim }).add_modifier(Modifier::BOLD));
        x += put(buf, x, r.y, need, &format!(" {l} "), if hov { Style::new().fg(th.fg).bg(th.hover) } else { fg(th.dim) });
        if let Some(a) = act {
            app.hits.push((rect, Hit::Bar(a)));
        }
    }
}

// ---------------------------------------------------------------------------
// Popups
// ---------------------------------------------------------------------------

fn shadow_box(buf: &mut Buffer, r: Rect, th: &Theme) {
    fill(buf, r, Style::new().bg(th.popup_bg).fg(th.fg));
}

fn draw_menu(app: &mut App, buf: &mut Buffer, area: Rect, th: &Theme) {
    let Some(m) = &app.menu else { return };
    let w = m.width().min(area.width);
    let max_h = area.height.saturating_sub(2).max(3);
    let h = (m.items.len() as u16 + 2).min(max_h);
    let x = m.x.min(area.right().saturating_sub(w));
    let y = if m.y + h > area.bottom() { m.y.saturating_sub(h + 1).max(area.y) } else { m.y };
    let r = Rect { x, y, width: w, height: h };
    shadow_box(buf, r, th);
    let title = m.title.clone().unwrap_or_default();
    let inner = frame_box(buf, r, &title, "", true, th);
    let vis = inner.height as usize;
    let mut scroll = m.scroll;
    if m.sel >= scroll + vis {
        scroll = m.sel + 1 - vis;
    }
    if m.sel < scroll {
        scroll = m.sel;
    }
    let items: Vec<(String, String, bool, Option<bool>, bool)> = m.items.iter().map(|i| (i.label.clone(), i.hint.clone(), i.enabled, i.checked, i.is_sep())).collect();
    let sel = m.sel;
    let numbered = m.numbered();
    app.hits.push((r, Hit::MenuArea));
    for (vi, (i, (label, hint, enabled, checked, sep))) in items.iter().enumerate().skip(scroll).take(vis).enumerate() {
        let yy = inner.y + vi as u16;
        let rr = row(inner, yy);
        if *sep {
            for xx in rr.x..rr.right() {
                put(buf, xx, yy, 1, "─", fg(th.border));
            }
            continue;
        }
        let st = if i == sel && *enabled {
            fill(buf, rr, Style::new().bg(th.accent));
            Style::new().fg(th.on_accent).bg(th.accent)
        } else if *enabled {
            fg(th.fg)
        } else {
            fg(th.faint)
        };
        match checked {
            Some(true) => {
                put(buf, rr.x + 1, yy, 1, "✓", st);
            }
            _ => {
                if let Some(n) = numbered.iter().position(|k| *k == i) {
                    put(buf, rr.x + 1, yy, 1, &(n + 1).to_string(), if i == sel { st } else { fg(th.faint) });
                }
            }
        }
        let hw = hint.width() as u16;
        put_trunc(buf, rr.x + 3, yy, rr.width.saturating_sub(4 + hw + 1), label, st);
        if hw > 0 {
            put(buf, rr.right().saturating_sub(hw + 1), yy, hw, hint, if i == sel { st } else { fg(th.faint) });
        }
        if *enabled {
            app.hits.push((rr, Hit::MenuItem(i)));
        }
    }
    if let Some(m) = &mut app.menu {
        m.scroll = scroll;
    }
}

fn dialog_layout(d: &Dialog, area: Rect) -> (Rect, Vec<String>) {
    let w = 72.min(area.width.saturating_sub(4)).max(30.min(area.width));
    let msg = wrap(&d.message, w.saturating_sub(4) as usize);
    let msg_h = msg.len().min(area.height.saturating_sub(10) as usize) as u16;
    let h = (2 + 1 + msg_h + 1 + d.fields.len() as u16 + if d.fields.is_empty() { 0 } else { 1 } + 1 + 1).min(area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 3;
    (Rect { x, y, width: w, height: h }, msg)
}

fn draw_dialog(app: &mut App, buf: &mut Buffer, area: Rect, th: &Theme) -> Option<(u16, u16)> {
    let d = app.dialog.as_ref()?;
    let (r, msg) = dialog_layout(d, area);
    // dim the background
    buf.set_style(area, Style::new().fg(th.faint));
    shadow_box(buf, r, th);
    let inner = frame_box(buf, r, &d.title, "", true, th);
    app.hits.push((r, Hit::DialogArea));
    let mut y = inner.y + 1;
    let x = inner.x + 1;
    let w = inner.width.saturating_sub(2);
    for l in &msg {
        if y >= inner.bottom().saturating_sub(2) {
            break;
        }
        put(buf, x, y, w, l, fg(th.fg));
        y += 1;
    }
    if !d.fields.is_empty() {
        y += 1;
    }
    let mut cursor = None;
    let focus = d.focus;
    let label_w = d
        .fields
        .iter()
        .map(|f| match f {
            Field::Text { label, .. } | Field::Select { label, .. } => label.width() as u16 + 2,
            Field::Check { .. } => 0,
        })
        .max()
        .unwrap_or(0);
    let mut field_hits = vec![];
    for (i, f) in d.fields.iter().enumerate() {
        if y >= inner.bottom().saturating_sub(1) {
            break;
        }
        let foc = i == focus;
        let fr = Rect { x, y, width: w, height: 1 };
        match f {
            Field::Text { label, edit, placeholder } => {
                put(buf, x, y, label_w, &format!("{label}:"), if foc { bold(th.accent) } else { fg(th.dim) });
                let ir = Rect { x: x + label_w, y, width: w.saturating_sub(label_w), height: 1 };
                fill(buf, ir, Style::new().bg(th.input_bg).fg(th.fg));
                let txt = edit.text();
                if txt.is_empty() && !foc {
                    put(buf, ir.x + 1, y, ir.width.saturating_sub(1), placeholder, fg(th.faint));
                } else {
                    let cx = edit.cursor_x() as u16;
                    let hs = (cx + 2).saturating_sub(ir.width);
                    put(buf, ir.x + 1, y, ir.width.saturating_sub(1), &skip_cols(&txt, hs as usize), fg(th.fg));
                    if foc {
                        cursor = Some((ir.x + 1 + cx - hs, y));
                    }
                }
            }
            Field::Check { label, checked } => {
                let st = if foc { bold(th.accent) } else { fg(th.fg) };
                put(buf, x, y, w, &format!("{} {label}", if *checked { "☑" } else { "☐" }), st);
            }
            Field::Select { label, options, sel } => {
                put(buf, x, y, label_w, &format!("{label}:"), if foc { bold(th.accent) } else { fg(th.dim) });
                let opt = options.get(*sel).cloned().unwrap_or_default();
                let st = if foc { Style::new().fg(th.fg).bg(th.input_bg).add_modifier(Modifier::BOLD) } else { Style::new().fg(th.fg).bg(th.input_bg) };
                put_trunc(buf, x + label_w, y, w.saturating_sub(label_w), &format!(" ‹ {opt} › "), st);
            }
        }
        field_hits.push((fr, Hit::DialogField(i)));
        y += 1;
    }
    // Buttons
    let by = inner.bottom().saturating_sub(1);
    let ok_label = format!("  {}  ", d.ok_label);
    let cancel = d.cancel;
    let d_cancel_label = d.cancel_label.clone();
    let danger = d.danger;
    let ok_focus = focus == d.ok_index();
    let cancel_focus = focus == d.ok_index() + 1;
    let ow = ok_label.width() as u16;
    let cw = if cancel { 10 } else { 0 };
    let mut bx = inner.right().saturating_sub(ow + cw + 2);
    let okr = Rect { x: bx, y: by, width: ow, height: 1 };
    let okc = if danger { th.red } else { th.accent };
    let mut st = Style::new().fg(if danger { Color::Rgb(255, 255, 255) } else { th.on_accent }).bg(okc).add_modifier(Modifier::BOLD);
    if ok_focus || hovered(app, okr) {
        st = st.add_modifier(Modifier::UNDERLINED);
    }
    fill(buf, okr, st);
    put(buf, bx, by, ow, &ok_label, st);
    bx += ow + 1;
    app.hits.extend(field_hits);
    app.hits.push((okr, Hit::DialogBtn(true)));
    if cancel {
        let cr = Rect { x: bx, y: by, width: 10, height: 1 };
        let mut st = Style::new().fg(th.fg).bg(th.sel_dim);
        if cancel_focus || hovered(app, cr) {
            st = st.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        }
        fill(buf, cr, st);
        put(buf, bx + 1, by, 8, &format!("{:^8}", d_cancel_label), st);
        app.hits.push((cr, Hit::DialogBtn(false)));
    }
    if !ok_focus && !cancel_focus { cursor } else { None }
}

/// The Settings panel: one row per setting with its value, and a warning
/// under it when something would stop it from working.
fn draw_settings(app: &mut App, buf: &mut Buffer, area: Rect, th: &Theme) {
    let sel = app.settings.unwrap_or(0);
    let warns: Vec<Option<String>> = (0..crate::app::SETTINGS.len()).map(|i| app.setting_warning(i)).collect();
    let rows = warns.iter().map(|w| 1 + w.is_some() as u16).sum::<u16>();
    let w = area.width.saturating_sub(4).min(86);
    let h = (rows + 5).min(area.height.saturating_sub(2));
    let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height.saturating_sub(h)) / 3, width: w, height: h };
    app.areas.settings = r;
    shadow_box(buf, r, th);
    frame_box(buf, r, "Settings", "", true, th);
    app.hits.push((r, Hit::SettingsArea));
    let inner = Rect { x: r.x + 2, width: r.width.saturating_sub(4), ..r };
    let label_w = 22u16;
    let mut y = r.y + 2;
    for (i, name) in crate::app::SETTINGS.iter().enumerate() {
        let hgt = 1 + warns[i].is_some() as u16;
        if y + hgt > r.bottom().saturating_sub(2) {
            break;
        }
        let row = Rect { x: r.x + 1, y, width: r.width.saturating_sub(2), height: hgt };
        let on = i == sel;
        let hov = hovered(app, row);
        let bgc = if on { th.sel_bg } else if hov { th.hover } else { th.popup_bg };
        fill(buf, row, Style::new().bg(bgc));
        if on {
            for k in 0..hgt {
                put(buf, r.x + 1, y + k, 1, "▌", fg(th.accent));
            }
        }
        put(buf, inner.x, y, label_w, name, Style::new().fg(th.fg).bg(bgc).add_modifier(Modifier::BOLD));
        let val = app.setting_value(i);
        put_trunc(buf, inner.x + label_w, y, inner.width.saturating_sub(label_w + 2), &val, Style::new().fg(th.accent).bg(bgc));
        put(buf, inner.right().saturating_sub(1), y, 1, "›", Style::new().fg(th.dim).bg(bgc));
        if let Some(wn) = &warns[i] {
            put_trunc(buf, inner.x + label_w, y + 1, inner.width.saturating_sub(label_w), &format!("⚠ {wn}"), Style::new().fg(th.yellow).bg(bgc));
        }
        app.hits.push((row, Hit::Setting(i)));
        y += hgt;
    }
    let path = crate::theme::config_dir().join("config.toml");
    let home = std::env::var("HOME").unwrap_or_default();
    let mut p = path.to_string_lossy().to_string();
    if !home.is_empty() && p.starts_with(&home) {
        p = format!("~{}", &p[home.len()..]);
    }
    put_trunc(buf, inner.x, r.bottom() - 2, inner.width, &p, fg(th.faint));
}

fn draw_help(app: &mut App, buf: &mut Buffer, area: Rect, th: &Theme) {
    let sections: &[(&str, &[(&str, &str)])] = &[
        ("Global", &[
            ("1-9  (Alt+1-9 anywhere)", "Go to tab 1-9 (Workspace, Changes, Reviews…)"),
            ("click + · right-click a tab", "New tab · add a view, rename, reset, move, close"),
            ("Tab / Shift+Tab", "Cycle pane focus"),
            ("Alt+arrows", "Move focus between panes (zellij style)"),
            ("Ctrl+p", "Pane mode: add/move/close views, side bar, zoom"),
            ("Ctrl+b", "Show / hide the side bar (Repos + Source)"),
            ("Ctrl+n", "Resize mode: hjkl/arrows move borders, +/- grow"),
            ("Alt+= / Alt+-", "Grow / shrink focused pane"),
            ("Alt+f, z", "Toggle fullscreen pane"),
            ("[ ]  Alt+p / Alt+n", "Previous / next repository"),
            ("f p P S", "Fetch / Pull / Push / Sync active repo"),
            ("R", "Refresh everything"),
            ("i", "Write commit message"),
            ("O", "Git OUTPUT panel (every git command, errors)"),
            (",  or ⚙ Settings (tab bar)", "Settings: theme, icons, agent, editor, tabs, updates"),
            ("T / I", "Color theme / file icon theme (live preview)"),
            ("U", "Check for updates / update revisor"),
            ("v", "File lists: tree or list"),
            ("m . Menu F9, right-click", "Context menu (1-9 or first letter picks)"),
            ("q, Ctrl+c", "Quit"),
        ]),
        ("Function keys (htop style)", &[
            ("F1 / F2 / F3", "Help / Commit message / Find"),
            ("F4", "Tree or list view"),
            ("F5", "Refresh everything"),
            ("F6", "Branches menu"),
            ("F7 / F8", "Pull / Push"),
            ("F9", "Context menu"),
            ("F10", "Quit"),
        ]),
        ("File view (select a file; Enter or e focuses it)", &[
            ("Ctrl+S / Esc / Ctrl+W", "Save / back to the list / close"),
            ("Alt+N / Alt+P", "Next / previous change, then the next changed file in any repo"),
            ("Alt+S / Alt+U / Alt+R", "Stage / unstage / revert the change at the cursor"),
            ("Alt+C / Alt+D / Alt+X", "Collapse unchanged regions / inline diff / show as patch"),
            ("e  (read-only views)", "Edit the working copy (staged files and commits are read-only)"),
            ("Ctrl+Z / Ctrl+Y", "Undo / redo"),
            ("Ctrl+C X V / Ctrl+A", "Copy, cut, paste (line when nothing selected) / select all"),
            ("Ctrl+D / Ctrl+K / Alt+↑↓", "Duplicate / cut / move line"),
            ("Tab / Shift+Tab", "Indent / outdent"),
            ("Ctrl+F, F3 / Ctrl+G", "Find, next match / go to line"),
            ("Ctrl+O, E in Source Control", "Open in external editor (config: editor = \"micro\")"),
        ]),
        ("Source Control", &[
            ("Ctrl+Enter, Ctrl+s", "Commit (Alt+Enter too)"),
            ("Enter / e", "Open the file and focus it (selecting already shows it)"),
            ("Space / s", "Stage or unstage (file, folder or group)"),
            ("h / l", "Collapse / expand folder (h on a file: parent)"),
            ("d", "Discard changes"),
            ("a / u", "Stage all / unstage all"),
            ("c", "Primary action (Commit / Sync / Publish)"),
        ]),
        ("Git Graph", &[
            ("Enter / l, Esc / h", "Expand / close commit details"),
            ("J / K  (l when open)", "Next / previous changed file, Enter opens its diff"),
            ("y", "Copy commit hash"),
            ("o", "Checkout branch or commit"),
            ("b / t", "Create branch / tag here"),
            ("r", "Toggle remote branches"),
            ("c", "Compact rows (no connector line between commits)"),
            ("/  n  N", "Find, next, previous"),
            ("double-click label", "Checkout branch"),
        ]),
        ("Editor, patch view", &[("e / Enter", "Edit the file at this line"), ("j/k  { }", "Scroll / previous, next hunk")]),
        ("Pull Requests", &[("Enter", "Open a request · a file's diff · fold a thread"), ("Space", "Mark the file reviewed"), ("a / x", "Reply in the thread · resolve or reopen it"), ("c", "Comment on the request"), ("m", "Menu: approve, request changes, open in browser"), ("Esc", "Back to the list"), ("Alt+M in a file", "New thread under the selected lines, written in place"), ("click a thread in a file", "Fold or unfold it; Reply / Resolve under it")]),
        ("Output", &[("drag / double-click", "Select lines / a command and its output (copies)"), ("y, Ctrl+c", "Copy the selection"), ("m", "Menu: copy last command, copy all, background, clear")]),
        ("Files", &[("w", "Whole workspace / active repository"), ("right-click", "New, cut/copy/paste, rename, delete, copy path"), ("Enter / Space", "Open the file (Enter focuses it) or a folder"), ("h / l", "Close / open folder"), (".  -", "Reveal the open file / close all folders"), ("/", "Search")]),
        ("Search", &[("type", "Search as you type in every repository"), ("Alt+C / W / R / A", "Match case / whole word / regex / all repos"), ("Tab", "Files to include (*.rs, src/**, !*.md)"), ("↓ Enter, n N", "Results, open / next, previous match"), ("v  -", "Tree or list / collapse or expand all")]),
        ("Editor tabs", &[("Ctrl+PgUp/PgDn, Alt+, Alt+.", "Previous / next file"), ("Ctrl+W, click ×", "Close the file"), ("italic tab", "Preview: the next file opened replaces it; edit it or double-click to keep it")]),
        ("Terminal · Agents", &[("keys go to the program", "Alt+1-9 and Alt+arrows leave it"), ("Alt+N  Alt+W", "Terminal: new shell / close it"), ("Alt+,  Alt+.", "Terminal: previous / next shell"), ("drag", "Select text and copy it"), ("Ctrl+click", "Open a file:line or URL from the output"), ("Alt+A in the Editor", "Comment the selected lines for the agent"), ("right-click Agents", "Restart / change the agent, connect it to revisor (MCP)"), ("✦ Generate on the commit box", "The agent writes the commit message (right-click: its rules)"), ("Shift+PgUp/PgDn, wheel", "Scroll back")]),
        ("Pane (Ctrl+p)", &[("a  x", "Add a view / close the focused one"), ("HJKL", "Move the focused view to that side"), ("s  z", "Side bar / zoom"), ("hjkl", "Move focus")]),
        ("Resize (Ctrl+n)", &[("hjkl / arrows, + -", "Move borders, grow / shrink pane"), ("c  < >  0", "Graph column: pick, narrow / widen, reset")]),
        ("Mouse", &[("click / right-click", "Select / context menu"), ("drag borders", "Resize panes"), ("drag a tab", "Move a view: onto tabs, a side, or a screen edge"), ("_ on a border", "Fold the group in place (click it to open)"), ("drag │ in graph header", "Resize columns (2×click reset, right-click hide)"), ("wheel", "Scroll (Alt+wheel: a page)"), ("trackpad, Shift+wheel", "Scroll sideways"), ("drag a scrollbar", "Scroll fast to any point")]),
    ];
    // Two columns when there is room: Global on the left, the rest on the right.
    let two = area.width >= 130;
    let sec_lines = |(_, v): &(&str, &[(&str, &str)])| v.len() + 2;
    // Two columns: split where both columns are closest in length.
    let split = if two {
        let total: usize = sections.iter().map(sec_lines).sum();
        let mut acc = 0;
        let mut best = (usize::MAX, 1);
        for k in 1..sections.len() {
            acc += sec_lines(&sections[k - 1]);
            let longest = acc.max(total - acc);
            if longest < best.0 {
                best = (longest, k);
            }
        }
        best.1
    } else {
        sections.len()
    };
    let (left, right) = sections.split_at(split);
    let col_lines = |secs: &[(&str, &[(&str, &str)])]| secs.iter().map(sec_lines).sum::<usize>().saturating_sub(1);
    let lines = col_lines(left).max(col_lines(right)) as u16;
    let colw: u16 = if two { (area.width.saturating_sub(7) / 2).min(84) } else { 76 };
    let w = (if two { colw * 2 + 3 } else { colw + 2 }).min(area.width.saturating_sub(2));
    let h = (lines + 2).min(area.height);
    let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height.saturating_sub(h)) / 2, width: w, height: h };
    shadow_box(buf, r, th);
    let more = lines > h.saturating_sub(2);
    let hint = if more { "j/k scroll · any other key closes" } else { "any key to close" };
    let inner = frame_box(buf, r, "revisor — Keyboard & Mouse", hint, true, th);
    app.hits.push((r, Hit::Help));
    app.help_scroll = app.help_scroll.min(lines.saturating_sub(inner.height));
    let skip = app.help_scroll as i32;
    for (ci, secs) in [left, right].into_iter().enumerate() {
        let x0 = inner.x + ci as u16 * (colw + 1);
        let cw = if two { colw } else { inner.width };
        let mut row = -skip;
        for (title, items) in secs {
            let at = |row: i32| (row >= 0 && row < inner.height as i32).then(|| inner.y + row as u16);
            if let Some(y) = at(row) {
                put(buf, x0 + 1, y, cw, title, bold(th.accent));
            }
            row += 1;
            for (k, d) in *items {
                if let Some(y) = at(row) {
                    put(buf, x0 + 2, y, 24, k, bold(th.fg));
                    put_trunc(buf, x0 + 27, y, cw.saturating_sub(28), d, fg(th.dim));
                }
                row += 1;
            }
            row += 1;
        }
    }
    if more {
        scrollbar(buf, inner, lines as usize, app.help_scroll as usize, th);
    }
}
