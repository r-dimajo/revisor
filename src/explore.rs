//! State of the EXPLORER (every file of the workspace folder: its repositories
//! and what lies beside them) and SEARCH (text across the workspace) views.
//! Listing and searching run on a thread.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::widgets::TextEdit;
use crate::tree::{self, FRow};

// ---------------------------------------------------------------------------
// Explorer
// ---------------------------------------------------------------------------

/// The "repository" of files outside every repository of the workspace.
pub const WORKSPACE: u64 = u64::MAX;

/// Folders never searched outside repositories: tools' caches and dependencies.
const SKIP_DIRS: [&str; 12] = [".git", "node_modules", "target", "__pycache__", ".venv", "venv", ".tox", ".mypy_cache", ".pytest_cache", ".gradle", ".cache", ".DS_Store"];
/// At most this many files outside repositories are searched.
const MAX_LOOSE: usize = 20_000;

/// Where a repository sits in the workspace tree: its folder relative to the
/// workspace ("" when it is the workspace), or its name when it lies outside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub prefix: String,
    pub repo: u64,
}

/// The workspace tree as far as it is open: workspace-relative paths, and the
/// repositories in it.
#[derive(Default)]
pub struct Listing {
    pub files: Vec<String>,
    /// Every folder seen, closed and empty ones too.
    pub dirs: Vec<String>,
    pub mounts: Vec<Mount>,
}

#[derive(Default)]
pub struct Explorer {
    /// Hash of what the list was made with (a change reloads it).
    pub stamp: u64,
    pub loading: bool,
    /// Workspace-relative paths ('/' separated).
    pub files: Vec<String>,
    pub dirs: Vec<String>,
    pub mounts: Vec<Mount>,
    /// Only the active repository, instead of the whole workspace folder.
    pub repo_mode: bool,
    pub rows: Vec<FRow>,
    /// Folders shown open (all others are closed, like VSCode).
    pub open: HashSet<String>,
    pub sel: usize,
    pub scroll: usize,
    pub error: Option<String>,
}

/// Where each repository goes in the tree of the workspace folder `root`.
pub fn mounts(root: &Path, repos: &[(u64, PathBuf, String)]) -> Vec<Mount> {
    let mut out: Vec<Mount> = vec![];
    for (id, path, name) in repos {
        let prefix = match path.strip_prefix(root) {
            Ok(rel) => rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"),
            Err(_) => {
                // Outside the workspace folder: at the top, by name.
                let mut p = name.clone();
                let mut k = 2;
                while out.iter().any(|m| m.prefix == p) {
                    p = format!("{name} ({k})");
                    k += 1;
                }
                p
            }
        };
        out.push(Mount { prefix, repo: *id });
    }
    out
}

/// What is on disk under `root`, git-ignored files too, and the repositories
/// that lie outside it. Only the folders in `open` are read, so a closed
/// `node_modules` costs nothing.
pub fn list_workspace(root: &Path, repos: &[(u64, PathBuf, String)], open: &HashSet<String>) -> Result<Listing, String> {
    let mut out = Listing { mounts: mounts(root, repos), ..Default::default() };
    // A workspace folder inside a repository shows that repository instead.
    if !repos.iter().any(|(_, p, _)| root != p && root.starts_with(p)) {
        let entries = read_entries(root, usize::MAX).map_err(|e| format!("{}: {e}", root.display()))?;
        list_entries(root, "", entries, open, &mut out);
    }
    for ((_, path, _), prefix) in repos.iter().zip(out.mounts.iter().map(|m| m.prefix.clone()).collect::<Vec<_>>()) {
        if !path.starts_with(root) {
            list_dir(path, &prefix, false, open, &mut out);
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    File,
    Dir,
    /// A link to a folder.
    DirLink,
}

/// The entries of a folder, at most `max`; git's own `.git` is left out.
fn read_entries(dir: &Path, max: usize) -> std::io::Result<Vec<(String, Entry)>> {
    let entries = std::fs::read_dir(dir)?.flatten().filter(|e| e.file_name() != ".git").filter_map(|e| {
        let ft = e.file_type().ok()?;
        let kind = if ft.is_dir() {
            Entry::Dir
        } else if ft.is_file() {
            Entry::File
        } else if ft.is_symlink() {
            match std::fs::metadata(e.path()) {
                Ok(m) if m.is_dir() => Entry::DirLink,
                Ok(m) if !m.is_file() => return None,
                // Broken links are shown too.
                _ => Entry::File,
            }
        } else {
            // Sockets, pipes and devices: nothing to open.
            return None;
        };
        Some((e.file_name().to_string_lossy().into_owned(), kind))
    });
    Ok(entries.take(max).collect())
}

/// Add folder `rel`, and what is in it when it is open. A folder holding just
/// one folder is read even when closed: the tree shows the two as one row.
fn list_dir(dir: &Path, rel: &str, link: bool, open: &HashSet<String>, out: &mut Listing) {
    out.dirs.push(rel.to_string());
    let is_open = open.contains(rel);
    // Closed links are not followed: no loops.
    if link && !is_open {
        return;
    }
    // Folders that cannot be read look empty.
    let entries = read_entries(dir, if is_open { usize::MAX } else { 2 }).unwrap_or_default();
    if is_open || matches!(entries[..], [(_, Entry::Dir)]) {
        list_entries(dir, rel, entries, open, out);
    }
}

fn list_entries(dir: &Path, rel: &str, entries: Vec<(String, Entry)>, open: &HashSet<String>, out: &mut Listing) {
    for (name, kind) in entries {
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        match kind {
            Entry::File => out.files.push(path),
            _ => list_dir(&dir.join(&name), &path, kind == Entry::DirLink, open, out),
        }
    }
}

/// `path` is `dir` or inside it.
pub fn under(path: &str, dir: &str) -> bool {
    dir.is_empty() || path == dir || (path.starts_with(dir) && path.as_bytes().get(dir.len()) == Some(&b'/'))
}

/// The files of the workspace folder outside its repositories.
pub fn loose_files(root: &Path, mounts: &[Mount]) -> Vec<String> {
    let skip: HashSet<&str> = mounts.iter().map(|m| m.prefix.as_str()).collect();
    let (mut out, mut n) = (vec![], 0);
    walk_loose(root, "", &skip, &mut out, &mut n, 0);
    out
}

fn walk_loose(dir: &Path, rel: &str, skip: &HashSet<&str>, out: &mut Vec<String>, n: &mut usize, depth: u8) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if *n >= MAX_LOOSE {
            return;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if skip.contains(path.as_str()) {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        // Links are followed to files only: no loops.
        let is_dir = ft.is_dir();
        let is_file = ft.is_file() || (ft.is_symlink() && e.path().is_file());
        if is_dir {
            // Bare repositories: git's own files.
            let bare = e.path().join("HEAD").is_file() && e.path().join("objects").is_dir() && e.path().join("refs").is_dir();
            if depth < 16 && !SKIP_DIRS.contains(&name.as_str()) && !bare {
                walk_loose(&e.path(), &path, skip, out, n, depth + 1);
            }
        } else if is_file {
            out.push(path);
            *n += 1;
        }
    }
}

impl Explorer {
    pub fn set_files(&mut self, l: Listing) {
        let keep = self.selected_path();
        (self.files, self.dirs, self.mounts) = (l.files, l.dirs, l.mounts);
        self.rebuild();
        if let Some(p) = keep {
            self.select_path(&p);
        }
    }

    pub fn rebuild(&mut self) {
        // Every folder not open is collapsed.
        let mut dirs: HashSet<String> = self.dirs.iter().cloned().collect();
        for f in &self.files {
            let mut end = 0;
            while let Some(i) = f[end..].find('/') {
                end += i;
                dirs.insert(f[..end].to_string());
                end += 1;
            }
        }
        let collapsed: HashSet<String> = dirs.into_iter().filter(|d| !self.open.contains(d)).collect();
        let paths: Vec<&str> = self.files.iter().map(|s| s.as_str()).collect();
        let stops: HashSet<String> = self.mounts.iter().map(|m| m.prefix.clone()).collect();
        self.rows = tree::build_with(&paths, &self.dirs, true, &collapsed, &stops);
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
    }

    pub fn row_path(&self, i: usize) -> Option<(&str, bool)> {
        match self.rows.get(i)? {
            FRow::Dir { path, .. } => Some((path, true)),
            FRow::File { idx, .. } => Some((&self.files[*idx], false)),
        }
    }

    pub fn selected_path(&self) -> Option<String> {
        self.row_path(self.sel).map(|(p, _)| p.to_string())
    }

    fn select_path(&mut self, p: &str) {
        if let Some(i) = (0..self.rows.len()).find(|i| self.row_path(*i).is_some_and(|(q, _)| q == p)) {
            self.sel = i;
        }
    }

    /// Open or close a folder row; true when it was a folder.
    pub fn toggle(&mut self, i: usize) -> bool {
        let Some(FRow::Dir { path, .. }) = self.rows.get(i).cloned() else { return false };
        if !self.open.remove(&path) {
            self.open.insert(path);
        }
        self.sel = i;
        self.rebuild();
        true
    }

    /// Open every folder down to `path` and select it.
    pub fn reveal(&mut self, path: &str) {
        let mut end = 0;
        while let Some(i) = path[end..].find('/') {
            end += i;
            self.open.insert(path[..end].to_string());
            end += 1;
        }
        // Its folder may not have been read yet.
        if !self.files.iter().any(|f| f == path) {
            self.files.push(path.to_string());
        }
        self.rebuild();
        self.select_path(path);
    }

    /// Switch between the whole workspace and the active repository (remembered).
    pub fn toggle_mode(&mut self) {
        self.repo_mode = !self.repo_mode;
        crate::theme::config_set("files_view", toml::Value::String(if self.repo_mode { "repo" } else { "workspace" }.into()));
        self.files.clear();
        self.dirs.clear();
        self.rows.clear();
        self.open.clear();
        (self.sel, self.scroll, self.stamp) = (0, 0, 0);
    }

    /// The repository holding workspace path `path`, and the path inside it
    /// (`WORKSPACE` and the path itself when no repository holds it).
    pub fn locate(&self, path: &str) -> (u64, String) {
        let m = self.mounts.iter().filter(|m| under(path, &m.prefix)).max_by_key(|m| m.prefix.len());
        match m {
            Some(m) if m.prefix.is_empty() => (m.repo, path.to_string()),
            Some(m) => (m.repo, path[m.prefix.len()..].trim_start_matches('/').to_string()),
            None => (WORKSPACE, path.to_string()),
        }
    }

    /// The workspace path of `path` in repository `repo`.
    pub fn workspace_path(&self, repo: u64, path: &str) -> String {
        match self.mounts.iter().find(|m| m.repo == repo) {
            Some(m) if !m.prefix.is_empty() => format!("{}/{path}", m.prefix),
            _ => path.to_string(),
        }
    }

    /// The repository whose folder row is `path`.
    pub fn mount_at(&self, path: &str) -> Option<u64> {
        self.mounts.iter().find(|m| m.prefix == path).map(|m| m.repo)
    }

    /// The folder row that holds row `i`.
    pub fn parent(&self, i: usize) -> Option<usize> {
        let depth = match self.rows.get(i)? {
            FRow::Dir { depth, .. } | FRow::File { depth, .. } => *depth,
        };
        (0..i).rev().find(|j| matches!(self.rows[*j], FRow::Dir { depth: d, .. } if d + 1 == depth))
    }
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub line: usize,
    pub text: String,
    /// Byte ranges of the matches in `text`.
    pub ranges: Vec<(usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct FileHits {
    pub repo: u64,
    pub repo_name: String,
    pub path: String,
    pub matches: Vec<Match>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SField {
    Query,
    Include,
}

/// A row of the results. `depth` is the indentation (folders in tree view).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SRow {
    /// Repository header (index of its first file).
    Repo(usize),
    /// Folder (tree view): repository, path, label (compacted chain), depth.
    Dir(u64, String, String, u16),
    File(usize, u16),
    Match(usize, usize, u16),
}

pub struct Search {
    pub query: TextEdit,
    pub include: TextEdit,
    pub field: Option<SField>,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    /// Search every repository (else only the active one).
    pub all: bool,
    pub generation: u64,
    pub running: bool,
    pub results: Vec<FileHits>,
    pub total: usize,
    pub truncated: bool,
    pub error: Option<String>,
    pub collapsed: HashSet<(u64, String)>,
    /// Collapsed folders in tree view.
    pub dir_collapsed: HashSet<(u64, String)>,
    /// Results as a folder tree (else a flat list of files).
    pub tree: bool,
    pub rows: Vec<SRow>,
    pub sel: usize,
    pub scroll: usize,
}

impl Default for Search {
    fn default() -> Self {
        Search {
            query: TextEdit::new(false),
            include: TextEdit::new(false),
            field: Some(SField::Query),
            case: false,
            word: false,
            regex: false,
            all: true,
            generation: 0,
            running: false,
            results: vec![],
            total: 0,
            truncated: false,
            error: None,
            collapsed: HashSet::new(),
            dir_collapsed: HashSet::new(),
            tree: crate::theme::config_get("search_view").and_then(|v| v.as_str().map(|s| s == "tree")).unwrap_or(false),
            rows: vec![],
            sel: 0,
            scroll: 0,
        }
    }
}

/// What to search for.
#[derive(Clone, Debug)]
pub struct Query {
    pub text: String,
    pub include: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

pub const MAX_MATCHES: usize = 5000;

impl Search {
    pub fn query(&self) -> Query {
        Query { text: self.query.text(), include: self.include.text(), case: self.case, word: self.word, regex: self.regex }
    }

    pub fn rebuild(&mut self) {
        self.rows.clear();
        let multi = self.results.iter().map(|f| f.repo).collect::<HashSet<_>>().len() > 1;
        // Results come sorted by repository: one chunk per repository.
        let mut s = 0;
        while s < self.results.len() {
            let repo = self.results[s].repo;
            let e = (s..self.results.len()).find(|i| self.results[*i].repo != repo).unwrap_or(self.results.len());
            if multi {
                self.rows.push(SRow::Repo(s));
            }
            if self.tree {
                let paths: Vec<&str> = self.results[s..e].iter().map(|f| f.path.as_str()).collect();
                let collapsed: HashSet<String> = self.dir_collapsed.iter().filter(|(r, _)| *r == repo).map(|(_, p)| p.clone()).collect();
                for row in tree::build(&paths, true, &collapsed) {
                    match row {
                        FRow::Dir { path, label, depth } => self.rows.push(SRow::Dir(repo, path, label, depth)),
                        FRow::File { idx, depth } => self.push_file(s + idx, depth),
                    }
                }
            } else {
                for fi in s..e {
                    self.push_file(fi, 0);
                }
            }
            s = e;
        }
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
    }

    fn push_file(&mut self, fi: usize, depth: u16) {
        let f = &self.results[fi];
        self.rows.push(SRow::File(fi, depth));
        if !self.collapsed.contains(&(f.repo, f.path.clone())) {
            self.rows.extend((0..f.matches.len()).map(|mi| SRow::Match(fi, mi, depth + 1)));
        }
    }

    /// Everything folded to the top level (files, and folders in tree view).
    pub fn all_collapsed(&self) -> bool {
        !self.results.is_empty() && self.rows.iter().all(|r| !matches!(r, SRow::Match(..)))
    }

    /// Fold every file (and folder) away, or unfold all when already folded.
    pub fn collapse_all(&mut self) {
        if self.all_collapsed() {
            self.collapsed.clear();
            self.dir_collapsed.clear();
        } else {
            self.collapsed = self.results.iter().map(|f| (f.repo, f.path.clone())).collect();
            if self.tree {
                // The top folders of each repository.
                for f in &self.results {
                    if let Some((top, _)) = f.path.split_once('/') {
                        self.dir_collapsed.insert((f.repo, top.to_string()));
                    }
                }
            }
        }
        self.sel = 0;
        self.scroll = 0;
        self.rebuild();
    }

    pub fn toggle_dir(&mut self, repo: u64, path: &str) {
        let key = (repo, path.to_string());
        if !self.dir_collapsed.remove(&key) {
            self.dir_collapsed.insert(key);
        }
        let sel = self.rows.get(self.sel).cloned();
        self.rebuild();
        if let Some(i) = sel.and_then(|r| self.rows.iter().position(|x| *x == r)) {
            self.sel = i;
        }
    }

    pub fn toggle_tree(&mut self) {
        self.tree = !self.tree;
        crate::theme::config_set("search_view", toml::Value::String(if self.tree { "tree" } else { "list" }.into()));
        self.sel = 0;
        self.scroll = 0;
        self.rebuild();
    }

    pub fn set_results(&mut self, mut files: Vec<FileHits>, truncated: bool) {
        files.sort_by(|a, b| (&a.repo_name, &a.path).cmp(&(&b.repo_name, &b.path)));
        self.total = files.iter().map(|f| f.matches.len()).sum();
        self.results = files;
        self.truncated = truncated;
        self.sel = 0;
        self.scroll = 0;
        self.rebuild();
    }

    pub fn toggle_file(&mut self, fi: usize) {
        let Some(f) = self.results.get(fi) else { return };
        let key = (f.repo, f.path.clone());
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        self.rebuild();
        if let Some(i) = self.rows.iter().position(|r| matches!(r, SRow::File(f, _) if *f == fi)) {
            self.sel = i;
        }
    }
}

/// Turn a comma separated list of globs ("*.rs, src/**") into git pathspecs.
fn pathspecs(include: &str) -> Vec<String> {
    include
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|g| {
            let (neg, g) = match g.strip_prefix('!') {
                Some(rest) => (true, rest),
                None => (false, g),
            };
            let g = g.trim_start_matches("./");
            let glob = if g.contains('/') { g.to_string() } else { format!("**/{g}") };
            if neg { format!(":(glob,exclude){glob}") } else { format!(":(glob){glob}") }
        })
        .collect()
}

/// Search one repository with `git grep`. Returns the hits and whether the
/// output was cut at `limit` matches.
pub fn grep(root: &Path, repo: u64, repo_name: &str, q: &Query, limit: usize) -> Result<(Vec<FileHits>, bool), String> {
    let mut cmd = crate::git::git_cmd(root);
    // Only the matches are colored, so their positions can be read back.
    for k in ["filename", "linenumber", "separator", "column", "function", "selected", "context"] {
        cmd.arg("-c").arg(format!("color.grep.{k}="));
    }
    cmd.args(["grep", "--color=always", "-n", "-I", "-z", "--untracked", "--no-recurse-submodules"]);
    if !q.case {
        cmd.arg("-i");
    }
    if q.word {
        cmd.arg("-w");
    }
    cmd.arg(if q.regex { "-E" } else { "-F" });
    cmd.arg("-e").arg(&q.text);
    let specs = pathspecs(&q.include);
    if !specs.is_empty() {
        cmd.arg("--");
        cmd.args(&specs);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    // 1: nothing found.
    if !out.status.success() && out.status.code() != Some(1) {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { "git grep failed".into() } else { err });
    }
    Ok(parse_grep(&out.stdout, repo, repo_name, limit))
}

/// `path` matches the "files to include" field (globs, `!` excludes), as the
/// pathspecs given to `git grep` do.
fn included(include: &str, path: &str) -> bool {
    let mut any_pos = false;
    let mut pos = false;
    for g in include.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (neg, g) = match g.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, g),
        };
        let g = g.trim_start_matches("./");
        let pat = if g.contains('/') { g.to_string() } else { format!("**/{g}") };
        let m = glob(pat.as_bytes(), path.as_bytes());
        if neg && m {
            return false;
        }
        if !neg {
            any_pos = true;
            pos |= m;
        }
    }
    !any_pos || pos
}

/// Glob match: `*` and `?` within a name, `**` across folders.
fn glob(p: &[u8], s: &[u8]) -> bool {
    if p.is_empty() {
        return s.is_empty();
    }
    if p.starts_with(b"**/") {
        return glob(&p[3..], s) || s.iter().enumerate().any(|(i, c)| *c == b'/' && glob(p, &s[i + 1..]));
    }
    if p.starts_with(b"**") {
        return (0..=s.len()).any(|i| glob(&p[2..], &s[i..]));
    }
    match p[0] {
        b'*' => {
            let stop = s.iter().position(|c| *c == b'/').unwrap_or(s.len());
            (0..=stop).any(|i| glob(&p[1..], &s[i..]))
        }
        b'?' => !s.is_empty() && s[0] != b'/' && glob(&p[1..], &s[1..]),
        c => !s.is_empty() && s[0] == c && glob(&p[1..], &s[1..]),
    }
}

/// Search the files of the workspace folder outside its repositories
/// (`git grep --no-index`, the same files the Files view lists).
pub fn grep_loose(root: &Path, files: &[String], name: &str, q: &Query, limit: usize) -> Result<(Vec<FileHits>, bool), String> {
    let files: Vec<&String> = files.iter().filter(|f| included(&q.include, f)).collect();
    let mut all: Vec<FileHits> = vec![];
    let mut left = limit;
    for chunk in files.chunks(400) {
        let mut cmd = std::process::Command::new("git");
        cmd.current_dir(root);
        for k in ["filename", "linenumber", "separator", "column", "function", "selected", "context"] {
            cmd.arg("-c").arg(format!("color.grep.{k}="));
        }
        cmd.args(["grep", "--no-index", "--color=always", "-n", "-I", "-z"]);
        if !q.case {
            cmd.arg("-i");
        }
        if q.word {
            cmd.arg("-w");
        }
        cmd.arg(if q.regex { "-E" } else { "-F" });
        cmd.arg("-e").arg(&q.text);
        cmd.arg("--");
        // Literal paths: no pathspec magic in file names.
        cmd.env("GIT_LITERAL_PATHSPECS", "1");
        cmd.args(chunk.iter().map(|f| f.as_str()));
        let out = cmd.output().map_err(|e| e.to_string())?;
        if !out.status.success() && out.status.code() != Some(1) {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() { "git grep failed".into() } else { err });
        }
        let (f, cut) = parse_grep(&out.stdout, WORKSPACE, name, left);
        left -= f.iter().map(|f| f.matches.len()).sum::<usize>().min(left);
        all.extend(f);
        if cut || left == 0 {
            return Ok((all, true));
        }
    }
    Ok((all, false))
}

pub fn parse_grep(out: &[u8], repo: u64, repo_name: &str, limit: usize) -> (Vec<FileHits>, bool) {
    let mut files: Vec<FileHits> = vec![];
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut n = 0;
    for line in out.split(|b| *b == b'\n') {
        let mut parts = line.splitn(3, |b| *b == 0);
        let (Some(path), Some(no), Some(text)) = (parts.next(), parts.next(), parts.next()) else { continue };
        if n >= limit {
            return (files, true);
        }
        let path = String::from_utf8_lossy(path).into_owned();
        let Ok(no) = String::from_utf8_lossy(no).parse::<usize>() else { continue };
        let (text, ranges) = strip_matches(&String::from_utf8_lossy(text));
        let fi = *index.entry(path.clone()).or_insert_with(|| {
            files.push(FileHits { repo, repo_name: repo_name.to_string(), path, matches: vec![] });
            files.len() - 1
        });
        files[fi].matches.push(Match { line: no, text, ranges });
        n += 1;
    }
    (files, false)
}

/// Remove SGR escapes; the colored parts are the matches.
fn strip_matches(s: &str) -> (String, Vec<(usize, usize)>) {
    let mut text = String::with_capacity(s.len());
    let mut ranges = vec![];
    let mut start: Option<usize> = None;
    let mut rest = s;
    while let Some(i) = rest.find("\x1b[") {
        text.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(end) = after.find('m') else {
            rest = after;
            break;
        };
        let params = &after[..end];
        if params.is_empty() || params == "0" {
            if let Some(st) = start.take() {
                if text.len() > st {
                    ranges.push((st, text.len()));
                }
            }
        } else if start.is_none() {
            start = Some(text.len());
        }
        rest = &after[end + 1..];
    }
    text.push_str(rest);
    if let Some(st) = start {
        ranges.push((st, text.len()));
    }
    (text, ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_match_loose_files() {
        assert!(included("", "a/b.rs"));
        assert!(included("*.rs", "a/b.rs"));
        assert!(included("*.rs", "b.rs"));
        assert!(!included("*.rs", "a/b.ts"));
        assert!(included("src/**", "src/x/y.ts"));
        assert!(!included("src/**", "lib/src.ts"));
        assert!(!included("*.rs, !gen/**", "gen/a.rs"));
        assert!(included("!*.lock", "Cargo.toml"));
        assert!(!included("!*.lock", "x/Cargo.lock"));
    }

    #[test]
    fn grep_output() {
        let out = b"src/a.rs\x001\x00\x1b[1;31muse\x1b[m x::{\x1b[1;31mUse\x1b[mr};\nREADME.md\x0012\x00no \x1b[1;31muse\x1b[m\nsrc/a.rs\x009\x00\x1b[1;31muse\x1b[m\n";
        let (f, cut) = parse_grep(out, 1, "api", 100);
        assert!(!cut);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].path, "src/a.rs");
        assert_eq!(f[0].matches[0], Match { line: 1, text: "use x::{User};".into(), ranges: vec![(0, 3), (8, 11)] });
        assert_eq!(f[0].matches[1].line, 9);
        assert_eq!(f[1].matches[0].ranges, vec![(3, 6)]);
        let (_, cut) = parse_grep(out, 1, "api", 2);
        assert!(cut);
    }

    #[test]
    fn search_tree_and_collapse_all() {
        let m = |l| Match { line: l, text: "x".into(), ranges: vec![(0, 1)] };
        let f = |p: &str| FileHits { repo: 1, repo_name: "api".into(), path: p.into(), matches: vec![m(1), m(2)] };
        let mut s = Search { tree: false, ..Default::default() };
        s.set_results(vec![f("src/a.rs"), f("src/ui/b.rs"), f("README.md")], false);
        // List: 3 files, 2 matches each.
        assert_eq!(s.rows.len(), 9);
        s.tree = true;
        s.rebuild();
        // Tree: README.md, src/, a.rs, ui/, b.rs (+ matches).
        let dirs: Vec<_> = s.rows.iter().filter_map(|r| if let SRow::Dir(_, p, _, d) = r { Some((p.as_str(), *d)) } else { None }).collect();
        assert_eq!(dirs, vec![("src", 0), ("src/ui", 1)]);
        // Sorted by path: README.md, src/a.rs, src/ui/b.rs (depth 2, its matches 3).
        assert!(s.rows.contains(&SRow::Match(2, 0, 3)));
        s.collapse_all();
        assert!(s.all_collapsed());
        assert_eq!(s.rows.len(), 2, "{:?}", s.rows);
        s.collapse_all();
        assert_eq!(s.rows.len(), 11);
    }

    #[test]
    fn include_globs() {
        assert_eq!(pathspecs("*.rs, src/**, !*.md"), vec![":(glob)**/*.rs", ":(glob)src/**", ":(glob,exclude)**/*.md"]);
    }

    #[test]
    fn explorer_tree() {
        let mut e = Explorer::default();
        e.set_files(Listing { files: vec!["README.md".into(), "src/main.rs".into(), "src/ui/a.rs".into()], ..Default::default() });
        assert_eq!(e.rows.len(), 2);
        assert!(e.toggle(0));
        assert_eq!(e.rows.len(), 4);
        e.reveal("src/ui/a.rs");
        assert_eq!(e.selected_path().as_deref(), Some("src/ui/a.rs"));
        assert_eq!(e.parent(e.sel), Some(1));
    }

    #[test]
    fn lists_everything_but_git() {
        let tmp = std::env::temp_dir().join(format!("revisor-explore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (ws, out) = (tmp.join("ws"), tmp.join("web"));
        for d in ["ws/.git", "ws/target/debug", "ws/node_modules/a", "ws/node_modules/b", "ws/empty", "web"] {
            std::fs::create_dir_all(tmp.join(d)).unwrap();
        }
        for f in ["ws/.gitignore", "ws/.env", "ws/.git/HEAD", "ws/target/debug/bin", "ws/node_modules/a/i.js", "web/x.html"] {
            std::fs::write(tmp.join(f), "target\nnode_modules\n.env\n").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&ws, ws.join("empty/loop")).unwrap();
        let repos = vec![(1, ws.clone(), "ws".to_string()), (2, out, "web".to_string())];
        let list = |open: &[&str]| {
            let mut l = list_workspace(&ws, &repos, &open.iter().map(|s| s.to_string()).collect()).unwrap();
            l.files.sort();
            l.dirs.sort();
            l
        };
        let l = list(&[]);
        assert_eq!(l.files, [".env", ".gitignore"]);
        // `target` holds only `debug`: both are known, to show them as one row.
        for d in ["empty", "node_modules", "target", "target/debug", "web"] {
            assert!(l.dirs.iter().any(|x| x == d), "{d}: {:?}", l.dirs);
        }
        assert!(!l.dirs.iter().any(|d| d.starts_with(".git") || d.starts_with("node_modules/")));
        let l = list(&["node_modules", "target/debug", "web", "empty"]);
        assert_eq!(l.files, [".env", ".gitignore", "target/debug/bin", "web/x.html"]);
        assert!(l.dirs.iter().any(|d| d == "node_modules/b"));
        assert!(!l.dirs.iter().any(|d| d.starts_with("empty/loop/")));
        // Closed and empty folders have a row.
        let mut e = Explorer::default();
        e.set_files(list(&[]));
        let rows: Vec<&str> = (0..e.rows.len()).filter_map(|i| e.row_path(i)).map(|(p, _)| p).collect();
        assert_eq!(rows, ["empty", "node_modules", "target/debug", "web", ".env", ".gitignore"]);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn workspace_tree_and_locate() {
        let root = Path::new("/ws");
        let repos = vec![(1, PathBuf::from("/ws/services/api"), "api".to_string()), (2, PathBuf::from("/elsewhere/web"), "web".to_string()), (3, PathBuf::from("/ws/services/api/vendor/lib"), "lib".to_string())];
        let m = mounts(root, &repos);
        assert_eq!(m.iter().map(|m| m.prefix.as_str()).collect::<Vec<_>>(), vec!["services/api", "web", "services/api/vendor/lib"]);
        let mut e = Explorer::default();
        e.set_files(Listing {
            files: vec!["run.sh".into(), "services/api/src/main.rs".into(), "services/api/vendor/lib/x.c".into(), "web/index.html".into()],
            mounts: m,
            ..Default::default()
        });
        assert_eq!(e.locate("run.sh"), (WORKSPACE, "run.sh".to_string()));
        assert_eq!(e.locate("services/api/src/main.rs"), (1, "src/main.rs".to_string()));
        // The deepest repository wins.
        assert_eq!(e.locate("services/api/vendor/lib/x.c"), (3, "x.c".to_string()));
        assert_eq!(e.locate("web/index.html"), (2, "index.html".to_string()));
        assert_eq!(e.workspace_path(1, "src/main.rs"), "services/api/src/main.rs");
        assert_eq!(e.workspace_path(WORKSPACE, "run.sh"), "run.sh");
        // `services` holds only the api repository: its row stops at the repository.
        assert!(e.rows.iter().any(|r| matches!(r, crate::tree::FRow::Dir { path, .. } if path == "services")));
        assert_eq!(e.mount_at("services/api"), Some(1));
        assert!(!under("services/apix", "services/api"));
    }
}
