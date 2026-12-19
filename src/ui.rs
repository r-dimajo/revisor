//! Rendering. Everything is painted straight into the buffer so that every
//! clickable thing can register a precise hit rectangle for the mouse.

use crate::app::{App, Areas, Bottom, COL_NAMES, DRow, DiffKind, Editing, Hit, Mode, OutBtn, OutKind, Pane, ScmBtn, ScmRow, Split, StateBtn, Tool, UNCOMMITTED};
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

/// Like `put` but ends with an ellipsis when the text does not fit.
fn put_trunc(buf: &mut Buffer, x: u16, y: u16, maxw: u16, s: &str, style: Style) -> u16 {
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
fn pane_box(app: &mut App, buf: &mut Buffer, r: Rect, n: u8, title: &str, right: &str, focused: bool, th: &Theme) -> Rect {
    // "×" in the top-right corner hides the pane (its number brings it back).
    let right = if right.is_empty() { "×".to_string() } else { format!("{right}  ×") };
    let inner = frame_box(buf, r, &format!("{n} {title}"), &right, focused, th);
    if r.width > 30 && app.maximized.is_none() {
        let x = r.right().saturating_sub(4);
        let close = Rect { x, y: r.y, width: 3, height: 1 };
        let st = if hovered(app, close) { Style::new().fg(th.fg).bg(th.hover).add_modifier(Modifier::BOLD) } else { fg(th.dim) };
        put(buf, x, r.y, 3, " × ", st);
        app.hits.push((close, Hit::HidePane(n)));
    }
    if r.width > 8 {
        let badge = Rect { x: r.x + 2, y: r.y, width: 3, height: 1 };
        let st = if focused { Style::new().fg(th.on_accent).bg(th.accent).add_modifier(Modifier::BOLD) } else { Style::new().fg(th.fg).bg(th.sel_dim).add_modifier(Modifier::BOLD) };
        put(buf, badge.x, badge.y, 3, &format!(" {n} "), st);
        app.hits.push((badge, Hit::Section(n)));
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

fn scrollbar(buf: &mut Buffer, r: Rect, total: usize, offset: usize, th: &Theme) {
    let h = r.height as usize;
    if total <= h || h == 0 {
        return;
    }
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

fn compute_areas(app: &App, area: Rect) -> Areas {
    let mut a = Areas::default();
    let main = Rect { height: area.height.saturating_sub(1), ..area };
    a.main = main;
    a.status = Rect { y: area.bottom().saturating_sub(1), height: 1, ..area };
    if let Some(p) = app.maximized {
        match p {
            Pane::Repos => a.repos = main,
            Pane::Scm => a.scm = main,
            Pane::Graph => a.graph = main,
            Pane::Diff => a.diff = main,
        }
        return a;
    }
    [a.repos, a.scm, a.graph, a.diff] = pane_rects(app, main);
    a.right = a.graph.union(a.diff);
    a
}

/// Where each visible pane goes (Repositories, Source Control, Graph, Changes),
/// ignoring zoom. Hidden panes get an empty rectangle and their neighbours grow.
pub fn pane_rects(app: &App, main: Rect) -> [Rect; 4] {
    let v = |p| app.visible(p);
    let has_left = v(Pane::Repos) || v(Pane::Scm);
    let has_right = v(Pane::Graph) || v(Pane::Diff);
    let (left, right) = match (has_left, has_right) {
        (true, true) => {
            let side_w = ((main.width as f32 * app.side).round() as u16).clamp(20.min(main.width), main.width.saturating_sub(30).max(20.min(main.width)));
            (Rect { width: side_w, ..main }, Rect { x: main.x + side_w, width: main.width - side_w, ..main })
        }
        (true, false) => (main, Rect::default()),
        _ => (Rect::default(), main),
    };
    let (mut repos, mut scm) = (Rect::default(), Rect::default());
    match (v(Pane::Repos), v(Pane::Scm)) {
        (true, true) => {
            let rh = ((left.height as f32 * app.repos_h).round() as u16).clamp(3.min(left.height), left.height.saturating_sub(6).max(3.min(left.height)));
            repos = Rect { height: rh, ..left };
            scm = Rect { y: left.y + rh, height: left.height - rh, ..left };
        }
        (true, false) => repos = left,
        (false, true) => scm = left,
        _ => {}
    }
    let (mut graph, mut diff) = (Rect::default(), Rect::default());
    match (v(Pane::Graph), v(Pane::Diff)) {
        (true, true) if app.beside => {
            let dw = ((right.width as f32 * app.diff_w).round() as u16).clamp(20.min(right.width), right.width.saturating_sub(20).max(20.min(right.width)));
            graph = Rect { width: right.width - dw, ..right };
            diff = Rect { x: right.x + right.width - dw, width: dw, ..right };
        }
        (true, true) => {
            let gh = ((right.height as f32 * (1.0 - app.diff_h)).round() as u16).clamp(5.min(right.height), right.height.saturating_sub(3).max(5.min(right.height)));
            graph = Rect { height: gh, ..right };
            diff = Rect { y: right.y + gh, height: right.height - gh, ..right };
        }
        (true, false) => graph = right,
        (false, true) => diff = right,
        _ => {}
    }
    [repos, scm, graph, diff]
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let th = theme::t();
    let area = f.area();
    app.hits.clear();
    let buf = f.buffer_mut();
    fill(buf, area, Style::new().bg(th.bg).fg(th.fg));
    let mut a = compute_areas(app, area);
    for (r, p) in [(a.repos, Pane::Repos), (a.scm, Pane::Scm), (a.graph, Pane::Graph), (a.diff, Pane::Diff)] {
        if r.width > 0 && r.height > 0 {
            app.hits.push((r, Hit::Pane(p)));
        }
    }
    app.areas = a;
    let mut cursor: Option<(u16, u16)> = None;
    if a.repos.area() > 0 {
        draw_repos(app, buf, a.repos, &th);
    }
    if a.scm.area() > 0 {
        cursor = cursor.or(draw_scm(app, buf, a.scm, &th, &mut a));
    }
    if a.graph.area() > 0 {
        cursor = cursor.or(draw_graph(app, buf, a.graph, &th, &mut a));
    }
    if a.diff.area() > 0 {
        cursor = cursor.or(draw_diff(app, buf, a.diff, &th, &mut a));
    }
    app.areas = a;
    // Splitters (drag the borders with the mouse).
    if app.maximized.is_none() {
        let m = a.main;
        let left = a.repos.union(a.scm);
        // Only the borders between two visible panes can be dragged.
        let side = (left.area() > 0 && a.right.area() > 0).then(|| Rect { x: left.right().saturating_sub(1), y: m.y, width: 1, height: m.height });
        let repos_scm = (a.repos.area() > 0 && a.scm.area() > 0).then(|| Rect { x: a.repos.x, y: a.repos.bottom().saturating_sub(1), width: a.repos.width, height: 1 });
        let graph_diff = (a.graph.area() > 0 && a.diff.area() > 0).then(|| {
            if app.beside {
                Rect { x: a.graph.right().saturating_sub(1), y: a.graph.y, width: 1, height: a.graph.height }
            } else {
                Rect { x: a.graph.x, y: a.graph.bottom().saturating_sub(1), width: a.graph.width, height: 1 }
            }
        });
        for (r, s) in [(side, Split::Side), (repos_scm, Split::ReposScm), (graph_diff, Split::GraphDiff)] {
            let Some(r) = r else { continue };
            // A little wider than the border line, to be easy to grab.
            // Only the border line itself: the row below is the next pane's title
            // (tabs, toggles), which must stay clickable.
            app.hits.push((r, Hit::Splitter(s)));
            if app.drag == Some(s) {
                buf.set_style(r, fg(th.accent));
            }
        }
    }
    draw_status(app, buf, a.status, &th);
    if app.help {
        draw_help(app, buf, area, &th);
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

// ---------------------------------------------------------------------------
// Repositories
// ---------------------------------------------------------------------------

fn draw_repos(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme) {
    let focused = app.focus == Pane::Repos;
    let inner = pane_box(app, buf, r, 1, "REPOSITORIES", &format!("{}", app.repos.len()), focused, th);
    if inner.height == 0 {
        return;
    }
    let h = inner.height as usize;
    let n = app.repos.len();
    let scroll = app.repos_scroll.min((n + 1).saturating_sub(h));
    app.repos_scroll = scroll;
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
    let title = match app.repo() {
        Some(rp) => format!("SOURCE CONTROL · {}", rp.name),
        None => "SOURCE CONTROL".into(),
    };
    let inner = pane_box(app, buf, r, 2, &title, "", focused, th);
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
        }
        if editing {
            cursor = Some((input.x + 1 + cx - hs, input.y + (msg.row - first) as u16));
        }
    }
    let msg_rect = Rect { x: input.x + 1, width: input.width.saturating_sub(1), ..input };
    areas.msg_box = msg_rect;
    app.hits.push((boxr, Hit::MsgBox));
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
                let count = format!(" {} ", st.group(g).len());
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
                let sc = theme::status_color(fe.code);
                let mut name_style = fg(sc);
                if fe.code == 'D' {
                    name_style = name_style.add_modifier(Modifier::CROSSED_OUT);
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
                if g != Group::Staged && app.repo().is_some_and(|r| app.unsaved(r.id, &fe.path)) && end + 2 < x0 + avail {
                    put(buf, end + 1, yy, 1, "●", bold(th.yellow));
                }
            }
        }
    }
    scrollbar(buf, list, rows.len(), scroll, th);
    cursor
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
    let w = inner.width;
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
        Some(rp) => (format!("GIT GRAPH · {}", rp.name), format!("⎇ {}", rp.branch_label())),
        None => ("GIT GRAPH".into(), String::new()),
    };
    let inner = pane_box(app, buf, r, 3, &title, &right, focused, th);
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
                put_trunc(buf, cols.date.0, yy, cols.date.1, &date, fg(th.dim));
                put_trunc(buf, cols.author.0, yy, cols.author.1, &node.author, fg(th.dim));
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
    let focused = app.focus == Pane::Diff;
    let inner = frame_box(buf, r, "", "", focused, th);
    areas.diff_body = inner;
    if r.width < 20 {
        return None;
    }
    // Tabs on the top border
    let y = r.y;
    let mut x = r.x + 2;
    let errs = app.out.unseen_errors;
    let first = "CHANGES";
    let tabs: [(String, Bottom); 2] = [(first.into(), Bottom::Changes), (if errs > 0 { format!("OUTPUT ✗{errs}") } else { "OUTPUT".into() }, Bottom::Output)];
    for (ti, (label, b)) in tabs.into_iter().enumerate() {
        let active = app.bottom == b;
        let num = format!(" {} ", ti + 4);
        let nst = if active && focused { Style::new().fg(th.on_accent).bg(th.accent).add_modifier(Modifier::BOLD) } else { Style::new().fg(th.fg).bg(th.sel_dim).add_modifier(Modifier::BOLD) };
        put(buf, x, y, 3, &num, nst);
        app.hits.push((Rect { x, y, width: 3, height: 1 }, Hit::Section(ti as u8 + 4)));
        x += 3;
        let w = label.width() as u16 + 1;
        let tr = Rect { x, y, width: w, height: 1 };
        let st = if active {
            Style::new().fg(if focused { th.accent } else { th.fg }).add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else if b == Bottom::Output && errs > 0 {
            bold(th.red)
        } else if hovered(app, tr) {
            Style::new().fg(th.fg).bg(th.hover)
        } else {
            fg(th.dim)
        };
        put(buf, x, y, w, &format!("{label} "), st);
        app.hits.push((tr, Hit::BottomTab(b)));
        x += w + 1;
    }
    if app.bottom == Bottom::Output {
        draw_output(app, buf, r, inner, x, th);
        areas.out_body = inner;
        return None;
    }
    if app.show_editor() {
        return draw_editor(app, buf, r, inner, x, th, areas);
    }
    // Back to the file view.
    if app.editor.is_some() && r.width > 50 {
        let label = "☑ Patch";
        let bx = r.right().saturating_sub(label.width() as u16 + 16);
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
        put_trunc(buf, x, y, r.right().saturating_sub(x + rw + 3), &format!(" {} ", d.title), fg(th.dim));
    }
    if rw > 0 && r.width > rw + 4 {
        put(buf, r.right() - rw - 2, y, rw, &right, fg(th.dim));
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
    if focused && inner.height > 1 && r.width > 60 && app.editor.is_some() {
        let hint = " x File view ";
        put(buf, r.right().saturating_sub(hint.width() as u16 + 2), r.bottom() - 1, hint.width() as u16, hint, fg(th.dim));
    }
    None
}

// ---------------------------------------------------------------------------
// Editor
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn draw_editor(app: &mut App, buf: &mut Buffer, r: Rect, inner: Rect, tabs_end: u16, th: &Theme, areas: &mut Areas) -> Option<(u16, u16)> {
    use crate::editor::{Mark, VRow, disp_col};
    let focused = app.focus == Pane::Diff;
    let ed = app.editor.as_mut()?;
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
    let right = format!(" +{adds} −{dels}  Ln {}, Col {} ", ed.row + 1, disp_col(&ed.lines[ed.row], ed.col, ed.tabw) + 1);
    let toggles = [
        (format!("{} Fold", if ed.fold { "☑" } else { "☐" }), Hit::EditorFold),
        (format!("{} Inline", if ed.inline { "☑" } else { "☐" }), Hit::EditorInline),
        ("☐ Patch".to_string(), Hit::EditorPatch),
    ];
    let tw: u16 = toggles.iter().map(|(l, _)| l.width() as u16 + 2).sum();
    let rw = right.width() as u16;
    // The title comes first: the toggles (also in the F9 menu) only when they fit.
    // The toggles come before the title details: the path gets truncated instead.
    let show_toggles = r.width.saturating_sub(tabs_end - r.x) > rw + tw + 16;
    let reserve = rw + 2 + if show_toggles { tw } else { 0 };
    let mut tx = tabs_end;
    let end = r.right().saturating_sub(reserve + 1);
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
        let mut bx = r.right().saturating_sub(reserve);
        for (label, hit) in toggles {
            let w = label.width() as u16 + 2;
            toggle_rects.push((Rect { x: bx, y: r.y, width: w, height: 1 }, label, hit));
            bx += w;
        }
    }
    if r.width > rw + 20 {
        put(buf, r.right().saturating_sub(rw + 1), r.y, rw, &right, fg(th.dim));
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
    if r.right() > tabs_end + total + 2 {
        let mut bx = r.right() - total - 1;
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
                x += put_trunc(buf, x, yy, 16.min(rr.right().saturating_sub(x)), &l.repo, fg(th.accent)) + 1;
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
    // htop-style section strip: the number jumps there.
    let cur = match app.focus {
        Pane::Repos => 1,
        Pane::Scm => 2,
        Pane::Graph => 3,
        Pane::Diff if app.bottom == Bottom::Output => 5,
        Pane::Diff => 4,
    };
    if r.width > 70 {
        let four = "Changes";
        for (n, label) in [(1u8, "Repos"), (2, "Source"), (3, "Graph"), (4, four), (5, "Output")] {
            let sx = x;
            x += put(buf, x, r.y, 1, &n.to_string(), bold(th.fg));
            let pane = match n {
                1 => Pane::Repos,
                2 => Pane::Scm,
                3 => Pane::Graph,
                _ => Pane::Diff,
            };
            let st = if n == cur {
                Style::new().fg(th.on_accent).bg(th.accent).add_modifier(Modifier::BOLD)
            } else if !app.visible(pane) {
                // Hidden: pressing the number brings it back.
                Style::new().fg(th.faint).bg(th.sel_dim).add_modifier(Modifier::CROSSED_OUT)
            } else {
                Style::new().fg(th.fg).bg(th.sel_dim)
            };
            x += put(buf, x, r.y, 9, &format!("{label:<8}"), st);
            app.hits.push((Rect { x: sx, y: r.y, width: x - sx, height: 1 }, Hit::Section(n)));
        }
        x += 1;
    }
    // Like zellij: in normal mode only the modes and a few entries; a mode
    // shows its own keys. Pane actions live in the menu (m / F9), all keys in F1.
    use crate::app::BarAct as B;
    let modes = [("Ctrl+p", "Pane", Some(B::PaneMode)), ("Ctrl+n", "Resize", Some(B::ResizeMode))];
    let mut hints: Vec<(&str, &str, Option<B>)> = vec![];
    match (app.mode, app.editing) {
        (Mode::Pane, _) => hints.extend([
            ("1-4", "Show/Hide", None),
            ("b", if app.beside { "Changes below" } else { "Changes beside" }, Some(B::Beside)),
            ("s", "Side bar", Some(B::SideBar)),
            ("z", "Zoom", Some(B::Zoom)),
            ("hjkl", "Focus", None),
            ("r", "Reset", Some(B::ResetLayout)),
            ("Esc", "Done", Some(B::Done)),
        ]),
        (Mode::Resize, _) if app.focus == Pane::Graph => hints.extend([("hjkl", "Border", None), ("+ -", "Grow", None), ("c", COL_NAMES[app.col_target], None), ("< >", "Width", None), ("Esc", "Done", Some(B::Done))]),
        (Mode::Resize, _) => hints.extend([("hjkl", "Move border", None), ("+ -", "Grow/Shrink", None), ("Tab", "Pane", None), ("c", "Graph columns", None), ("Esc", "Done", Some(B::Done))]),
        (_, Editing::Message) => hints.extend([("Ctrl+Enter", "Commit", None), ("Esc", "Done", None)]),
        (_, Editing::Find) => hints.extend([("Enter", "Next", None), ("↑", "Prev", None), ("Esc", "Close", None)]),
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
    let mut update_badge = false;
    let msg = msg.or_else(|| {
        if app.update_running {
            Some((format!("{} Updating anygit…", SPINNER[app.spinner % SPINNER.len()]), fg(th.accent)))
        } else {
            update_badge = true;
            app.update.as_ref().map(|u| (format!("⬆ anygit {} available (U)", u.version), bold(th.accent)))
        }
    });
    if let Some((m, st)) = msg {
        let w = (m.width() as u16 + 2).min(r.width / 2);
        right_w = w;
        put_trunc(buf, r.right() - w, r.y, w - 1, &m, st);
        if update_badge {
            app.hits.push((Rect { x: r.right() - w, y: r.y, width: w, height: 1 }, Hit::Update));
        }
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

fn draw_help(app: &mut App, buf: &mut Buffer, area: Rect, th: &Theme) {
    let sections: &[(&str, &[(&str, &str)])] = &[
        ("Global", &[
            ("1-5  (Alt+1-5 anywhere)", "Jump: Repos Source Graph Changes Output"),
            ("Tab / Shift+Tab", "Cycle pane focus"),
            ("Alt+h/j/k/l, Alt+arrows", "Move focus (zellij style)"),
            ("Ctrl+p", "Pane mode: show/hide panes, Changes beside/below"),
            ("Ctrl+b", "Show / hide the side bar (Repos + Source)"),
            ("Ctrl+n", "Resize mode: hjkl/arrows move borders, +/- grow"),
            ("Alt+= / Alt+-", "Grow / shrink focused pane"),
            ("Alt+f, z", "Toggle fullscreen pane"),
            ("[ ]  Alt+p / Alt+n", "Previous / next repository"),
            ("f p P S", "Fetch / Pull / Push / Sync active repo"),
            ("R", "Refresh everything"),
            ("i", "Write commit message"),
            ("O", "Git OUTPUT panel (every git command, errors)"),
            ("T / I", "Color theme / file icon theme (live preview)"),
            ("U", "Check for updates / update anygit"),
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
        ("Changes", &[("e / Enter", "Edit the file at this line"), ("j/k  { }", "Scroll / previous, next hunk")]),
        ("Output", &[("drag / double-click", "Select lines / a command and its output (copies)"), ("y, Ctrl+c", "Copy the selection"), ("m", "Menu: copy last command, copy all, background, clear")]),
        ("Pane (Ctrl+p)", &[("1-4", "Show / hide a pane"), ("b  s", "Changes beside or below the graph / side bar"), ("z  r", "Zoom / reset layout"), ("hjkl", "Move focus")]),
        ("Resize (Ctrl+n)", &[("hjkl / arrows, + -", "Move borders, grow / shrink pane"), ("c  < >  0", "Graph column: pick, narrow / widen, reset")]),
        ("Mouse", &[("click / right-click", "Select / context menu"), ("drag borders", "Resize panes"), ("drag │ in graph header", "Resize columns (2×click reset, right-click hide)"), ("wheel", "Scroll")]),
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
    let inner = frame_box(buf, r, "anygit — Keyboard & Mouse", hint, true, th);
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
