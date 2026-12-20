//! Small reusable widgets: text editor, context menu, dialog.

use crate::app::App;
use unicode_width::UnicodeWidthStr;

// ---------------------------------------------------------------------------
// TextEdit: tiny multi-line editor (commit messages, dialog inputs)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct TextEdit {
    pub lines: Vec<String>,
    pub row: usize,
    /// Cursor position in chars.
    pub col: usize,
    pub multiline: bool,
    /// Other end of the selection (row, col), when text is selected.
    pub anchor: Option<(usize, usize)>,
}

impl TextEdit {
    pub fn new(multiline: bool) -> Self {
        Self { lines: vec![String::new()], row: 0, col: 0, multiline, anchor: None }
    }
    pub fn with_text(text: &str, multiline: bool) -> Self {
        let mut t = Self::new(multiline);
        t.set_text(text);
        t
    }
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }
    pub fn set_text(&mut self, s: &str) {
        self.lines = if self.multiline { s.split('\n').map(|l| l.to_string()).collect() } else { vec![s.replace('\n', " ")] };
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.row = self.lines.len() - 1;
        self.col = self.lines[self.row].chars().count();
        self.anchor = None;
    }

    /// The selected range, start first; None when nothing is selected.
    pub fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let a = self.anchor?;
        let c = (self.row, self.col);
        if a == c {
            return None;
        }
        Some(if a < c { (a, c) } else { (c, a) })
    }

    pub fn selected_text(&self) -> Option<String> {
        let ((r0, c0), (r1, c1)) = self.selection()?;
        let mut out = String::new();
        for r in r0..=r1 {
            let l = &self.lines[r];
            let a = if r == r0 { self.byte(r, c0) } else { 0 };
            let b = if r == r1 { self.byte(r, c1) } else { l.len() };
            out.push_str(&l[a..b]);
            if r < r1 {
                out.push('\n');
            }
        }
        Some(out)
    }

    /// Remove the selected text; false when nothing was selected.
    pub fn delete_selection(&mut self) -> bool {
        let Some(((r0, c0), (r1, c1))) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let tail = self.lines[r1][self.byte(r1, c1)..].to_string();
        let b0 = self.byte(r0, c0);
        self.lines[r0].truncate(b0);
        self.lines[r0].push_str(&tail);
        self.lines.drain(r0 + 1..=r1);
        (self.row, self.col, self.anchor) = (r0, c0, None);
        true
    }

    pub fn select_all(&mut self) {
        self.anchor = Some((0, 0));
        self.row = self.lines.len() - 1;
        self.col = self.line_len(self.row);
    }

    /// Selected chars of line `row`, as a char range.
    pub fn selected_cols(&self, row: usize) -> Option<(usize, usize)> {
        let ((r0, c0), (r1, c1)) = self.selection()?;
        if row < r0 || row > r1 {
            return None;
        }
        let a = if row == r0 { c0 } else { 0 };
        let b = if row == r1 { c1 } else { self.line_len(row) + 1 };
        Some((a, b))
    }

    /// A mouse drag from the last click to (x, y): selects.
    pub fn drag(&mut self, x: usize, y: usize) {
        let a = self.anchor.unwrap_or((self.row, self.col));
        self.click(x, y);
        self.anchor = Some(a);
    }
    fn byte(&self, row: usize, col: usize) -> usize {
        self.lines[row].char_indices().nth(col).map(|(b, _)| b).unwrap_or(self.lines[row].len())
    }
    fn line_len(&self, row: usize) -> usize {
        self.lines[row].chars().count()
    }
    pub fn insert_str(&mut self, s: &str) {
        self.delete_selection();
        for c in s.chars() {
            if c == '\n' {
                self.newline();
            } else if c != '\r' {
                self.insert(c);
            }
        }
    }
    pub fn insert(&mut self, c: char) {
        let b = self.byte(self.row, self.col);
        self.lines[self.row].insert(b, c);
        self.col += 1;
    }
    pub fn newline(&mut self) {
        if !self.multiline {
            self.insert(' ');
            return;
        }
        let b = self.byte(self.row, self.col);
        let rest = self.lines[self.row].split_off(b);
        self.lines.insert(self.row + 1, rest);
        self.row += 1;
        self.col = 0;
    }
    pub fn backspace(&mut self) {
        if self.col > 0 {
            let b = self.byte(self.row, self.col - 1);
            self.lines[self.row].remove(b);
            self.col -= 1;
        } else if self.row > 0 {
            let cur = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.line_len(self.row);
            self.lines[self.row].push_str(&cur);
        }
    }
    pub fn delete(&mut self) {
        if self.col < self.line_len(self.row) {
            let b = self.byte(self.row, self.col);
            self.lines[self.row].remove(b);
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
        }
    }
    pub fn delete_word(&mut self) {
        while self.col > 0 && self.lines[self.row].chars().nth(self.col - 1) == Some(' ') {
            self.backspace();
        }
        while self.col > 0 && self.lines[self.row].chars().nth(self.col - 1) != Some(' ') {
            self.backspace();
        }
    }
    pub fn left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.line_len(self.row);
        }
    }
    pub fn right(&mut self) {
        if self.col < self.line_len(self.row) {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }
    /// To the start of the word before the cursor (across lines).
    pub fn word_left(&mut self) {
        if self.col == 0 {
            return self.left();
        }
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        let mut c = self.col;
        while c > 0 && !chars[c - 1].is_alphanumeric() {
            c -= 1;
        }
        while c > 0 && chars[c - 1].is_alphanumeric() {
            c -= 1;
        }
        self.col = c;
    }
    /// To the end of the word after the cursor (across lines).
    pub fn word_right(&mut self) {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        if self.col >= chars.len() {
            return self.right();
        }
        let mut c = self.col;
        while c < chars.len() && !chars[c].is_alphanumeric() {
            c += 1;
        }
        while c < chars.len() && chars[c].is_alphanumeric() {
            c += 1;
        }
        self.col = c;
    }
    pub fn up(&mut self) -> bool {
        if self.row == 0 {
            return false;
        }
        self.row -= 1;
        self.col = self.col.min(self.line_len(self.row));
        true
    }
    pub fn down(&mut self) -> bool {
        if self.row + 1 >= self.lines.len() {
            return false;
        }
        self.row += 1;
        self.col = self.col.min(self.line_len(self.row));
        true
    }
    pub fn home(&mut self) {
        self.col = 0;
    }
    pub fn end(&mut self) {
        self.col = self.line_len(self.row);
    }
    pub fn clear(&mut self) {
        *self = Self::new(self.multiline);
    }
    /// Display width before the cursor on the current line.
    pub fn cursor_x(&self) -> usize {
        let b = self.byte(self.row, self.col);
        self.lines[self.row][..b].width()
    }
    /// Place the cursor from a click at (x, y) relative to the text origin.
    pub fn click(&mut self, x: usize, y: usize) {
        self.row = y.min(self.lines.len() - 1);
        let mut w = 0;
        let mut col = 0;
        for ch in self.lines[self.row].chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if w + cw > x {
                break;
            }
            w += cw;
            col += 1;
        }
        self.col = col;
        // The start of a drag.
        self.anchor = Some((self.row, col));
    }

    /// Handle an editing key. Returns true when consumed.
    /// Shift with a movement key selects; typing replaces the selection.
    pub fn handle_key(&mut self, key: &ratatui::crossterm::event::KeyEvent) -> bool {
        use ratatui::crossterm::event::{KeyCode, KeyModifiers};
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let movement = matches!(key.code, KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End);
        if movement {
            if shift {
                if self.anchor.is_none() || self.selection().is_none() {
                    self.anchor = Some((self.row, self.col));
                }
            } else if let Some((s, e)) = self.selection() {
                // Left/Right on a selection go to its edge, like any editor.
                self.anchor = None;
                match key.code {
                    KeyCode::Left => {
                        (self.row, self.col) = s;
                        return true;
                    }
                    KeyCode::Right => {
                        (self.row, self.col) = e;
                        return true;
                    }
                    _ => {}
                }
            } else {
                self.anchor = None;
            }
        }
        let edits = matches!(key.code, KeyCode::Backspace | KeyCode::Delete) || (matches!(key.code, KeyCode::Char(_) | KeyCode::Enter) && !ctrl && !alt);
        if edits && self.delete_selection() && matches!(key.code, KeyCode::Backspace | KeyCode::Delete) {
            return true;
        }
        match key.code {
            KeyCode::Char('a') if ctrl => self.select_all(),
            KeyCode::Char('w') if ctrl => self.delete_word(),
            KeyCode::Backspace if ctrl || alt => self.delete_word(),
            KeyCode::Delete if ctrl || alt => {
                let start = (self.row, self.col);
                self.word_right();
                self.anchor = Some(start);
                self.delete_selection();
            }
            KeyCode::Char('h') if ctrl => self.backspace(),
            KeyCode::Char('e') if ctrl => self.end(),
            KeyCode::Char('u') if ctrl => {
                let b = self.byte(self.row, self.col);
                self.lines[self.row].replace_range(..b, "");
                self.col = 0;
            }
            KeyCode::Char('k') if ctrl => {
                let b = self.byte(self.row, self.col);
                self.lines[self.row].truncate(b);
            }
            KeyCode::Char(c) if !ctrl && !alt => self.insert(c),
            KeyCode::Enter if self.multiline && !ctrl && !alt => self.newline(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left if ctrl || alt => self.word_left(),
            KeyCode::Right if ctrl || alt => self.word_right(),
            KeyCode::Left => self.left(),
            KeyCode::Right => self.right(),
            KeyCode::Up if self.multiline => return self.up(),
            KeyCode::Down if self.multiline => return self.down(),
            KeyCode::Home => self.home(),
            KeyCode::End => self.end(),
            _ => return false,
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Context menu
// ---------------------------------------------------------------------------

pub type Callback = Box<dyn FnOnce(&mut App)>;

pub struct MenuItem {
    pub label: String,
    pub hint: String,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub action: Option<Callback>,
}

impl MenuItem {
    pub fn sep() -> Self {
        Self { label: String::new(), hint: String::new(), enabled: false, checked: None, action: None }
    }
    pub fn is_sep(&self) -> bool {
        self.label.is_empty()
    }
}

pub fn item(label: impl Into<String>, f: impl FnOnce(&mut App) + 'static) -> MenuItem {
    MenuItem { label: label.into(), hint: String::new(), enabled: true, checked: None, action: Some(Box::new(f)) }
}

pub struct Menu {
    pub title: Option<String>,
    pub x: u16,
    pub y: u16,
    pub items: Vec<MenuItem>,
    pub sel: usize,
    /// Theme picker: moving the selection previews the theme named by the item.
    pub theme_preview: bool,
    pub scroll: usize,
}

impl Menu {
    pub fn new(x: u16, y: u16, items: Vec<MenuItem>) -> Self {
        let mut m = Menu { title: None, x, y, items, sel: 0, theme_preview: false, scroll: 0 };
        // Drop leading/trailing/double separators.
        let mut cleaned: Vec<MenuItem> = Vec::new();
        for it in m.items.drain(..) {
            if it.is_sep() && (cleaned.is_empty() || cleaned.last().unwrap().is_sep()) {
                continue;
            }
            cleaned.push(it);
        }
        while cleaned.last().map(|i| i.is_sep()).unwrap_or(false) {
            cleaned.pop();
        }
        m.items = cleaned;
        m.sel = m.items.iter().position(|i| i.enabled).unwrap_or(0);
        m
    }
    pub fn titled(mut self, t: impl Into<String>) -> Self {
        self.title = Some(t.into());
        self
    }
    pub fn width(&self) -> u16 {
        let w = self
            .items
            .iter()
            .map(|i| i.label.width() + if i.hint.is_empty() { 0 } else { i.hint.width() + 2 } + 6)
            .max()
            .unwrap_or(10);
        let t = self.title.as_ref().map(|t| t.width() + 4).unwrap_or(0);
        (w.max(t) + 2).min(70) as u16
    }
    /// Indices of the entries reachable with the 1-9 keys (enabled, not separators).
    pub fn numbered(&self) -> Vec<usize> {
        self.items.iter().enumerate().filter(|(_, i)| i.enabled && !i.is_sep()).map(|(k, _)| k).take(9).collect()
    }

    pub fn select_edge(&mut self, last: bool) {
        let mut it: Vec<usize> = self.items.iter().enumerate().filter(|(_, i)| i.enabled && !i.is_sep()).map(|(k, _)| k).collect();
        if last {
            it.reverse();
        }
        if let Some(i) = it.first() {
            self.sel = *i;
        }
    }

    pub fn move_sel(&mut self, d: i32) {
        if self.items.is_empty() {
            return;
        }
        let n = self.items.len() as i32;
        let mut i = self.sel as i32;
        for _ in 0..n {
            i = (i + d).rem_euclid(n);
            if self.items[i as usize].enabled {
                self.sel = i as usize;
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Dialog (git-graph style: message, inputs, checkboxes, selects, buttons)
// ---------------------------------------------------------------------------

pub enum Field {
    Text { label: String, edit: TextEdit, placeholder: String },
    Check { label: String, checked: bool },
    Select { label: String, options: Vec<String>, sel: usize },
}

pub type Submit = Box<dyn FnOnce(&mut App, &Dialog)>;

pub struct Dialog {
    pub title: String,
    pub message: String,
    pub fields: Vec<Field>,
    pub ok_label: String,
    pub cancel_label: String,
    /// None = informational dialog with only an OK button.
    pub on_ok: Option<Submit>,
    pub cancel: bool,
    /// Focus index: 0..fields.len() are fields, then OK, then Cancel.
    pub focus: usize,
    pub danger: bool,
}

impl Dialog {
    pub fn new(title: impl Into<String>, message: impl Into<String>) -> Self {
        Dialog { title: title.into(), message: message.into(), fields: vec![], ok_label: "OK".into(), cancel_label: "Cancel".into(), on_ok: None, cancel: true, focus: 0, danger: false }
    }
    pub fn info(title: impl Into<String>, message: impl Into<String>) -> Self {
        let mut d = Self::new(title, message);
        d.cancel = false;
        d
    }
    pub fn text(mut self, label: &str, value: &str, placeholder: &str) -> Self {
        self.fields.push(Field::Text { label: label.into(), edit: TextEdit::with_text(value, false), placeholder: placeholder.into() });
        self
    }
    pub fn check(mut self, label: &str, checked: bool) -> Self {
        self.fields.push(Field::Check { label: label.into(), checked });
        self
    }
    pub fn select(mut self, label: &str, options: &[&str], sel: usize) -> Self {
        self.fields.push(Field::Select { label: label.into(), options: options.iter().map(|s| s.to_string()).collect(), sel });
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn ok(mut self, label: &str, f: impl FnOnce(&mut App, &Dialog) + 'static) -> Self {
        self.ok_label = label.into();
        self.on_ok = Some(Box::new(f));
        self
    }
    pub fn get_text(&self, i: usize) -> String {
        match self.fields.get(i) {
            Some(Field::Text { edit, .. }) => edit.text().trim().to_string(),
            _ => String::new(),
        }
    }
    pub fn checked(&self, i: usize) -> bool {
        matches!(self.fields.get(i), Some(Field::Check { checked: true, .. }))
    }
    pub fn selected(&self, i: usize) -> usize {
        match self.fields.get(i) {
            Some(Field::Select { sel, .. }) => *sel,
            _ => 0,
        }
    }
    pub fn n_focus(&self) -> usize {
        self.fields.len() + if self.cancel { 2 } else { 1 }
    }
    pub fn ok_index(&self) -> usize {
        self.fields.len()
    }
    pub fn activate_field(&mut self, i: usize) {
        match self.fields.get_mut(i) {
            Some(Field::Check { checked, .. }) => *checked = !*checked,
            Some(Field::Select { options, sel, .. }) => *sel = (*sel + 1) % options.len().max(1),
            _ => {}
        }
    }
}

#[cfg(test)]
mod text_edit_tests {
    use super::*;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    #[test]
    fn select_replace_and_delete() {
        let mut t = TextEdit::with_text("feat: one\n\nbody line", true);
        t.handle_key(&key(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert_eq!(t.selected_text().as_deref(), Some("feat: one\n\nbody line"));
        t.handle_key(&key(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(t.text(), "");
        t.set_text("fix: typo");
        t.handle_key(&key(KeyCode::Home, KeyModifiers::NONE));
        for _ in 0..3 {
            t.handle_key(&key(KeyCode::Right, KeyModifiers::SHIFT));
        }
        assert_eq!(t.selected_text().as_deref(), Some("fix"));
        t.handle_key(&key(KeyCode::Char('d'), KeyModifiers::NONE));
        assert_eq!(t.text(), "d: typo");
        // A drag selects across lines.
        t.set_text("ab\ncd");
        t.click(1, 0);
        t.drag(1, 1);
        assert_eq!(t.selected_text().as_deref(), Some("b\nc"));
        assert!(t.delete_selection());
        assert_eq!(t.text(), "ad");
        // Ctrl+arrows jump words; with Shift they select.
        t.set_text("feat(api): add auth");
        t.handle_key(&key(KeyCode::Home, KeyModifiers::NONE));
        t.handle_key(&key(KeyCode::Right, KeyModifiers::CONTROL));
        assert_eq!(t.col, 4);
        t.handle_key(&key(KeyCode::Right, KeyModifiers::CONTROL | KeyModifiers::SHIFT));
        assert_eq!(t.selected_text().as_deref(), Some("(api"));
        t.handle_key(&key(KeyCode::End, KeyModifiers::NONE));
        t.handle_key(&key(KeyCode::Left, KeyModifiers::CONTROL));
        assert_eq!(t.col, 15);
    }
}
