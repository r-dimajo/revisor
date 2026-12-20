//! State of the PULL REQUESTS view, per repository: the list of requests, the
//! one being reviewed (its threads, its files and which are reviewed).

use crate::forge::{Forge, Opened, Pr, Thread};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Pulls {
    pub forge: Option<Result<Forge, String>>,
    pub list: Vec<Pr>,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
    pub sel: usize,
    pub scroll: usize,
    /// Request being opened (fetching), by number.
    pub opening: Option<u64>,
    pub open: Option<Review>,
}

pub struct Review {
    pub o: Opened,
    pub threads: Vec<Thread>,
    pub threads_loading: bool,
    pub threads_err: Option<String>,
    /// Threads shown with all their notes.
    pub expanded: HashSet<usize>,
    pub collapsed: HashSet<String>,
    pub sel: usize,
    pub scroll: usize,
    /// Blob of each changed file at the request's head ("-" when deleted).
    pub blobs: HashMap<String, String>,
    pub reviewed: HashSet<String>,
    /// Text width the rows were laid out for.
    pub width: u16,
    pub busy: Option<String>,
    /// Threads shown open in the editor, by thread key (the default: open
    /// unless resolved). Keys, not positions: a reload can reorder threads.
    pub inline_open: HashMap<String, bool>,
}

/// A row of a thread shown in the editor, under its line.
#[derive(Clone, Debug, PartialEq)]
pub enum IRow {
    /// A folded thread: one line.
    Folded(usize),
    /// Who started it, and how many comments.
    Head(usize),
    /// A line of a note: (thread, text, is the author line).
    Text(usize, String, bool),
    Actions(usize),
    /// The reply (or new comment) box, and its hint.
    Compose,
    Hint,
}

/// A line of the view.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Pr(usize),
    Title,
    Meta,
    Actions,
    Section(&'static str, String),
    /// A thread: its first note; `general` threads are about the whole request.
    Thread(usize),
    /// A line of a note of an expanded thread: (thread, text, is the header).
    Note(usize, String, bool),
    /// Buttons under an expanded thread.
    ThreadActions(usize),
    Dir(String, String, u16),
    File(usize, u16),
    Empty(String),
}

impl Review {
    pub fn new(o: Opened, repo: &Path, git_dir: &Path, key: &str) -> Review {
        let blobs = blobs(repo, &o);
        let saved = load_reviewed(git_dir, key);
        let reviewed = blobs.iter().filter(|(p, b)| saved.get(*p) == Some(*b)).map(|(p, _)| p.clone()).collect();
        Review { o, threads: vec![], threads_loading: true, threads_err: None, expanded: HashSet::new(), collapsed: HashSet::new(), sel: 0, scroll: 0, blobs, reviewed, width: 40, busy: None, inline_open: HashMap::new() }
    }

    /// A thread's stable key: its id, or its first note's.
    pub fn key(&self, t: usize) -> String {
        self.threads.get(t).map(|th| if th.id.is_empty() { th.notes.first().map(|n| n.id.clone()).unwrap_or_default() } else { th.id.clone() }).unwrap_or_default()
    }

    pub fn inline_is_open(&self, t: usize) -> bool {
        self.inline_open.get(&self.key(t)).copied().unwrap_or_else(|| self.threads.get(t).is_some_and(|th| !th.resolved))
    }

    pub fn set_inline_open(&mut self, t: usize, open: bool) {
        let k = self.key(t);
        self.inline_open.insert(k, open);
    }

    /// The threads of `path` laid out under their lines (0-based), `width`
    /// cells wide. `compose`: a box for a reply to a thread, or a new thread
    /// under a line.
    pub fn inline_rows(&self, path: &str, width: u16, compose: Option<(Option<usize>, usize)>) -> std::collections::BTreeMap<usize, Vec<IRow>> {
        let mut out: std::collections::BTreeMap<usize, Vec<IRow>> = Default::default();
        let w = width.saturating_sub(8).max(16) as usize;
        for t in self.on_file(path) {
            let th = &self.threads[t];
            let Some(line) = th.line else { continue };
            let rows = out.entry((line as usize).saturating_sub(1)).or_default();
            let replying = compose.is_some_and(|(c, _)| c == Some(t));
            if !self.inline_is_open(t) && !replying {
                rows.push(IRow::Folded(t));
                continue;
            }
            rows.push(IRow::Head(t));
            for n in &th.notes {
                rows.push(IRow::Text(t, format!("{} · {}", n.author, crate::forge::ago(&n.created)), true));
                for l in n.body.lines() {
                    if l.trim().is_empty() {
                        rows.push(IRow::Text(t, String::new(), false));
                    } else {
                        rows.extend(wrap(l, w).into_iter().map(|x| IRow::Text(t, x, false)));
                    }
                }
            }
            if replying {
                rows.extend([IRow::Compose, IRow::Hint]);
            } else {
                rows.push(IRow::Actions(t));
            }
        }
        if let Some((None, line)) = compose {
            out.entry(line).or_default().extend([IRow::Compose, IRow::Hint]);
        }
        out
    }

    pub fn general(&self) -> Vec<usize> {
        (0..self.threads.len()).filter(|i| self.threads[*i].path.is_none()).collect()
    }

    /// Threads on lines of `path`.
    pub fn on_file(&self, path: &str) -> Vec<usize> {
        (0..self.threads.len()).filter(|i| self.threads[*i].path.as_deref() == Some(path)).collect()
    }

    pub fn rows(&self, tree: bool) -> Vec<Row> {
        let mut rows = vec![Row::Title, Row::Meta, Row::Actions];
        let open_threads = self.threads.iter().filter(|t| t.resolvable && !t.resolved).count();
        let general = self.general();
        let info = if self.threads_loading {
            "loading…".to_string()
        } else if let Some(e) = &self.threads_err {
            e.lines().next().unwrap_or("").to_string()
        } else if open_threads > 0 {
            format!("{} · {open_threads} unresolved", self.threads.len())
        } else {
            self.threads.len().to_string()
        };
        rows.push(Row::Section("Conversation", info));
        if self.threads.is_empty() && !self.threads_loading {
            rows.push(Row::Empty("No comments yet.".into()));
        }
        let _ = general;
        // Every thread, oldest first: those on lines open in the file.
        let mut order: Vec<usize> = (0..self.threads.len()).collect();
        order.sort_by(|a, b| {
            let at = |t: usize| self.threads[t].notes.first().map(|n| n.created.clone()).unwrap_or_default();
            at(*a).cmp(&at(*b))
        });
        for t in order {
            self.thread_rows(t, &mut rows);
        }
        let files = &self.o.details.files;
        let done = files.iter().filter(|f| self.reviewed.contains(&f.path)).count();
        rows.push(Row::Section("Files", format!("{done}/{} reviewed", files.len())));
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        for r in crate::tree::build(&paths, tree, &self.collapsed) {
            match r {
                crate::tree::FRow::Dir { path, label, depth } => rows.push(Row::Dir(path, label, depth)),
                crate::tree::FRow::File { idx, depth } => rows.push(Row::File(idx, depth)),
            }
        }
        rows
    }

    fn thread_rows(&self, t: usize, rows: &mut Vec<Row>) {
        rows.push(Row::Thread(t));
        if !self.expanded.contains(&t) {
            return;
        }
        let w = self.width.saturating_sub(10).max(10) as usize;
        for n in &self.threads[t].notes {
            rows.push(Row::Note(t, format!("{} · {}", n.author, crate::forge::ago(&n.created)), true));
            for line in n.body.lines() {
                if line.trim().is_empty() {
                    rows.push(Row::Note(t, String::new(), false));
                    continue;
                }
                for l in wrap(line, w) {
                    rows.push(Row::Note(t, l, false));
                }
            }
        }
        rows.push(Row::ThreadActions(t));
    }

    pub fn toggle_reviewed(&mut self, git_dir: &Path, key: &str, path: &str) {
        if !self.reviewed.remove(path) {
            self.reviewed.insert(path.to_string());
        }
        let mut saved = load_reviewed(git_dir, key);
        saved.retain(|p, _| p != path);
        if self.reviewed.contains(path) {
            if let Some(b) = self.blobs.get(path) {
                saved.insert(path.to_string(), b.clone());
            }
        }
        save_reviewed(git_dir, key, &saved);
    }
}

/// Blob ids of the changed files at the head: a reviewed mark stays only while
/// the file is the same (a new push to the request clears it).
fn blobs(repo: &Path, o: &Opened) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = o.details.files.iter().map(|f| (f.path.clone(), "-".to_string())).collect();
    let paths: Vec<String> = o.details.files.iter().map(|f| f.path.clone()).collect();
    for chunk in paths.chunks(200) {
        let mut args = vec!["ls-tree", "-z", o.head.as_str(), "--"];
        args.extend(chunk.iter().map(|s| s.as_str()));
        if let Ok(s) = crate::git::run(repo, &args) {
            for e in s.split('\0') {
                if let Some((meta, path)) = e.split_once('\t') {
                    if let Some(sha) = meta.split(' ').nth(2) {
                        out.insert(path.to_string(), sha.to_string());
                    }
                }
            }
        }
    }
    out
}

fn reviewed_file(git_dir: &Path) -> PathBuf {
    git_dir.join("revisor").join("pr-reviewed")
}

/// Marks of one request: path → blob. The file holds "key\tpath\tblob" lines.
fn load_reviewed(git_dir: &Path, key: &str) -> HashMap<String, String> {
    let Ok(s) = std::fs::read_to_string(reviewed_file(git_dir)) else { return HashMap::new() };
    s.lines()
        .filter_map(|l| {
            let mut f = l.splitn(3, '\t');
            let (k, p, b) = (f.next()?, f.next()?, f.next()?);
            (k == key).then(|| (p.to_string(), b.to_string()))
        })
        .collect()
}

fn save_reviewed(git_dir: &Path, key: &str, marks: &HashMap<String, String>) {
    let file = reviewed_file(git_dir);
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let mut out: Vec<String> = old.lines().filter(|l| l.split('\t').next() != Some(key)).map(|l| l.to_string()).collect();
    let mut mine: Vec<String> = marks.iter().map(|(p, b)| format!("{key}\t{p}\t{b}")).collect();
    mine.sort();
    out.extend(mine);
    let _ = std::fs::create_dir_all(file.parent().expect("dir"));
    let _ = std::fs::write(file, out.join("\n") + "\n");
}

fn wrap(s: &str, w: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;
    let mut out = vec![];
    let mut cur = String::new();
    let mut cw = 0;
    for word in s.split(' ') {
        let ww: usize = word.chars().map(|c| c.width().unwrap_or(0)).sum();
        if cw > 0 && cw + 1 + ww > w {
            out.push(std::mem::take(&mut cur));
            cw = 0;
        }
        if cw > 0 {
            cur.push(' ');
            cw += 1;
        }
        // A word longer than the line: cut it.
        let mut word = word.to_string();
        while cw + word.chars().map(|c| c.width().unwrap_or(0)).sum::<usize>() > w && !word.is_empty() {
            let mut take = String::new();
            let mut tw = 0;
            for c in word.chars() {
                let x = c.width().unwrap_or(0);
                if cw + tw + x > w {
                    break;
                }
                take.push(c);
                tw += x;
            }
            if take.is_empty() {
                break;
            }
            word = word[take.len()..].to_string();
            cur.push_str(&take);
            out.push(std::mem::take(&mut cur));
            cw = 0;
        }
        cw += word.chars().map(|c| c.width().unwrap_or(0)).sum::<usize>();
        cur.push_str(&word);
    }
    out.push(cur);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn wraps() {
        assert_eq!(super::wrap("aa bb cc", 5), vec!["aa bb", "cc"]);
        assert_eq!(super::wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
    }
}
