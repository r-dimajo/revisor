//! Rendering. Everything is painted straight into the buffer so that every
//! clickable thing can register a precise hit rectangle for the mouse.

use crate::app::{App, Areas, Bottom, DRow, DiffKind, Editing, Hit, Mode, OutBtn, OutKind, Pane, ScmBtn, ScmRow, Split, StateBtn, Tool, UNCOMMITTED};
use crate::git::{Group, NodeKind, RefKind, RepoState};
use crate::graph;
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
    let side_w = ((main.width as f32 * app.side).round() as u16).clamp(20.min(main.width), main.width.saturating_sub(30).max(20.min(main.width)));
    let left = Rect { width: side_w, ..main };
    let right = Rect { x: main.x + side_w, width: main.width - side_w, ..main };
    let rh = ((main.height as f32 * app.repos_h).round() as u16).clamp(3.min(main.height), main.height.saturating_sub(6).max(3.min(main.height)));
    a.repos = Rect { height: rh, ..left };
    a.scm = Rect { y: left.y + rh, height: left.height - rh, ..left };
    let gh = ((main.height as f32 * (1.0 - app.diff_h)).round() as u16).clamp(5.min(main.height), main.height.saturating_sub(3).max(5.min(main.height)));
    a.graph = Rect { height: gh, ..right };
    a.diff = Rect { y: right.y + gh, height: right.height - gh, ..right };
    a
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
        draw_diff(app, buf, a.diff, &th, &mut a);
    }
    app.areas = a;
    // Splitters (drag the borders with the mouse).
    if app.maximized.is_none() {
        let m = a.main;
        app.hits.push((Rect { x: a.repos.right().saturating_sub(1), y: m.y, width: 2, height: m.height }, Hit::Splitter(Split::Side)));
        app.hits.push((Rect { x: a.repos.x, y: a.repos.bottom().saturating_sub(1), width: a.repos.width.saturating_sub(1), height: 2 }, Hit::Splitter(Split::ReposScm)));
        app.hits.push((Rect { x: a.graph.x + 1, y: a.graph.bottom().saturating_sub(1), width: a.graph.width.saturating_sub(1), height: 2 }, Hit::Splitter(Split::GraphDiff)));
        if let Some(s) = app.drag {
            let r = match s {
                Split::Side => Rect { x: a.repos.right() - 1, y: m.y, width: 1, height: m.height },
                Split::ReposScm => Rect { x: a.repos.x, y: a.repos.bottom() - 1, width: a.repos.width, height: 1 },
                Split::GraphDiff => Rect { x: a.graph.x, y: a.graph.bottom() - 1, width: a.graph.width, height: 1 },
            };
            buf.set_style(r, fg(th.accent));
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
    let inner = frame_box(buf, r, "REPOSITORIES", &format!("{}", app.repos.len()), focused, th);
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
    let inner = frame_box(buf, r, &title, "", focused, th);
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
        match rows[ri] {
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
            ScmRow::File(g, k) => {
                let Some(fe) = st.group(g).get(k) else { continue };
                let (dir, file) = match fe.path.rsplit_once('/') {
                    Some((d, f)) => (d.to_string(), f.to_string()),
                    None => (String::new(), fe.path.clone()),
                };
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
                let fw = put_trunc(buf, rr.x + 3, yy, avail, &file, name_style);
                if !dir.is_empty() && fw + 2 < avail {
                    put_trunc(buf, rr.x + 3 + fw + 1, yy, avail - fw - 1, &dir, fg(th.faint));
                }
            }
        }
    }
    scrollbar(buf, list, rows.len(), scroll, th);
    cursor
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

fn columns(inner: Rect, lanes: usize) -> Cols {
    let w = inner.width;
    let gw = ((lanes as u16) * 2 + 1).clamp(6, (w * 2 / 5).max(6));
    let (mut dw, mut aw, mut cw) = (17u16, 16u16, 8u16);
    let mut desc = w.saturating_sub(gw + dw + aw + cw + 4);
    if desc < 30 {
        cw = 0;
        desc = w.saturating_sub(gw + dw + aw + 3);
    }
    if desc < 30 {
        aw = 0;
        desc = w.saturating_sub(gw + dw + 2);
    }
    if desc < 24 {
        dw = 0;
        desc = w.saturating_sub(gw + 1);
    }
    let x = inner.x;
    let g = (x, gw);
    let d = (x + gw + 1, desc);
    let da = (d.0 + desc + 1, dw);
    let au = (da.0 + dw + if dw > 0 { 1 } else { 0 }, aw);
    let co = (au.0 + aw + if aw > 0 { 1 } else { 0 }, cw);
    Cols { graph: g, desc: d, date: da, author: au, commit: co }
}

fn draw_graph(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, areas: &mut Areas) -> Option<(u16, u16)> {
    let focused = app.focus == Pane::Graph;
    let (title, right) = match app.repo() {
        Some(rp) => (format!("GIT GRAPH · {}", rp.name), format!("⎇ {}", rp.branch_label())),
        None => ("GIT GRAPH".into(), String::new()),
    };
    let inner = frame_box(buf, r, &title, &right, focused, th);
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
    let cols = columns(inner, vis_lanes);
    let hy = inner.y + 1;
    let hs = bold(th.dim);
    bg(buf, row(inner, hy), th.sel_dim);
    put(buf, cols.graph.0 + 1, hy, cols.graph.1, "Graph", hs);
    put(buf, cols.desc.0, hy, cols.desc.1, "Description", hs);
    put(buf, cols.date.0, hy, cols.date.1, "Date", hs);
    put(buf, cols.author.0, hy, cols.author.1, "Author", hs);
    put(buf, cols.commit.0, hy, cols.commit.1, "Commit", hs);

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
    let fi = repo.view.detail_scroll + line - 1;
    let Some(f) = d.files.get(fi) else { return };
    let fr = Rect { x: rx, y, width: rw, height: 1 };
    if repo.view.detail_sel == Some(fi) {
        bg(buf, fr, th.sel_bg);
    } else if hovered(app, fr) {
        bg(buf, fr, th.hover);
    }
    let sc = theme::status_color(f.code);
    put(buf, rx, y, 1, &f.code.to_string(), bold(sc));
    let stats = match (f.added, f.deleted) {
        (Some(a), Some(dl)) => format!("+{a} −{dl}"),
        _ => String::new(),
    };
    let sw = stats.width() as u16;
    let pw = rw.saturating_sub(sw + 3);
    let path = match &f.orig {
        Some(o) => format!("{o} → {}", f.path),
        None => f.path.clone(),
    };
    let (dir, file) = match path.rsplit_once('/') {
        Some((dd, ff)) => (format!("{dd}/"), ff.to_string()),
        None => (String::new(), path.clone()),
    };
    let dw = if dir.width() as u16 + file.width() as u16 > pw { put_trunc(buf, rx + 2, y, pw.saturating_sub(file.width() as u16).max(4), &dir, fg(th.faint)) } else { put(buf, rx + 2, y, pw, &dir, fg(th.faint)) };
    put_trunc(buf, rx + 2 + dw, y, pw.saturating_sub(dw), &file, fg(sc));
    if sw > 0 {
        let sx = fr.right().saturating_sub(sw);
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
fn draw_diff(app: &mut App, buf: &mut Buffer, r: Rect, th: &Theme, areas: &mut Areas) {
    let focused = app.focus == Pane::Diff;
    let inner = frame_box(buf, r, "", "", focused, th);
    areas.diff_body = inner;
    if r.width < 20 {
        return;
    }
    // Tabs on the top border
    let y = r.y;
    let mut x = r.x + 2;
    let errs = app.out.unseen_errors;
    let tabs: [(String, Bottom); 2] = [("CHANGES".into(), Bottom::Changes), (if errs > 0 { format!("OUTPUT ✗{errs}") } else { "OUTPUT".into() }, Bottom::Output)];
    for (label, b) in tabs {
        let active = app.bottom == b;
        let w = label.width() as u16 + 2;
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
        put(buf, x, y, w, &format!(" {label} "), st);
        app.hits.push((tr, Hit::BottomTab(b)));
        x += w + 1;
    }
    if app.bottom == Bottom::Output {
        draw_output(app, buf, r, inner, x, th);
        return;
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
        return;
    }
    let d = &app.diff;
    if d.target.is_none() {
        put(buf, inner.x + 1, inner.y, inner.width.saturating_sub(1), "Select a file to see its changes.", fg(th.faint));
        return;
    }
    if let Some(e) = &d.error {
        put(buf, inner.x + 1, inner.y, inner.width.saturating_sub(1), &format!("Error: {e}"), fg(th.red));
        return;
    }
    if d.lines.is_empty() {
        put(buf, inner.x + 1, inner.y, inner.width.saturating_sub(1), if d.loading { "Loading…" } else { "No changes (binary or identical)." }, fg(th.faint));
        return;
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
                let tc = if l.kind == DiffKind::Ctx { th.fg } else { sc };
                put(buf, rr.x + gutter + 1, y, tw, &text, fg(tc));
            }
        }
    }
    scrollbar(buf, inner, d.lines.len(), scroll, th);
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
    for (vi, l) in o.lines.iter().skip(scroll).take(h).enumerate() {
        let yy = inner.y + vi as u16;
        let rr = row(inner, yy);
        let w = rr.width.saturating_sub(1);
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
                if l.kind == OutKind::Failed {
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
    };
    let mut x = r.x;
    x += put(buf, x, r.y, r.width, mode, Style::new().fg(th.bg).bg(mc).add_modifier(Modifier::BOLD));
    x += 1;
    let hints: Vec<(&str, &str)> = match (app.mode, app.editing) {
        (Mode::Resize, _) => vec![("←↓↑→ hjkl", "Move border"), ("+ -", "Grow/Shrink"), ("Tab", "Pane"), ("Esc", "Done")],
        (_, Editing::Message) => vec![("Ctrl+Enter", "Commit"), ("Enter", "New line"), ("Esc", "Done"), ("Alt+hjkl", "Focus")],
        (_, Editing::Find) => vec![("Enter", "Next"), ("↑", "Prev"), ("Esc", "Close")],
        _ => {
            let mut v = vec![("Tab", "Pane"), ("Alt+hjkl", "Focus"), ("Ctrl+n", "Resize"), ("Alt+f", "Fullscreen"), ("[ ]", "Repo")];
            match app.focus {
                Pane::Scm => v.extend([("Space", "Stage"), ("d", "Discard"), ("i", "Message"), ("c", "Commit")]),
                Pane::Graph => v.extend([("Enter", "Details"), ("m", "Actions"), ("/", "Find")]),
                Pane::Repos => v.extend([("j/k", "Switch"), ("m", "Actions"), ("a", "Add")]),
                Pane::Diff if app.bottom == Bottom::Output => v.extend([("j/k", "Scroll"), ("G", "Follow"), ("v", "Background"), ("x", "Clear"), ("c", "Changes")]),
                Pane::Diff => v.extend([("j/k", "Scroll"), ("{ }", "Hunk"), ("O", "Output")]),
            }
            if app.focus != Pane::Diff {
                v.push(("O", "Output"));
            }
            v.extend([("T", "Theme"), ("?", "Help"), ("q", "Quit")]);
            v
        }
    };
    // Right side first so hints get truncated, not the message.
    let mut right_w = 0;
    let msg: Option<(String, Style)> = if let Some(t) = &app.toast {
        Some((t.text.clone(), if t.error { bold(th.red) } else { fg(th.green) }))
    } else {
        let busy: Vec<String> = app.repos.iter().flat_map(|rp| rp.busy.iter().map(move |b| format!("{b} ({})", rp.name))).collect();
        if busy.is_empty() { None } else { Some((format!("{} {}", SPINNER[app.spinner % SPINNER.len()], busy.join(", ")), fg(th.accent))) }
    };
    if let Some((m, st)) = msg {
        let w = (m.width() as u16 + 2).min(r.width / 2);
        right_w = w;
        put_trunc(buf, r.right() - w, r.y, w - 1, &m, st);
    }
    let limit = r.right().saturating_sub(right_w + 1);
    for (k, l) in hints {
        let need = (k.width() + l.width() + 4) as u16;
        if x + need > limit {
            break;
        }
        x += put(buf, x, r.y, need, &format!(" {k} "), Style::new().fg(th.fg).bg(th.sel_dim).add_modifier(Modifier::BOLD));
        x += put(buf, x, r.y, need, &format!(" {l} "), fg(th.dim));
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
        let mark = match checked {
            Some(true) => "✓",
            _ => " ",
        };
        put(buf, rr.x + 1, yy, 1, mark, st);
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
            ("Tab / Shift+Tab", "Cycle pane focus"),
            ("Alt+h/j/k/l, Alt+arrows", "Move focus (zellij style)"),
            ("Ctrl+n", "Resize mode: hjkl/arrows move borders, +/- grow"),
            ("Alt+= / Alt+-", "Grow / shrink focused pane"),
            ("Alt+f, z", "Toggle fullscreen pane"),
            ("[ ]  Alt+p / Alt+n", "Previous / next repository"),
            ("f p P S", "Fetch / Pull / Push / Sync active repo"),
            ("R", "Refresh everything"),
            ("i", "Write commit message"),
            ("O", "Git OUTPUT panel (every git command, errors)"),
            ("T", "Color theme picker (live preview)"),
            ("m . Menu, right-click", "Context menu"),
            ("q, Ctrl+c", "Quit"),
        ]),
        ("Source Control", &[
            ("Ctrl+Enter / Alt+Enter / Ctrl+s", "Commit"),
            ("Space / s", "Stage or unstage"),
            ("d", "Discard changes"),
            ("a / u", "Stage all / unstage all"),
            ("c", "Primary action (Commit / Sync / Publish)"),
        ]),
        ("Git Graph", &[
            ("Enter / click", "Expand commit details"),
            ("J / K", "Next / previous changed file"),
            ("o", "Checkout branch or commit"),
            ("b / t", "Create branch / tag here"),
            ("r", "Toggle remote branches"),
            ("c", "Compact rows (no connector line between commits)"),
            ("/  n  N", "Find, next, previous"),
            ("double-click label", "Checkout branch"),
        ]),
        ("Mouse", &[("click / right-click", "Select / context menu"), ("drag borders", "Resize panes"), ("wheel", "Scroll")]),
    ];
    let lines: usize = sections.iter().map(|(_, v)| v.len() + 2).sum();
    let w = 76.min(area.width.saturating_sub(2));
    let h = (lines as u16 + 2).min(area.height);
    let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height.saturating_sub(h)) / 2, width: w, height: h };
    shadow_box(buf, r, th);
    let inner = frame_box(buf, r, "anygit — Keyboard & Mouse", "any key to close", true, th);
    app.hits.push((r, Hit::Help));
    let mut y = inner.y;
    for (title, items) in sections {
        if y >= inner.bottom() {
            break;
        }
        put(buf, inner.x + 1, y, inner.width, title, bold(th.accent));
        y += 1;
        for (k, d) in *items {
            if y >= inner.bottom() {
                break;
            }
            put(buf, inner.x + 3, y, 34, k, bold(th.fg));
            put(buf, inner.x + 38, y, inner.width.saturating_sub(39), d, fg(th.dim));
            y += 1;
        }
        y += 1;
    }
}
