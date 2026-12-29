//! The file view: one way to look at any version of a file, made for reviewing
//! changes.
//!
//! The buffer (the working tree, the index or a commit) is diffed live against
//! a base (the index, HEAD or the parent commit) so the view works like VSCode's
//! inline diff editor: deleted lines appear as rows between the lines, added and
//! modified lines are tinted, the gutter marks every change, unchanged regions
//! fold away, and a change can be reverted, staged or unstaged on its own.
//! Working-tree files are editable; every other version is read-only.

use crate::syntax::{self, Highlighter, Spans};
use similar::{Algorithm, DiffOp};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};
use unicode_width::UnicodeWidthChar;

/// Files above this size are not opened.
const MAX_BYTES: u64 = 8 << 20;
const UNDO_MAX: usize = 300;

/// Lines of unchanged text kept around each change when unchanged regions fold.
pub const CONTEXT: usize = 3;

/// A version of a file: what the buffer shows, or what it is compared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rev {
    /// The file on disk (editable).
    Work,
    /// The staged version (`git show :path`).
    Index,
    Head,
    Commit(String),
    /// No such file (added or deleted).
    Empty,
}

impl Rev {
    pub fn label(&self) -> String {
        match self {
            Rev::Work => "Working Tree".into(),
            Rev::Index => "Index".into(),
            Rev::Head => "HEAD".into(),
            Rev::Commit(c) => c.chars().take(8).collect(),
            Rev::Empty => "nothing".into(),
        }
    }
    /// `git show` argument for this version of `path` (None: not in git).
    pub fn spec(&self, path: &str) -> Option<String> {
        match self {
            Rev::Index => Some(format!(":{path}")),
            Rev::Head => Some(format!("HEAD:{path}")),
            Rev::Commit(c) => Some(format!("{c}:{path}")),
            Rev::Work | Rev::Empty => None,
        }
    }
}

/// What to open: a version of a file and what to compare it with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    pub path: String,
    pub src: Rev,
    pub base: Rev,
    /// Path of the base version (differs for renames).
    pub base_path: String,
}

impl Doc {
    pub fn new(path: &str, src: Rev, base: Rev) -> Doc {
        Doc { path: path.into(), src, base, base_path: path.into() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
}

/// A row on screen: a buffer line, or a deleted base line shown inline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VRow {
    Line(usize),
    Deleted(usize),
    /// Unchanged lines folded away: (first line, count).
    Fold(usize, usize),
    /// Row `k` of what is shown under line `l` (a review thread).
    Note(usize, u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Added,
    Modified,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

struct Snapshot {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

pub type Pos = (usize, usize);

pub struct Editor {
    pub repo: u64,
    pub root: PathBuf,
    /// Path relative to the repository root.
    pub path: String,
    /// What the buffer shows; anything but the working tree is read-only.
    pub src: Rev,
    pub base_rev: Rev,
    pub base_path: String,
    pub lines: Vec<String>,
    pub row: usize,
    /// Cursor column in chars.
    pub col: usize,
    /// Display column kept while moving up and down.
    pub want_x: Option<usize>,
    /// Selection anchor; the selection runs from here to the cursor.
    pub anchor: Option<Pos>,
    /// First visible row (index into `vrows`).
    pub scroll: usize,
    pub hscroll: usize,
    /// None until loaded (in the background).
    pub base: Option<Vec<String>>,
    pub base_final_newline: bool,
    pub hunks: Vec<Hunk>,
    pub marks: Vec<Option<Mark>>,
    /// Lines with base lines deleted just above them (`lines.len()` = at the end).
    pub deleted_above: Vec<usize>,
    /// Lines whose deleted base lines stay hidden while editing (see `fresh`).
    pub deleted_hidden: Vec<usize>,
    /// Base ranges of the changes as they were when the buffer was last saved.
    settled: Vec<(usize, usize)>,
    pub vrows: Vec<VRow>,
    /// Rows shown under some lines (review threads): (line, rows).
    pub notes: Vec<(usize, u16)>,
    /// Index in `vrows` of each buffer line.
    pub line_vrow: Vec<usize>,
    diff_dirty: bool,
    /// Show deleted lines and tint changed lines (inline diff).
    pub inline: bool,
    /// Fold unchanged regions away from the changes.
    pub fold: bool,
    /// Line ranges the user unfolded.
    expanded: Vec<(usize, usize)>,
    edit_seq: u64,
    saved_seq: u64,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: (EditKind, Instant),
    pub crlf: bool,
    pub final_newline: bool,
    /// One indentation level: "\t" or N spaces.
    pub indent: String,
    pub tabw: usize,
    pub syntax: Option<&'static syntax::Lang>,
    hl_states: Vec<Highlighter>,
    hl_spans: Vec<Spans>,
    base_spans: Vec<Spans>,
    base_state: Option<Highlighter>,
    pub mtime: Option<SystemTime>,
    /// The file changed on disk while the buffer had unsaved edits.
    pub disk_changed: bool,
    pub find: Option<crate::widgets::TextEdit>,
    pub find_query: String,
    /// Rows of the text area at the last draw (page size).
    pub view_h: usize,
    pub view_w: usize,
    /// Once the base is loaded, jump to the first (true) or last (false) change.
    pub land: Option<bool>,
    /// Highlighting stops at this instant and continues on the next frame, so a
    /// jump to the end of a huge file never freezes the UI.
    pub hl_deadline: Option<Instant>,
    /// Some visible line is not highlighted yet: draw again.
    pub hl_pending: bool,
}

fn abs_path(root: &std::path::Path, path: &str) -> PathBuf {
    root.join(path)
}

/// Read a text file into lines. Errors for binary, non UTF-8 and huge files.
fn read_lines(p: &std::path::Path) -> Result<(Vec<String>, bool, bool, Option<SystemTime>), String> {
    let meta = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if meta.len() > MAX_BYTES {
        return Err(format!("{} is too large to edit ({} MB)", p.display(), meta.len() >> 20));
    }
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let (lines, crlf, final_nl) = text_lines(bytes)?;
    Ok((lines, crlf, final_nl, meta.modified().ok()))
}

/// Text file contents as lines; errors for binary and non UTF-8 data.
pub fn text_lines(bytes: Vec<u8>) -> Result<(Vec<String>, bool, bool), String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("The file is too large to show here ({} MB)", bytes.len() >> 20));
    }
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return Err("Binary file".into());
    }
    let s = String::from_utf8(bytes).map_err(|_| "The file is not UTF-8 text".to_string())?;
    Ok(split_text(&s))
}

/// Split text into lines without terminators: (lines, uses CRLF, ends with a newline).
pub fn split_text(s: &str) -> (Vec<String>, bool, bool) {
    let crlf = s.contains("\r\n");
    let final_nl = s.ends_with('\n');
    let body = s.strip_suffix('\n').unwrap_or(s);
    let mut lines: Vec<String> = if s.is_empty() { vec![] } else { body.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect() };
    if lines.is_empty() {
        lines.push(String::new());
    }
    (lines, crlf, final_nl)
}

/// Guess one indentation level from the file: tabs, or the most common step of leading spaces.
fn detect_indent(lines: &[String]) -> String {
    let (mut tabs, mut spaces) = (0, 0);
    let mut steps = [0usize; 9];
    let mut prev = 0usize;
    for l in lines.iter().take(5000) {
        if l.trim().is_empty() {
            continue;
        }
        if l.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let n = l.len() - l.trim_start_matches(' ').len();
        if n > 0 {
            spaces += 1;
        }
        let d = n.abs_diff(prev);
        if (2..=8).contains(&d) {
            steps[d] += 1;
        }
        prev = n;
    }
    if tabs > spaces {
        return "\t".into();
    }
    let best = (2..=8).max_by_key(|d| (steps[*d], *d == 4)).unwrap_or(4);
    if steps[best] == 0 { "    ".into() } else { " ".repeat(best) }
}

/// Display width of `s` up to char `col`, with tabs expanded.
pub fn disp_col(s: &str, col: usize, tabw: usize) -> usize {
    let mut x = 0;
    for c in s.chars().take(col) {
        x += if c == '\t' { tabw - x % tabw } else { c.width().unwrap_or(0) };
    }
    x
}

/// Sideways offset `at` moved by `d`: up to `max`, or where it already was.
pub fn side_step(at: usize, d: isize, max: usize) -> usize {
    at.saturating_add_signed(d).min(max.max(at))
}

/// Char index of the display column `x` (clamped to the line end).
pub fn col_at(s: &str, x: usize, tabw: usize) -> usize {
    let mut w = 0;
    for (i, c) in s.chars().enumerate() {
        let cw = if c == '\t' { tabw - w % tabw } else { c.width().unwrap_or(0) };
        if w + cw > x {
            return if x - w > cw / 2 && cw > 1 { i + 1 } else { i };
        }
        w += cw;
    }
    s.chars().count()
}

fn byte_of(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map(|(b, _)| b).unwrap_or(s.len())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    /// Open a version of a file. Versions other than the working tree are read
    /// with `git show` (a missing one is empty).
    pub fn open(repo: u64, root: PathBuf, doc: Doc) -> Result<Editor, String> {
        let (lines, crlf, final_newline, mtime) = match &doc.src {
            Rev::Work => read_lines(&abs_path(&root, &doc.path))?,
            Rev::Empty => (vec![String::new()], false, false, None),
            rev => {
                let spec = rev.spec(&doc.path).unwrap_or_default();
                let bytes = crate::git::show_blob(&root, &spec).map_err(|e| e.to_string())?;
                let (l, c, f) = text_lines(bytes.unwrap_or_default())?;
                (l, c, f, None)
            }
        };
        Ok(Self::with_lines(repo, root, doc, lines, crlf, final_newline, mtime))
    }

    fn with_lines(repo: u64, root: PathBuf, doc: Doc, lines: Vec<String>, crlf: bool, final_newline: bool, mtime: Option<SystemTime>) -> Editor {
        let first = lines.first().cloned().unwrap_or_default();
        let syntax = syntax::detect(&doc.path, &first);
        let mut e = Editor {
            repo,
            root,
            path: doc.path,
            src: doc.src,
            base_rev: doc.base,
            base_path: doc.base_path,
            indent: detect_indent(&lines),
            lines,
            row: 0,
            col: 0,
            want_x: None,
            anchor: None,
            scroll: 0,
            hscroll: 0,
            base: None,
            base_final_newline: true,
            hunks: vec![],
            marks: vec![],
            deleted_above: vec![],
            deleted_hidden: vec![],
            settled: vec![],
            vrows: vec![],
            notes: vec![],
            line_vrow: vec![],
            diff_dirty: true,
            inline: true,
            fold: true,
            expanded: vec![],
            edit_seq: 0,
            saved_seq: 0,
            undo: vec![],
            redo: vec![],
            last_edit: (EditKind::Other, Instant::now()),
            crlf,
            final_newline,
            tabw: 4,
            syntax,
            hl_states: vec![],
            hl_spans: vec![],
            base_spans: vec![],
            base_state: None,
            mtime,
            disk_changed: false,
            find: None,
            find_query: String::new(),
            view_h: 20,
            view_w: 80,
            land: None,
            hl_deadline: None,
            hl_pending: false,
        };
        e.reset_highlight(0);
        e.refresh_diff();
        e
    }

    /// Only working-tree files can be edited.
    pub fn readonly(&self) -> bool {
        self.src != Rev::Work
    }

    /// Replace the contents of a read-only buffer (the index changed), keeping the view.
    pub fn set_text(&mut self, text: Vec<u8>) {
        let Ok((lines, crlf, final_nl)) = text_lines(text) else { return };
        if lines == self.lines {
            return;
        }
        let first = self.lines.iter().zip(&lines).position(|(a, b)| a != b).unwrap_or(self.lines.len().min(lines.len()));
        self.lines = lines;
        self.crlf = crlf;
        self.final_newline = final_nl;
        self.anchor = None;
        self.row = self.row.min(self.lines.len() - 1);
        self.col = self.col.min(self.line_len(self.row));
        self.edited(first);
        self.saved_seq = self.edit_seq;
    }

    pub fn abs(&self) -> PathBuf {
        abs_path(&self.root, &self.path)
    }

    pub fn lang(&self) -> &str {
        syntax::lang_name(self.syntax)
    }

    pub fn modified(&self) -> bool {
        self.edit_seq != self.saved_seq
    }

    /// The base version arrived (None: the file does not exist there).
    pub fn set_base(&mut self, base: Option<Vec<u8>>) {
        let (lines, final_nl) = match base.map(text_lines) {
            Some(Ok((l, _, f))) if !(l.len() == 1 && l[0].is_empty() && !f) => (l, f),
            _ => (vec![], true),
        };
        self.base = Some(lines);
        self.base_final_newline = final_nl;
        self.base_spans.clear();
        self.base_state = self.syntax.map(Highlighter::new);
        self.diff_dirty = true;
        self.refresh_diff();
        if let Some(first) = self.land.take() {
            let h = if first { self.hunks.first() } else { self.hunks.last() };
            if let Some(r) = h.map(|h| h.new_start) {
                self.goto_line(r.min(self.lines.len() - 1));
            }
        }
    }

    // --- persistence ---------------------------------------------------------

    pub fn text(&self) -> String {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut s = self.lines.join(eol);
        if self.final_newline {
            s.push_str(eol);
        }
        s
    }

    /// Mtime on disk differs from the one loaded or saved.
    pub fn changed_on_disk(&self) -> bool {
        let now = std::fs::metadata(self.abs()).and_then(|m| m.modified()).ok();
        now.is_some() && now != self.mtime
    }

    pub fn save(&mut self) -> Result<(), String> {
        let p = self.abs();
        std::fs::write(&p, self.text()).map_err(|e| format!("Could not save {}: {e}", self.path))?;
        self.mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        self.saved_seq = self.edit_seq;
        self.disk_changed = false;
        // Changes made while typing now show their deleted lines.
        self.diff_dirty = true;
        Ok(())
    }

    /// Re-read the file from disk, keeping the cursor and scroll where possible.
    pub fn reload(&mut self) -> Result<(), String> {
        let (lines, crlf, final_nl, mtime) = read_lines(&self.abs())?;
        self.checkpoint(EditKind::Other);
        let first_diff = self.lines.iter().zip(&lines).position(|(a, b)| a != b).unwrap_or(self.lines.len().min(lines.len()));
        self.lines = lines;
        self.crlf = crlf;
        self.final_newline = final_nl;
        self.mtime = mtime;
        self.disk_changed = false;
        self.anchor = None;
        self.row = self.row.min(self.lines.len() - 1);
        self.col = self.col.min(self.line_len(self.row));
        self.edited(first_diff);
        self.saved_seq = self.edit_seq;
        Ok(())
    }

    // --- derived data --------------------------------------------------------

    fn edited(&mut self, from_row: usize) {
        self.edit_seq += 1;
        self.diff_dirty = true;
        self.reset_highlight(from_row);
    }

    fn reset_highlight(&mut self, from_row: usize) {
        let Some(syn) = self.syntax else { return };
        if self.hl_states.is_empty() {
            self.hl_states.push(Highlighter::new(syn));
        }
        self.hl_spans.truncate(from_row);
        self.hl_states.truncate(from_row + 1);
    }

    /// Syntax spans of buffer line `i` (highlighted on demand).
    pub fn spans(&mut self, i: usize) -> &[(u32, syntax::Tok)] {
        if self.syntax.is_none() || i >= self.lines.len() {
            return &[];
        }
        while self.hl_spans.len() <= i {
            if self.hl_deadline.is_some_and(|d| Instant::now() > d) {
                self.hl_pending = true;
                return &[];
            }
            let k = self.hl_spans.len();
            let mut h = self.hl_states[k].clone();
            let sp = h.line(&self.lines[k]);
            self.hl_spans.push(sp);
            self.hl_states.push(h);
        }
        &self.hl_spans[i]
    }

    /// Syntax spans of base line `i`.
    pub fn base_spans(&mut self, i: usize) -> &[(u32, syntax::Tok)] {
        let (Some(base), Some(state)) = (&self.base, &mut self.base_state) else { return &[] };
        while self.base_spans.len() <= i && self.base_spans.len() < base.len() {
            if self.hl_deadline.is_some_and(|d| Instant::now() > d) {
                self.hl_pending = true;
                return &[];
            }
            let k = self.base_spans.len();
            self.base_spans.push(state.line(&base[k]));
        }
        self.base_spans.get(i).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// Recompute hunks and visual rows after edits (cheap when nothing changed).
    pub fn refresh_diff(&mut self) {
        if !self.diff_dirty {
            return;
        }
        self.diff_dirty = false;
        let n = self.lines.len();
        // An empty file has one empty line in the buffer but none to compare.
        let cur: &[String] = if self.is_empty_file() { &[] } else { &self.lines };
        self.hunks.clear();
        if let Some(base) = &self.base {
            let ops = similar::capture_diff_slices_deadline(Algorithm::Myers, base, cur, Some(Instant::now() + Duration::from_millis(300)));
            for op in ops {
                let h = match op {
                    DiffOp::Equal { .. } => continue,
                    DiffOp::Delete { old_index, old_len, new_index } => Hunk { old_start: old_index, old_len, new_start: new_index, new_len: 0 },
                    DiffOp::Insert { old_index, new_index, new_len } => Hunk { old_start: old_index, old_len: 0, new_start: new_index, new_len },
                    DiffOp::Replace { old_index, old_len, new_index, new_len } => Hunk { old_start: old_index, old_len, new_start: new_index, new_len },
                };
                // Merge with a touching previous hunk (delete + insert pairs).
                if let Some(p) = self.hunks.last_mut() {
                    if p.new_start + p.new_len == h.new_start && p.old_start + p.old_len == h.old_start {
                        p.old_len += h.old_len;
                        p.new_len += h.new_len;
                        continue;
                    }
                }
                self.hunks.push(h);
            }
        }
        if !self.modified() {
            self.settled = self.hunks.iter().map(|h| (h.old_start, h.old_len)).collect();
        }
        self.marks = vec![None; n];
        self.deleted_above.clear();
        self.deleted_hidden.clear();
        for h in &self.hunks {
            let m = if h.old_len == 0 { Mark::Added } else { Mark::Modified };
            let end = (h.new_start + h.new_len).min(n);
            self.marks[h.new_start.min(end)..end].fill(Some(m));
            if h.old_len > 0 {
                self.deleted_above.push(h.new_start);
                if self.fresh(h) {
                    self.deleted_hidden.push(h.new_start);
                }
            }
        }
        let show = self.visible_lines();
        self.vrows.clear();
        self.line_vrow.clear();
        let mut hi = 0;
        let mut i = 0;
        while i <= n {
            if self.inline {
                while hi < self.hunks.len() && self.hunks[hi].new_start <= i {
                    let h = self.hunks[hi];
                    if h.new_start == i && !self.fresh(&h) {  
                        self.vrows.extend((h.old_start..h.old_start + h.old_len).map(VRow::Deleted));
                    }
                    hi += 1;
                }
            }
            if i == n {
                break;
            }
            if show[i] {
                self.line_vrow.push(self.vrows.len());
                self.vrows.push(VRow::Line(i));
                if let Some(&(_, rows)) = self.notes.iter().find(|(l, _)| *l == i) {
                    self.vrows.extend((0..rows).map(|k| VRow::Note(i, k)));
                }
                i += 1;
            } else {
                let len = show[i..].iter().take_while(|v| !**v).count();
                self.line_vrow.extend(std::iter::repeat_n(self.vrows.len(), len));
                self.vrows.push(VRow::Fold(i, len));
                i += len;
            }
        }
    }

    /// A change made since the last save. Its deleted lines are not inserted
    /// while typing, so the text does not jump; the gutter marks it and they
    /// appear on save.
    pub fn fresh(&self, h: &Hunk) -> bool {
        self.modified() && !self.settled.contains(&(h.old_start, h.old_len))
    }

    fn is_empty_file(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty() && !self.final_newline
    }

    /// Lines shown when unchanged regions fold: the changes with some context,
    /// the regions the user unfolded, and short gaps.
    fn visible_lines(&self) -> Vec<bool> {
        let n = self.lines.len();
        if !self.fold || self.base.is_none() || self.hunks.is_empty() {
            return vec![true; n];
        }
        let mut show = vec![false; n];
        // Lines with threads stay in view.
        for &(l, _) in &self.notes {
            if l < n {
                show[l] = true;
            }
        }
        for h in &self.hunks {
            let s = h.new_start.saturating_sub(CONTEXT).min(n);
            let e = (h.new_start + h.new_len + CONTEXT).min(n);
            show[s..e].fill(true);
        }
        for &(s, e) in &self.expanded {
            show[s.min(n)..e.min(n)].fill(true);
        }
        // Folding fewer than 4 lines saves nothing.
        let mut i = 0;
        while i < n {
            let len = show[i..].iter().take_while(|v| !**v).count();
            if len > 0 && len < 4 {
                show[i..i + len].fill(true);
            }
            i += len.max(1);
        }
        show
    }

    /// The fold hiding buffer line `r`, if any.
    pub fn fold_at(&self, r: usize) -> Option<(usize, usize)> {
        match self.line_vrow.get(r).and_then(|v| self.vrows.get(*v)) {
            Some(VRow::Fold(s, len)) => Some((*s, *len)),
            _ => None,
        }
    }

    /// Unfold the region hiding line `r`.
    pub fn unfold(&mut self, r: usize) {
        if let Some((s, len)) = self.fold_at(r) {
            self.expanded.push((s, s + len));
            self.refresh_diff_now();
        }
    }

    pub fn set_fold(&mut self, on: bool) {
        self.fold = on;
        self.expanded.clear();
        self.refresh_diff_now();
    }

    /// The text of the base with hunk `k` applied from the buffer (for staging one change).
    pub fn base_with_hunk(&self, k: usize) -> Option<String> {
        let h = *self.hunks.get(k)?;
        let base = self.base.as_ref()?;
        let mut out: Vec<String> = base[..h.old_start].to_vec();
        out.extend_from_slice(&self.lines[h.new_start..(h.new_start + h.new_len).min(self.lines.len())]);
        out.extend_from_slice(&base[h.old_start + h.old_len..]);
        let at_end = h.old_start + h.old_len == base.len();
        let final_nl = if at_end { self.final_newline } else { self.base_final_newline };
        Some(self.join(&out, final_nl))
    }

    /// The text of the buffer with hunk `k` put back to the base (for unstaging one change).
    pub fn buffer_without_hunk(&self, k: usize) -> Option<String> {
        let h = *self.hunks.get(k)?;
        let base = self.base.as_ref()?;
        let cur: &[String] = if self.is_empty_file() { &[] } else { &self.lines };
        let mut out: Vec<String> = cur[..h.new_start].to_vec();
        out.extend_from_slice(&base[h.old_start..h.old_start + h.old_len]);
        out.extend_from_slice(&cur[(h.new_start + h.new_len).min(cur.len())..]);
        let at_end = h.new_start + h.new_len >= cur.len();
        let final_nl = if at_end { self.base_final_newline } else { self.final_newline };
        Some(self.join(&out, final_nl))
    }

    fn join(&self, lines: &[String], final_nl: bool) -> String {
        if lines.is_empty() {
            return String::new();
        }
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut s = lines.join(eol);
        if final_nl {
            s.push_str(eol);
        }
        s
    }

    /// Set the rows shown under lines; the layout follows when they change.
    pub fn set_notes(&mut self, notes: Vec<(usize, u16)>) {
        if notes != self.notes {
            self.notes = notes;
            self.diff_dirty = true;
        }
    }

    pub fn refresh_diff_now(&mut self) {
        self.diff_dirty = true;
        self.refresh_diff();
    }

    pub fn stats(&self) -> (usize, usize) {
        self.hunks.iter().fold((0, 0), |(a, d), h| (a + h.new_len, d + h.old_len))
    }

    // --- cursor & selection --------------------------------------------------

    fn line_len(&self, r: usize) -> usize {
        self.lines[r].chars().count()
    }

    pub fn cursor(&self) -> Pos {
        (self.row, self.col)
    }

    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        let c = self.cursor();
        if a == c {
            return None;
        }
        Some(if a < c { (a, c) } else { (c, a) })
    }

    pub fn selected_text(&self) -> Option<String> {
        let (s, e) = self.selection()?;
        Some(self.range_text(s, e))
    }

    fn range_text(&self, s: Pos, e: Pos) -> String {
        if s.0 == e.0 {
            let l = &self.lines[s.0];
            return l[byte_of(l, s.1)..byte_of(l, e.1)].to_string();
        }
        let mut out = self.lines[s.0][byte_of(&self.lines[s.0], s.1)..].to_string();
        for l in &self.lines[s.0 + 1..e.0] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        out.push_str(&self.lines[e.0][..byte_of(&self.lines[e.0], e.1)]);
        out
    }

    /// Move the cursor; `select` extends the selection instead of clearing it.
    pub fn move_to(&mut self, p: Pos, select: bool) {
        if select {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor());
            }
        } else {
            self.anchor = None;
        }
        self.row = p.0.min(self.lines.len() - 1);
        self.col = p.1.min(self.line_len(self.row));
    }

    pub fn left(&mut self, select: bool, word: bool) {
        self.want_x = None;
        if !select {
            if let Some((s, _)) = self.selection() {
                return self.move_to(s, false);
            }
        }
        let p = if word {
            self.word_left()
        } else if self.col > 0 {
            (self.row, self.col - 1)
        } else if self.row > 0 {
            (self.row - 1, self.line_len(self.row - 1))
        } else {
            (0, 0)
        };
        self.move_to(p, select);
    }

    pub fn right(&mut self, select: bool, word: bool) {
        self.want_x = None;
        if !select {
            if let Some((_, e)) = self.selection() {
                return self.move_to(e, false);
            }
        }
        let p = if word {
            self.word_right()
        } else if self.col < self.line_len(self.row) {
            (self.row, self.col + 1)
        } else if self.row + 1 < self.lines.len() {
            (self.row + 1, 0)
        } else {
            self.cursor()
        };
        self.move_to(p, select);
    }

    fn word_left(&self) -> Pos {
        if self.col == 0 {
            return if self.row > 0 { (self.row - 1, self.line_len(self.row - 1)) } else { (0, 0) };
        }
        let cs: Vec<char> = self.lines[self.row].chars().collect();
        let mut i = self.col;
        while i > 0 && cs[i - 1].is_whitespace() {
            i -= 1;
        }
        if i > 0 && is_word(cs[i - 1]) {
            while i > 0 && is_word(cs[i - 1]) {
                i -= 1;
            }
        } else {
            i = i.saturating_sub(1);
        }
        (self.row, i)
    }

    fn word_right(&self) -> Pos {
        let cs: Vec<char> = self.lines[self.row].chars().collect();
        if self.col >= cs.len() {
            return if self.row + 1 < self.lines.len() { (self.row + 1, 0) } else { self.cursor() };
        }
        let mut i = self.col;
        if is_word(cs[i]) {
            while i < cs.len() && is_word(cs[i]) {
                i += 1;
            }
        } else if !cs[i].is_whitespace() {
            i += 1;
        }
        while i < cs.len() && cs[i].is_whitespace() {
            i += 1;
        }
        (self.row, i)
    }

    pub fn vertical(&mut self, d: isize, select: bool) {
        if !select && self.anchor.is_some() && d.abs() == 1 {
            self.anchor = None;
        }
        let x = *self.want_x.get_or_insert_with(|| disp_col(&self.lines[self.row], self.col, self.tabw));
        self.refresh_diff();
        // Step over folded regions instead of opening them.
        let n = self.lines.len();
        let mut r = self.row;
        for _ in 0..d.unsigned_abs() {
            let next = if d > 0 { r + 1 } else { r.wrapping_sub(1) };
            if next >= n {
                break;
            }
            r = match self.fold_at(next) {
                Some((s, len)) if d > 0 && s + len < n => s + len,
                Some((s, _)) if d < 0 && s > 0 => s - 1,
                Some(_) => break,
                None => next,
            };
        }
        let c = if r == self.row && d < 0 {
            0
        } else if r == self.row && d > 0 {
            self.line_len(r)
        } else {
            col_at(&self.lines[r], x, self.tabw)
        };
        self.move_to((r, c), select);
        self.want_x = Some(x);
    }

    /// Home toggles between the first non-blank character and column 0.
    pub fn home(&mut self, select: bool) {
        self.want_x = None;
        let first = self.lines[self.row].chars().take_while(|c| c.is_whitespace()).count();
        let c = if self.col == first { 0 } else { first };
        self.move_to((self.row, c), select);
    }

    pub fn end(&mut self, select: bool) {
        self.want_x = None;
        self.move_to((self.row, self.line_len(self.row)), select);
    }

    pub fn select_all(&mut self) {
        self.anchor = Some((0, 0));
        let last = self.lines.len() - 1;
        self.row = last;
        self.col = self.line_len(last);
    }

    pub fn select_word(&mut self) {
        let cs: Vec<char> = self.lines[self.row].chars().collect();
        let (mut s, mut e) = (self.col, self.col);
        while s > 0 && cs.get(s - 1).copied().is_some_and(is_word) {
            s -= 1;
        }
        while cs.get(e).copied().is_some_and(is_word) {
            e += 1;
        }
        if s < e {
            self.anchor = Some((self.row, s));
            self.col = e;
        }
    }

    /// Buffer position of a click at text-area cell (x, y), relative to the view.
    pub fn pos_at(&self, x: usize, y: usize) -> Pos {
        let v = (self.scroll + y).min(self.vrows.len().saturating_sub(1));
        // A deleted or folded row maps to the buffer line below it.
        let r = self.vrows[v..].iter().find_map(|r| if let VRow::Line(i) = r { Some(*i) } else { None }).unwrap_or(self.lines.len() - 1);
        (r, col_at(&self.lines[r], x + self.hscroll, self.tabw))
    }

    /// The screen row at text-area line `y`.
    pub fn vrow_at(&self, y: usize) -> Option<VRow> {
        self.vrows.get(self.scroll + y).copied()
    }

    /// Recompute the diff and unfold the cursor line if it is hidden.
    fn reveal_cursor(&mut self) {
        self.refresh_diff();
        if self.fold_at(self.row).is_some() {
            self.unfold(self.row);
        }
    }

    /// Keep the cursor inside the view.
    pub fn ensure_visible(&mut self) {
        self.reveal_cursor();
        let h = self.view_h.max(1);
        let v = self.line_vrow.get(self.row).copied().unwrap_or(0);
        // Show the deleted rows above the cursor line too when they fit.
        let mut top = v;
        while top > 0 && matches!(self.vrows[top - 1], VRow::Deleted(_)) && v - (top - 1) < h {
            top -= 1;
        }
        if top < self.scroll {
            self.scroll = top;
        } else if v >= self.scroll + h {
            self.scroll = v + 1 - h;
        }
        let x = disp_col(&self.lines[self.row], self.col, self.tabw);
        let w = self.view_w.max(8);
        if x < self.hscroll {
            self.hscroll = x.saturating_sub(4);
        } else if x >= self.hscroll + w {
            self.hscroll = x + 8 - w;
        }
    }

    /// Put the cursor line about a third of the way down the view.
    pub fn center(&mut self) {
        self.reveal_cursor();
        let v = self.line_vrow.get(self.row).copied().unwrap_or(0);
        let top = (0..=v).rev().take_while(|k| *k == v || matches!(self.vrows[*k], VRow::Deleted(_))).last().unwrap_or(v);
        self.scroll = top.saturating_sub(self.view_h / 3);
        self.ensure_visible();
    }

    pub fn scroll_by(&mut self, d: isize) {
        self.refresh_diff();
        let max = self.vrows.len().saturating_sub(self.view_h.max(1) / 2);
        self.scroll = (self.scroll as isize + d).clamp(0, max as isize) as usize;
    }

    /// Scroll sideways, up to the longest line shown.
    pub fn scroll_side(&mut self, d: isize) {
        self.refresh_diff();
        let width = |s: &String| disp_col(s, usize::MAX, self.tabw);
        let longest = self
            .vrows
            .iter()
            .filter_map(|v| match v {
                VRow::Line(i) => self.lines.get(*i).map(width),
                VRow::Deleted(i) => self.base.as_ref().and_then(|b| b.get(*i)).map(width),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        self.hscroll = side_step(self.hscroll, d, (longest + 2).saturating_sub(self.view_w));
    }

    // --- editing -------------------------------------------------------------

    /// Save an undo point unless this edit continues the previous one (typing a word).
    fn checkpoint(&mut self, kind: EditKind) {
        let now = Instant::now();
        let (lk, lt) = self.last_edit;
        let coalesce = kind != EditKind::Other && kind == lk && now - lt < Duration::from_millis(1200) && self.anchor.is_none();
        self.last_edit = (kind, now);
        self.redo.clear();
        if coalesce {
            return;
        }
        self.undo.push(Snapshot { lines: self.lines.clone(), row: self.row, col: self.col });
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
    }

    fn restore(&mut self, s: Snapshot) -> Snapshot {
        let first = self.lines.iter().zip(&s.lines).position(|(a, b)| a != b).unwrap_or(self.lines.len().min(s.lines.len()));
        let cur = Snapshot { lines: std::mem::replace(&mut self.lines, s.lines), row: self.row, col: self.col };
        self.row = s.row.min(self.lines.len() - 1);
        self.col = s.col.min(self.line_len(self.row));
        self.anchor = None;
        self.edited(first);
        self.last_edit = (EditKind::Other, Instant::now());
        cur
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        let cur = self.restore(s);
        self.redo.push(cur);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        let cur = self.restore(s);
        self.undo.push(cur);
        true
    }

    /// Delete [s, e) without an undo point. Leaves the cursor at `s`.
    fn delete_range(&mut self, s: Pos, e: Pos) {
        let tail = self.lines[e.0][byte_of(&self.lines[e.0], e.1)..].to_string();
        let b = byte_of(&self.lines[s.0], s.1);
        self.lines[s.0].truncate(b);
        self.lines[s.0].push_str(&tail);
        if e.0 > s.0 {
            self.lines.drain(s.0 + 1..=e.0);
        }
        self.row = s.0;
        self.col = s.1;
        self.anchor = None;
        self.edited(s.0);
    }

    /// Insert text at the cursor without an undo point.
    fn insert_raw(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let b = byte_of(&self.lines[self.row], self.col);
        let tail = self.lines[self.row].split_off(b);
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        self.lines[self.row].push_str(first);
        let start_row = self.row;
        let mut r = self.row;
        for p in parts {
            r += 1;
            self.lines.insert(r, p.to_string());
        }
        self.col = self.lines[r].chars().count();
        self.lines[r].push_str(&tail);
        self.row = r;
        self.want_x = None;
        self.edited(start_row);
    }

    pub fn delete_selection(&mut self) -> bool {
        match self.selection() {
            Some((s, e)) => {
                self.delete_range(s, e);
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
    }

    pub fn type_char(&mut self, c: char) {
        self.checkpoint(if c.is_whitespace() { EditKind::Other } else { EditKind::Insert });
        self.delete_selection();
        let mut buf = [0u8; 4];
        self.insert_raw(c.encode_utf8(&mut buf));
    }

    /// Paste or insert any text (one undo step).
    pub fn insert_text(&mut self, s: &str) {
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        self.insert_raw(s);
    }

    /// Enter: new line keeping the indentation, one level deeper after an opening
    /// bracket; between a pair of brackets the closing one goes on its own line.
    pub fn newline(&mut self) {
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        let line = std::mem::take(&mut self.lines[self.row]);
        let b = byte_of(&line, self.col);
        let (before, after) = line.split_at(b);
        let lead: String = before.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let left = before.trim_end();
        let right = after.trim_start();
        let opens = left.ends_with(['{', '(', '[']) || (left.ends_with(':') && self.lang() == "Python");
        let closes = right.starts_with(['}', ')', ']']);
        let inner = if opens { format!("{lead}{}", self.indent) } else { lead.clone() };
        let r = self.row;
        self.lines[r] = left.to_string();
        if opens && closes {
            self.lines.insert(r + 1, inner.clone());
            self.lines.insert(r + 2, format!("{lead}{right}"));
        } else {
            self.lines.insert(r + 1, format!("{inner}{right}"));
        }
        self.row = r + 1;
        self.col = inner.chars().count();
        self.want_x = None;
        self.anchor = None;
        self.edited(r);
    }

    pub fn backspace(&mut self) {
        self.checkpoint(EditKind::Delete);
        if self.delete_selection() {
            return;
        }
        if self.col == 0 {
            if self.row > 0 {
                let p = (self.row - 1, self.line_len(self.row - 1));
                self.delete_range(p, (self.row, 0));
            }
            return;
        }
        // In leading spaces, delete back to the previous indentation stop.
        let line = &self.lines[self.row];
        let before: String = line.chars().take(self.col).collect();
        let n = if self.indent != "\t" && !before.is_empty() && before.chars().all(|c| c == ' ') {
            let w = self.indent.len();
            match before.len() % w {
                0 => w,
                r => r,
            }
        } else {
            1
        };
        let s = (self.row, self.col - n.min(self.col));
        self.delete_range(s, self.cursor());
    }

    pub fn delete(&mut self) {
        self.checkpoint(EditKind::Delete);
        if self.delete_selection() {
            return;
        }
        let e = if self.col < self.line_len(self.row) {
            (self.row, self.col + 1)
        } else if self.row + 1 < self.lines.len() {
            (self.row + 1, 0)
        } else {
            return;
        };
        self.delete_range(self.cursor(), e);
    }

    pub fn delete_word_left(&mut self) {
        self.checkpoint(EditKind::Other);
        if self.delete_selection() {
            return;
        }
        let s = self.word_left();
        self.delete_range(s, self.cursor());
    }

    pub fn delete_word_right(&mut self) {
        self.checkpoint(EditKind::Other);
        if self.delete_selection() {
            return;
        }
        let e = self.word_right();
        self.delete_range(self.cursor(), e);
    }

    /// Rows covered by the selection, or the cursor row.
    fn sel_rows(&self) -> (usize, usize) {
        match self.selection() {
            Some((s, e)) => (s.0, if e.1 == 0 && e.0 > s.0 { e.0 - 1 } else { e.0 }),
            None => (self.row, self.row),
        }
    }

    /// Tab: indent the selected lines, else insert one indentation level.
    pub fn tab(&mut self) {
        if self.selection().is_some_and(|(s, e)| s.0 != e.0) {
            return self.indent_lines(true);
        }
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        if self.indent == "\t" {
            self.insert_raw("\t");
        } else {
            let w = self.indent.len();
            let x = disp_col(&self.lines[self.row], self.col, self.tabw);
            self.insert_raw(&" ".repeat(w - x % w));
        }
    }

    pub fn indent_lines(&mut self, inward: bool) {
        self.checkpoint(EditKind::Other);
        let (a, b) = self.sel_rows();
        let ind = self.indent.clone();
        let mut shift = vec![0isize; b - a + 1];
        for r in a..=b {
            let l = &mut self.lines[r];
            if inward {
                if !l.is_empty() {
                    l.insert_str(0, &ind);
                    shift[r - a] = ind.chars().count() as isize;
                }
            } else {
                let n = if l.starts_with('\t') { 1 } else { l.chars().take(ind.len().max(1)).take_while(|c| *c == ' ').count() };
                l.drain(..n);
                shift[r - a] = -(n as isize);
            }
        }
        let fix = |p: Pos| -> Pos {
            if p.0 < a || p.0 > b {
                return p;
            }
            (p.0, (p.1 as isize + shift[p.0 - a]).max(0) as usize)
        };
        if let Some(an) = self.anchor {
            self.anchor = Some(fix(an));
        }
        let c = fix(self.cursor());
        self.row = c.0;
        self.col = c.1.min(self.line_len(c.0));
        self.edited(a);
    }

    pub fn duplicate_line(&mut self) {
        self.checkpoint(EditKind::Other);
        let (a, b) = self.sel_rows();
        let copy: Vec<String> = self.lines[a..=b].to_vec();
        let n = copy.len();
        for (k, l) in copy.into_iter().enumerate() {
            self.lines.insert(b + 1 + k, l);
        }
        self.row += n;
        if let Some(an) = &mut self.anchor {
            an.0 += n;
        }
        self.edited(a);
    }

    /// Remove the selected lines (or the cursor line) and return their text.
    pub fn cut_lines(&mut self) -> String {
        self.checkpoint(EditKind::Other);
        let (a, b) = self.sel_rows();
        let mut text: String = self.lines[a..=b].join("\n");
        text.push('\n');
        if self.lines.len() == b - a + 1 {
            self.lines = vec![String::new()];
        } else {
            self.lines.drain(a..=b);
        }
        self.anchor = None;
        self.row = a.min(self.lines.len() - 1);
        self.col = self.col.min(self.line_len(self.row));
        self.edited(a);
        text
    }

    /// Move the selected lines (or the cursor line) up or down by one.
    pub fn move_lines(&mut self, down: bool) {
        let (a, b) = self.sel_rows();
        if (!down && a == 0) || (down && b + 1 >= self.lines.len()) {
            return;
        }
        self.checkpoint(EditKind::Other);
        if down {
            let l = self.lines.remove(b + 1);
            self.lines.insert(a, l);
        } else {
            let l = self.lines.remove(a - 1);
            self.lines.insert(b, l);
        }
        let d: isize = if down { 1 } else { -1 };
        self.row = (self.row as isize + d) as usize;
        if let Some(an) = &mut self.anchor {
            an.0 = (an.0 as isize + d) as usize;
        }
        self.edited(if down { a } else { a - 1 });
    }

    // --- changes -------------------------------------------------------------

    /// The hunk at buffer row `r`: covering it, or deleted just above it.
    pub fn hunk_at(&mut self, r: usize) -> Option<usize> {
        self.refresh_diff();
        self.hunks.iter().position(|h| (h.new_len > 0 && (h.new_start..h.new_start + h.new_len).contains(&r)) || (h.new_len == 0 && (h.new_start == r || (r + 1 == h.new_start && h.new_start == self.lines.len()))))
    }

    /// Replace a change with the base text.
    pub fn revert_hunk(&mut self, k: usize) -> bool {
        let Some(h) = self.hunks.get(k).copied() else { return false };
        let Some(base) = &self.base else { return false };
        let old: Vec<String> = base[h.old_start..h.old_start + h.old_len].to_vec();
        self.checkpoint(EditKind::Other);
        let end = (h.new_start + h.new_len).min(self.lines.len());
        self.lines.splice(h.new_start..end, old);
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.anchor = None;
        self.row = h.new_start.min(self.lines.len() - 1);
        self.col = 0;
        self.edited(h.new_start);
        true
    }

    /// Start row of the next (or previous) change from the cursor, if any.
    pub fn next_change(&mut self, forward: bool) -> Option<usize> {
        self.refresh_diff();
        let cur = self.hunk_at(self.row);
        let r = self.row;
        if forward {
            self.hunks.iter().enumerate().find(|(k, h)| h.new_start > r && Some(*k) != cur).map(|(_, h)| h.new_start)
        } else {
            let start_of_cur = cur.map(|k| self.hunks[k].new_start).unwrap_or(r);
            self.hunks.iter().rev().find(|h| h.new_start < start_of_cur).map(|h| h.new_start)
        }
    }

    pub fn goto_line(&mut self, r: usize) {
        self.anchor = None;
        self.row = r.min(self.lines.len() - 1);
        self.col = self.lines[self.row].chars().take_while(|c| c.is_whitespace()).count();
        self.want_x = None;
        self.center();
    }

    // --- find ----------------------------------------------------------------

    /// Byte ranges of `find_query` in line `r` (case-insensitive when the query is lowercase).
    pub fn matches_in(&self, r: usize) -> Vec<(usize, usize)> {
        let q = &self.find_query;
        if q.is_empty() {
            return vec![];
        }
        let line = &self.lines[r];
        let fold = !q.chars().any(|c| c.is_uppercase());
        let (hay, needle) = if fold { (line.to_lowercase(), q.to_lowercase()) } else { (line.clone(), q.clone()) };
        if hay.len() != line.len() {
            // Lowercasing changed byte offsets (rare scripts): fall back to exact search.
            return line.match_indices(q.as_str()).map(|(b, m)| (b, b + m.len())).collect();
        }
        hay.match_indices(needle.as_str()).map(|(b, m)| (b, b + m.len())).collect()
    }

    /// Jump to the next/previous match from the cursor. Returns false when there is none.
    pub fn find_next(&mut self, forward: bool, include_current: bool) -> bool {
        let n = self.lines.len();
        let cur_b = byte_of(&self.lines[self.row], self.col);
        for step in 0..=n {
            let r = if forward { (self.row + step) % n } else { (self.row + n - step % n) % n };
            let ms = self.matches_in(r);
            let pick = if forward {
                ms.into_iter().find(|(s, _)| step > 0 || *s > cur_b || (include_current && *s == cur_b))
            } else {
                ms.into_iter().rev().find(|(s, _)| step > 0 || *s < cur_b)
            };
            if let Some((s, e)) = pick {
                let l = &self.lines[r];
                let (cs, ce) = (l[..s].chars().count(), l[..e].chars().count());
                self.anchor = Some((r, ce));
                self.row = r;
                self.col = cs;
                self.want_x = None;
                self.center();
                return true;
            }
        }
        false
    }

    pub fn match_count(&self) -> usize {
        if self.find_query.is_empty() { 0 } else { (0..self.lines.len()).map(|r| self.matches_in(r).len()).sum() }
    }
}

/// External editor when neither `editor` in config.toml, $VISUAL nor $EDITOR is set.
pub const DEFAULT_EXTERNAL: &str = if cfg!(windows) { "notepad" } else { "vi" };

/// Arguments that open `file` at a line in a known external editor.
/// `cmd` is the configured command (it may carry its own arguments).
pub fn external_args(cmd: &str, file: &str, line: usize, col: usize) -> Vec<String> {
    let prog = cmd.split_whitespace().next().unwrap_or("");
    let name = std::path::Path::new(prog).file_name().and_then(|s| s.to_str()).unwrap_or("");
    // Windows launchers: code.cmd, nvim.exe.
    let name = [".exe", ".cmd", ".bat"].iter().find_map(|x| name.strip_suffix(x)).unwrap_or(name);
    match name {
        "micro" => vec![format!("+{line}:{col}"), file.into()],
        "vi" | "vim" | "nvim" | "nano" | "emacs" | "emacsclient" | "kak" | "joe" | "mcedit" | "ne" => vec![format!("+{line}"), file.into()],
        "hx" | "helix" | "ttt" | "subl" | "zed" | "lapce" => vec![format!("{file}:{line}:{col}")],
        "code" | "codium" | "cursor" | "windsurf" | "code-insiders" => vec!["--goto".into(), format!("{file}:{line}:{col}")],
        _ => vec![file.into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_does_not_insert_deleted_rows() {
        // Line 2 is already changed; line 4 is not.
        let mut e = ed("a\nB\nc\nd\n", "a\nb\nc\nd\n");
        assert!(e.vrows.contains(&VRow::Deleted(1)));
        // Typing inside the existing change keeps its deleted row.
        e.goto_line(1);
        e.type_char('x');
        e.refresh_diff();
        assert!(e.vrows.contains(&VRow::Deleted(1)));
        // Typing on an unchanged line: marked in the gutter, no row pops in above.
        e.goto_line(3);
        e.type_char('y');
        e.refresh_diff();
        assert!(!e.vrows.contains(&VRow::Deleted(3)));
        assert_eq!(e.deleted_hidden, vec![3]);
        assert_eq!(e.marks[3], Some(Mark::Modified));
        // Saved: the deleted line shows.
        e.saved_seq = e.edit_seq;
        e.diff_dirty = true;
        e.refresh_diff();
        assert!(e.vrows.contains(&VRow::Deleted(3)));
        assert!(e.deleted_hidden.is_empty());
    }

    fn ed(text: &str, base: &str) -> Editor {
        let (lines, crlf, final_newline) = split_text(text);
        let mut e = Editor::with_lines(1, PathBuf::new(), Doc::new("t.txt", Rev::Work, Rev::Index), lines, crlf, final_newline, None);
        e.syntax = None;
        e.view_h = 10;
        e.view_w = 40;
        e.set_base(Some(base.as_bytes().to_vec()));
        e
    }

    #[test]
    fn scrolls_sideways_to_the_longest_line_shown() {
        let mut e = ed("a\nshort\n", "a\na deleted line of 29 columns.\n");
        e.view_w = 20;
        e.scroll_side(-4);
        assert_eq!(e.hscroll, 0);
        for _ in 0..9 {
            e.scroll_side(4);
        }
        assert_eq!(e.hscroll, 29 + 2 - 20);
        // The view grew: no jump back, but no further either.
        e.view_w = 40;
        e.scroll_side(4);
        assert_eq!(e.hscroll, 11);
        e.scroll_side(-4);
        assert_eq!(e.hscroll, 7);
    }

    #[test]
    fn folding_unchanged_regions() {
        let base: String = (0..30).map(|i| format!("l{i}\n")).collect();
        let text = base.replace("l15\n", "changed\n");
        let mut e = ed(&text, &base);
        e.refresh_diff();
        assert_eq!(e.vrows.first(), Some(&VRow::Fold(0, 12)));
        assert_eq!(e.vrows.last(), Some(&VRow::Fold(19, 11)));
        assert!(e.vrows.contains(&VRow::Deleted(15)));
        // The cursor steps over folds instead of opening them.
        e.goto_line(12);
        e.vertical(-1, false);
        assert_eq!(e.row, 12);
        e.goto_line(18);
        e.vertical(1, false);
        assert_eq!(e.row, 18);
        // Jumping into a fold opens it.
        e.goto_line(25);
        assert_eq!(e.fold_at(25), None);
        assert_eq!(e.vrows.last(), Some(&VRow::Line(29)));
        e.set_fold(false);
        assert!(!e.vrows.iter().any(|v| matches!(v, VRow::Fold(..))));
    }

    #[test]
    fn stage_and_unstage_one_change() {
        let mut e = ed("a\nX\nc\nD\n", "a\nb\nc\nd\n");
        e.refresh_diff();
        assert_eq!(e.hunks.len(), 2);
        assert_eq!(e.base_with_hunk(0).unwrap(), "a\nX\nc\nd\n");
        assert_eq!(e.base_with_hunk(1).unwrap(), "a\nb\nc\nD\n");
        assert_eq!(e.buffer_without_hunk(1).unwrap(), "a\nX\nc\nd\n");
        // A new file: staging its only change gives the whole text.
        let mut e = ed("x\ny\n", "");
        e.refresh_diff();
        assert_eq!(e.base_with_hunk(0).unwrap(), "x\ny\n");
        // A deleted file shows every line as deleted.
        let mut e = ed("", "x\ny\n");
        e.refresh_diff();
        assert_eq!(e.hunks, vec![Hunk { old_start: 0, old_len: 2, new_start: 0, new_len: 0 }]);
        assert_eq!(e.buffer_without_hunk(0).unwrap(), "x\ny\n");
    }

    #[test]
    fn text_round_trip() {
        for s in ["a\nb\n", "a\nb", "a\r\nb\r\n", "", "\n"] {
            let e = ed(s, "");
            assert_eq!(e.text(), s, "{s:?}");
        }
    }

    #[test]
    fn hunks_and_rows() {
        let mut e = ed("a\nX\nc\nd\nnew\n", "a\nb\nc\nd\n");
        e.refresh_diff();
        assert_eq!(e.hunks, vec![Hunk { old_start: 1, old_len: 1, new_start: 1, new_len: 1 }, Hunk { old_start: 4, old_len: 0, new_start: 4, new_len: 1 }]);
        assert_eq!(e.marks, vec![None, Some(Mark::Modified), None, None, Some(Mark::Added)]);
        assert_eq!(e.vrows, vec![VRow::Line(0), VRow::Deleted(1), VRow::Line(1), VRow::Line(2), VRow::Line(3), VRow::Line(4)]);
        assert_eq!(e.stats(), (2, 1));
        // Revert the modification.
        let k = e.hunk_at(1).unwrap();
        assert!(e.revert_hunk(k));
        assert_eq!(e.text(), "a\nb\nc\nd\nnew\n");
        assert!(e.undo());
        assert_eq!(e.text(), "a\nX\nc\nd\nnew\n");
        assert!(e.redo());
        assert_eq!(e.text(), "a\nb\nc\nd\nnew\n");
    }

    #[test]
    fn deletion_at_end_and_navigation() {
        let mut e = ed("a\nb\n", "a\nb\nc\n");
        e.refresh_diff();
        assert_eq!(e.vrows.last(), Some(&VRow::Deleted(2)));
        assert_eq!(e.hunk_at(1), Some(0));
        let mut e = ed("1\nx\n3\n4\ny\n6\n", "1\n2\n3\n4\n5\n6\n");
        assert_eq!(e.next_change(true), Some(1));
        e.row = 1;
        assert_eq!(e.next_change(true), Some(4));
        e.row = 4;
        assert_eq!(e.next_change(false), Some(1));
        assert_eq!(e.next_change(true), None);
    }

    #[test]
    fn editing() {
        let mut e = ed("fn main() {}\n", "");
        e.col = 11;
        e.newline();
        assert_eq!(e.text(), "fn main() {\n    \n}\n");
        assert_eq!(e.cursor(), (1, 4));
        e.type_char('x');
        e.type_char('y');
        assert_eq!(e.lines[1], "    xy");
        e.undo();
        assert_eq!(e.lines[1], "    ");
        e.backspace();
        assert_eq!(e.lines[1], "");
        // Selection replace and multi-line paste.
        e.select_all();
        e.insert_text("a\nb");
        assert_eq!(e.text(), "a\nb\n");
        assert_eq!(e.cursor(), (1, 1));
        e.select_all();
        e.indent_lines(true);
        assert_eq!(e.text(), "    a\n    b\n");
        e.indent_lines(false);
        assert_eq!(e.text(), "a\nb\n");
        e.anchor = None;
        e.row = 0;
        e.move_lines(true);
        assert_eq!(e.text(), "b\na\n");
        e.duplicate_line();
        assert_eq!(e.text(), "b\na\na\n");
        assert_eq!(e.cut_lines(), "a\n");
        assert_eq!(e.text(), "b\na\n");
    }

    #[test]
    fn columns_with_tabs() {
        assert_eq!(disp_col("\tab", 1, 4), 4);
        assert_eq!(disp_col("a\tb", 2, 4), 4);
        assert_eq!(col_at("\tab", 4, 4), 1);
        assert_eq!(col_at("\tab", 1, 4), 0);
        assert_eq!(col_at("ab", 99, 4), 2);
    }

    #[test]
    fn find() {
        let mut e = ed("foo\nbar Foo\nfoo\n", "");
        e.find_query = "foo".into();
        assert_eq!(e.match_count(), 3);
        assert!(e.find_next(true, true));
        assert_eq!(e.cursor(), (0, 0));
        assert!(e.find_next(true, false));
        assert_eq!(e.cursor(), (1, 4));
        assert!(e.find_next(false, false));
        assert_eq!(e.cursor(), (0, 0));
    }

    #[test]
    fn indent_detection() {
        assert_eq!(detect_indent(&split_text("a\n  b\n    c\n  d\n").0), "  ");
        assert_eq!(detect_indent(&split_text("a\n\tb\n").0), "\t");
        assert_eq!(detect_indent(&split_text("a\n").0), "    ");
    }

    #[test]
    fn external_editor_args() {
        assert_eq!(external_args("micro", "f.rs", 3, 5), vec!["+3:5", "f.rs"]);
        assert_eq!(external_args("/usr/bin/nvim", "f.rs", 3, 5), vec!["+3", "f.rs"]);
        assert_eq!(external_args("hx", "f.rs", 3, 5), vec!["f.rs:3:5"]);
        assert_eq!(external_args("ttt", "f.rs", 3, 5), vec!["f.rs:3:5"]);
        assert_eq!(external_args("code --wait", "f.rs", 3, 5), vec!["--goto", "f.rs:3:5"]);
        assert_eq!(external_args("ed", "f.rs", 3, 5), vec!["f.rs"]);
    }
}
