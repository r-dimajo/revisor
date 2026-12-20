//! Thin layer over the `git` CLI: running commands and parsing their output.
//!
//! Every function here is blocking and is meant to be called from a worker
//! thread, never from the UI thread.

use anyhow::{Result, bail};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

// ---------------------------------------------------------------------------
// Running git
// ---------------------------------------------------------------------------

pub fn git_cmd(repo: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(repo)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Detach from the controlling terminal so that nothing (ssh passphrase
    // prompts, editors, ...) can scribble over the TUI.
    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    c
}

// ---------------------------------------------------------------------------
// Output log (the OUTPUT pane): every git invocation with timing and output
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub seq: u64,
    pub time: chrono::DateTime<chrono::Local>,
    pub repo: String,
    pub cmd: String,
    pub millis: u128,
    pub code: i32,
    pub ok: bool,
    /// Started by a user action (vs. background refresh).
    pub user: bool,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

static LOG: std::sync::Mutex<Vec<LogEntry>> = std::sync::Mutex::new(Vec::new());
static LOG_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const LOG_MAX: usize = 4000;
const LOG_LINES: usize = 400;

thread_local! {
    static USER_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Mark the current worker thread as running a user-requested operation.
pub fn mark_user_thread() {
    USER_THREAD.with(|c| c.set(true));
}

/// Sequence number of the most recent log entry (cheap change detection).
pub fn log_seq() -> u64 {
    LOG_SEQ.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn log_snapshot() -> Vec<LogEntry> {
    LOG.lock().map(|l| l.clone()).unwrap_or_default()
}

pub fn log_clear() {
    if let Ok(mut l) = LOG.lock() {
        l.clear();
    }
    LOG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn clean_lines(b: &[u8]) -> Vec<String> {
    let s = String::from_utf8_lossy(b);
    let mut v: Vec<String> = s
        .lines()
        // progress output rewrites the line with \r: keep the final state
        .map(|l| l.rsplit('\r').find(|p| !p.trim().is_empty()).unwrap_or("").trim_end().to_string())
        .collect();
    while v.last().map(|l| l.is_empty()).unwrap_or(false) {
        v.pop();
    }
    if v.len() > LOG_LINES {
        let n = v.len() - LOG_LINES;
        v.truncate(LOG_LINES);
        v.push(format!("… {n} more lines"));
    }
    v
}

fn record(repo: &Path, args: &[&str], millis: u128, code: i32, ok: bool, stdout: &[u8], stderr: &[u8]) {
    let user = USER_THREAD.with(|c| c.get());
    let quoted: Vec<String> = args.iter().map(|a| if a.contains(' ') || a.is_empty() { format!("\"{a}\"") } else { a.to_string() }).collect();
    // Big read-only outputs (log, diff) are not interesting in the log.
    let keep_stdout = user || !ok;
    let seq = LOG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let e = LogEntry {
        seq,
        time: chrono::Local::now(),
        repo: repo.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        cmd: format!("git {}", quoted.join(" ")),
        millis,
        code,
        ok,
        user,
        stdout: if keep_stdout { clean_lines(stdout) } else { vec![] },
        stderr: clean_lines(stderr),
    };
    if let Ok(mut l) = LOG.lock() {
        l.push(e);
        if l.len() > LOG_MAX {
            let n = l.len() - LOG_MAX;
            l.drain(..n);
        }
    }
}

/// Run git and return stdout. Fails with stderr when the exit code is not in `ok_codes`.
pub fn run_codes(repo: &Path, args: &[&str], input: Option<&str>, ok_codes: &[i32]) -> Result<String> {
    let start = std::time::Instant::now();
    let mut cmd = git_cmd(repo);
    cmd.args(args);
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            record(repo, args, 0, -1, false, b"", format!("failed to run git: {e}").as_bytes());
            bail!("failed to run git: {e}");
        }
    };
    if let Some(input) = input {
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input.as_bytes())?;
        }
    }
    let out = child.wait_with_output()?;
    let code = out.status.code().unwrap_or(-1);
    let ok = ok_codes.contains(&code);
    record(repo, args, start.elapsed().as_millis(), code, ok, &out.stdout, &out.stderr);
    if !ok {
        let stderr = clean_lines(&out.stderr).join("\n").trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let msg = if !stderr.is_empty() { stderr } else if !stdout.is_empty() { stdout } else { format!("git {} failed ({code})", args.join(" ")) };
        bail!(msg);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn run(repo: &Path, args: &[&str]) -> Result<String> {
    run_codes(repo, args, None, &[0])
}

pub fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

pub fn absolute_git_dir(repo: &Path) -> Option<PathBuf> {
    run(repo, &["rev-parse", "--absolute-git-dir"]).ok().map(|s| PathBuf::from(s.trim()))
}

// ---------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub orig: Option<String>,
    /// VSCode-like letter: M A D R C T U (untracked) ! (conflict)
    pub code: char,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Merge,
    Staged,
    Changes,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub branch: Option<String>,
    pub head_oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub staged: Vec<FileEntry>,
    pub unstaged: Vec<FileEntry>,
    pub conflicts: Vec<FileEntry>,
    pub state: Option<RepoState>,
    /// Hash of refs + HEAD: changes whenever the graph needs reloading.
    pub fingerprint: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoState {
    Merging,
    Rebasing,
    CherryPicking,
    Reverting,
}

impl RepoState {
    pub fn label(self) -> &'static str {
        match self {
            RepoState::Merging => "MERGING",
            RepoState::Rebasing => "REBASING",
            RepoState::CherryPicking => "CHERRY-PICKING",
            RepoState::Reverting => "REVERTING",
        }
    }
    pub fn command(self) -> &'static str {
        match self {
            RepoState::Merging => "merge",
            RepoState::Rebasing => "rebase",
            RepoState::CherryPicking => "cherry-pick",
            RepoState::Reverting => "revert",
        }
    }
}

impl Status {
    pub fn change_count(&self) -> usize {
        self.staged.len() + self.unstaged.len() + self.conflicts.len()
    }
    pub fn is_dirty(&self) -> bool {
        self.change_count() > 0
    }
    pub fn group(&self, g: Group) -> &Vec<FileEntry> {
        match g {
            Group::Merge => &self.conflicts,
            Group::Staged => &self.staged,
            Group::Changes => &self.unstaged,
        }
    }
}

fn status_letter(c: char) -> char {
    match c {
        'M' | 'T' => 'M',
        'A' => 'A',
        'D' => 'D',
        'R' => 'R',
        'C' => 'C',
        _ => 'M',
    }
}

pub fn load_status(repo: &Path, git_dir: &Path) -> Result<Status> {
    let out = run(repo, &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])?;
    let mut st = Status::default();
    let mut toks = out.split('\0').peekable();
    while let Some(tok) = toks.next() {
        if tok.is_empty() {
            continue;
        }
        if let Some(rest) = tok.strip_prefix("# ") {
            let (k, v) = rest.split_once(' ').unwrap_or((rest, ""));
            match k {
                "branch.oid" if v != "(initial)" => st.head_oid = Some(v.to_string()),
                "branch.head" if v != "(detached)" => st.branch = Some(v.to_string()),
                "branch.upstream" => st.upstream = Some(v.to_string()),
                "branch.ab" => {
                    for p in v.split(' ') {
                        if let Some(a) = p.strip_prefix('+') {
                            st.ahead = a.parse().unwrap_or(0);
                        } else if let Some(b) = p.strip_prefix('-') {
                            st.behind = b.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let kind = tok.as_bytes()[0];
        match kind {
            b'1' | b'2' => {
                let n = if kind == b'1' { 9 } else { 10 };
                let f: Vec<&str> = tok.splitn(n, ' ').collect();
                if f.len() < n {
                    continue;
                }
                let xy: Vec<char> = f[1].chars().collect();
                let path = f[n - 1].to_string();
                let orig = if kind == b'2' { toks.next().map(|s| s.to_string()) } else { None };
                if xy[0] != '.' {
                    st.staged.push(FileEntry { path: path.clone(), orig: orig.clone(), code: status_letter(xy[0]) });
                }
                if xy[1] != '.' {
                    st.unstaged.push(FileEntry { path, orig: None, code: status_letter(xy[1]) });
                }
            }
            b'u' => {
                let f: Vec<&str> = tok.splitn(11, ' ').collect();
                if let Some(p) = f.get(10) {
                    st.conflicts.push(FileEntry { path: p.to_string(), orig: None, code: '!' });
                }
            }
            b'?' => st.unstaged.push(FileEntry { path: tok[2..].to_string(), orig: None, code: 'U' }),
            _ => {}
        }
    }
    st.state = if git_dir.join("MERGE_HEAD").exists() {
        Some(RepoState::Merging)
    } else if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        Some(RepoState::Rebasing)
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        Some(RepoState::CherryPicking)
    } else if git_dir.join("REVERT_HEAD").exists() {
        Some(RepoState::Reverting)
    } else {
        None
    };
    let refs = run(repo, &["for-each-ref", "--format=%(objectname) %(refname)"]).unwrap_or_default();
    let mut h = DefaultHasher::new();
    refs.hash(&mut h);
    st.head_oid.hash(&mut h);
    st.branch.hash(&mut h);
    st.fingerprint = h.finish();
    Ok(st)
}

// ---------------------------------------------------------------------------
// Graph data
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
    Local,
    Remote { remote: String },
    Tag,
}

#[derive(Clone, Debug)]
pub struct RefLabel {
    pub kind: RefKind,
    /// Short name: `main`, `origin/main`, `v1.0`
    pub name: String,
    /// For local branches: remotes that point at the same commit (`origin`).
    pub merged_remotes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Commit,
    Uncommitted,
    Stash { selector: String },
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    #[allow(dead_code)]
    pub email: String,
    pub time: i64,
    pub subject: String,
    pub refs: Vec<RefLabel>,
}

#[derive(Clone, Debug, Default)]
pub struct LogData {
    pub nodes: Vec<Node>,
    pub head: Option<String>,
    pub head_branch: Option<String>,
    pub more: bool,
    pub remotes: Vec<String>,
    pub local_branches: Vec<String>,
    pub remote_branches: Vec<String>,
    /// branch -> upstream ("origin/main")
    pub upstreams: HashMap<String, String>,
}

pub struct LogOptions {
    pub max: usize,
    pub show_remotes: bool,
    pub branch_filter: Option<String>,
}

pub fn load_log(repo: &Path, opts: &LogOptions) -> Result<LogData> {
    let mut data = LogData::default();
    data.head = run(repo, &["rev-parse", "--verify", "-q", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    data.head_branch = run(repo, &["symbolic-ref", "-q", "--short", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    data.remotes = run(repo, &["remote"]).unwrap_or_default().lines().map(|s| s.to_string()).collect();

    // Refs
    let refs_out = run(repo, &["for-each-ref", "--format=%(objectname)%00%(*objectname)%00%(refname)%00%(upstream:short)"])?;
    let mut by_commit: HashMap<String, Vec<RefLabel>> = HashMap::new();
    let mut remote_tips: HashMap<String, String> = HashMap::new(); // "origin/main" -> oid
    let mut local_tips: Vec<(String, String)> = Vec::new();
    for line in refs_out.lines() {
        let f: Vec<&str> = line.split('\0').collect();
        if f.len() < 4 {
            continue;
        }
        let oid = if f[1].is_empty() { f[0] } else { f[1] };
        let full = f[2];
        if let Some(n) = full.strip_prefix("refs/heads/") {
            data.local_branches.push(n.to_string());
            if !f[3].is_empty() {
                data.upstreams.insert(n.to_string(), f[3].to_string());
            }
            local_tips.push((n.to_string(), oid.to_string()));
        } else if let Some(n) = full.strip_prefix("refs/remotes/") {
            if n.ends_with("/HEAD") {
                continue;
            }
            data.remote_branches.push(n.to_string());
            remote_tips.insert(n.to_string(), oid.to_string());
        } else if let Some(n) = full.strip_prefix("refs/tags/") {
            by_commit.entry(oid.to_string()).or_default().push(RefLabel { kind: RefKind::Tag, name: n.to_string(), merged_remotes: vec![] });
        }
    }
    let mut merged: std::collections::HashSet<String> = Default::default();
    for (name, oid) in &local_tips {
        let mut mr = vec![];
        for r in &data.remotes {
            let rn = format!("{r}/{name}");
            if remote_tips.get(&rn) == Some(oid) && opts.show_remotes {
                mr.push(r.clone());
                merged.insert(rn);
            }
        }
        by_commit.entry(oid.clone()).or_default().push(RefLabel { kind: RefKind::Local, name: name.clone(), merged_remotes: mr });
    }
    if opts.show_remotes {
        let mut rt: Vec<_> = remote_tips.iter().collect();
        rt.sort();
        for (name, oid) in rt {
            if merged.contains(name) {
                continue;
            }
            let remote = data.remotes.iter().find(|r| name.starts_with(&format!("{r}/"))).cloned().unwrap_or_default();
            by_commit.entry(oid.clone()).or_default().push(RefLabel { kind: RefKind::Remote { remote }, name: name.clone(), merged_remotes: vec![] });
        }
    }
    // Order labels: current branch first, then local, remote, tags.
    for v in by_commit.values_mut() {
        v.sort_by_key(|r| {
            let cur = Some(&r.name) == data.head_branch.as_ref() && r.kind == RefKind::Local;
            (!cur, match r.kind { RefKind::Local => 0, RefKind::Remote { .. } => 1, RefKind::Tag => 2 })
        });
    }

    // Log
    let n = format!("-n{}", opts.max + 1);
    let mut args: Vec<String> = vec![
        "log".into(),
        "--date-order".into(),
        "--format=%H%x00%P%x00%an%x00%ae%x00%ct%x00%s%x1e".into(),
        n,
    ];
    if let Some(b) = &opts.branch_filter {
        args.push(b.clone());
    } else {
        args.push("--branches".into());
        args.push("--tags".into());
        if opts.show_remotes {
            args.push("--remotes".into());
        }
        if data.head.is_some() {
            args.push("HEAD".into());
        }
    }
    args.push("--".into());
    let argv: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let log_out = if data.head.is_none() && local_tips.is_empty() && remote_tips.is_empty() {
        String::new()
    } else {
        run(repo, &argv)?
    };
    for rec in log_out.split('\x1e') {
        let rec = rec.trim_start_matches('\n');
        if rec.is_empty() {
            continue;
        }
        let f: Vec<&str> = rec.splitn(6, '\0').collect();
        if f.len() < 6 {
            continue;
        }
        data.nodes.push(Node {
            kind: NodeKind::Commit,
            id: f[0].to_string(),
            parents: f[1].split(' ').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect(),
            author: f[2].to_string(),
            email: f[3].to_string(),
            time: f[4].parse().unwrap_or(0),
            subject: f[5].to_string(),
            refs: by_commit.remove(f[0]).unwrap_or_default(),
        });
    }
    if data.nodes.len() > opts.max {
        data.nodes.truncate(opts.max);
        data.more = true;
    }

    // Stashes: shown as nodes hanging off their base commit.
    if opts.branch_filter.is_none() {
        let st = run(repo, &["stash", "list", "--format=%H%x00%P%x00%gd%x00%ct%x00%an%x00%ae%x00%s"]).unwrap_or_default();
        let index: HashMap<String, usize> = data.nodes.iter().enumerate().map(|(i, n)| (n.id.clone(), i)).collect();
        let mut inserts: Vec<(usize, Node)> = Vec::new();
        for line in st.lines() {
            let f: Vec<&str> = line.splitn(7, '\0').collect();
            if f.len() < 7 {
                continue;
            }
            let base = f[1].split(' ').next().unwrap_or("").to_string();
            let Some(&bi) = index.get(&base) else { continue };
            let time: i64 = f[3].parse().unwrap_or(0);
            // Place by date, but never below its base commit.
            let pos = data.nodes.iter().position(|n| n.time < time).unwrap_or(bi).min(bi);
            inserts.push((
                pos,
                Node {
                    kind: NodeKind::Stash { selector: f[2].to_string() },
                    id: f[0].to_string(),
                    parents: vec![base],
                    author: f[4].to_string(),
                    email: f[5].to_string(),
                    time,
                    subject: f[6].to_string(),
                    refs: vec![],
                },
            ));
        }
        inserts.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.time.cmp(&b.1.time)));
        for (pos, node) in inserts {
            data.nodes.insert(pos, node);
        }
    }
    data.local_branches.sort();
    Ok(data)
}

// ---------------------------------------------------------------------------
// Commit details
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct DetailFile {
    pub path: String,
    pub orig: Option<String>,
    pub code: char,
    pub added: Option<u32>,
    pub deleted: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct Details {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub atime: i64,
    pub committer: String,
    pub cemail: String,
    #[allow(dead_code)]
    pub ctime: i64,
    pub body: String,
    pub files: Vec<DetailFile>,
    /// Revision the diff of each file is taken against (None = root commit / working tree vs empty).
    pub base: Option<String>,
}

fn parse_name_status(out: &str) -> Vec<DetailFile> {
    let mut files = vec![];
    let mut toks = out.split('\0').filter(|s| !s.is_empty());
    while let Some(st) = toks.next() {
        let c = st.chars().next().unwrap_or('M');
        if c == 'R' || c == 'C' {
            let orig = toks.next().unwrap_or("").to_string();
            let path = toks.next().unwrap_or("").to_string();
            files.push(DetailFile { path, orig: Some(orig), code: c, added: None, deleted: None });
        } else if let Some(p) = toks.next() {
            files.push(DetailFile { path: p.to_string(), orig: None, code: status_letter(c), added: None, deleted: None });
        }
    }
    files
}

fn apply_numstat(files: &mut [DetailFile], out: &str) {
    // -z numstat: "add\tdel\tpath\0" or for renames "add\tdel\t\0orig\0path\0"
    let mut toks = out.split('\0');
    let mut stats: HashMap<String, (Option<u32>, Option<u32>)> = HashMap::new();
    while let Some(t) = toks.next() {
        if t.is_empty() {
            continue;
        }
        let f: Vec<&str> = t.splitn(3, '\t').collect();
        if f.len() < 3 {
            continue;
        }
        let path = if f[2].is_empty() {
            toks.next();
            toks.next().unwrap_or("").to_string()
        } else {
            f[2].to_string()
        };
        stats.insert(path, (f[0].parse().ok(), f[1].parse().ok()));
    }
    for f in files {
        if let Some((a, d)) = stats.get(&f.path) {
            f.added = *a;
            f.deleted = *d;
        }
    }
}

pub fn load_details(repo: &Path, id: &str, base: Option<&str>) -> Result<Details> {
    let out = run(repo, &["show", "-s", "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%cn%x00%ce%x00%ct%x00%B", id])?;
    let f: Vec<&str> = out.splitn(9, '\0').collect();
    if f.len() < 9 {
        bail!("unexpected git show output");
    }
    let parents: Vec<String> = f[1].split(' ').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
    let base = base.map(|s| s.to_string()).or_else(|| parents.first().cloned());
    let (ns, nm) = match &base {
        Some(b) => (
            run(repo, &["diff", "--name-status", "-z", "-M", b, id])?,
            run(repo, &["diff", "--numstat", "-z", "-M", b, id]).unwrap_or_default(),
        ),
        None => (
            run(repo, &["diff-tree", "--root", "-r", "--no-commit-id", "--name-status", "-z", "-M", id])?,
            run(repo, &["diff-tree", "--root", "-r", "--no-commit-id", "--numstat", "-z", "-M", id]).unwrap_or_default(),
        ),
    };
    let mut files = parse_name_status(&ns);
    apply_numstat(&mut files, &nm);
    Ok(Details {
        id: f[0].to_string(),
        parents,
        author: f[2].to_string(),
        email: f[3].to_string(),
        atime: f[4].parse().unwrap_or(0),
        committer: f[5].to_string(),
        cemail: f[6].to_string(),
        ctime: f[7].parse().unwrap_or(0),
        body: f[8].trim_end().to_string(),
        files,
        base,
    })
}

// ---------------------------------------------------------------------------
// Diffs
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum DiffTarget {
    /// Working tree vs index (unstaged) or index vs HEAD (staged).
    Working { path: String, staged: bool, untracked: bool },
    /// Working tree vs HEAD (the "Uncommitted Changes" graph node).
    Uncommitted { path: String, untracked: bool },
    /// Between two revisions (base None = root commit).
    Revs { base: Option<String>, rev: String, path: String, orig: Option<String> },
}

impl DiffTarget {
    /// Repository-relative path of the file.
    pub fn path(&self) -> &str {
        match self {
            DiffTarget::Working { path, .. } | DiffTarget::Uncommitted { path, .. } | DiffTarget::Revs { path, .. } => path,
        }
    }
}

pub fn load_diff(repo: &Path, t: &DiffTarget) -> Result<String> {
    let common = ["--no-color", "--no-ext-diff", "-M"];
    let untracked_diff = |path: &str| run_codes(repo, &["diff", "--no-color", "--no-index", "--", "/dev/null", path], None, &[0, 1]);
    match t {
        DiffTarget::Working { path, staged, untracked } => {
            if *untracked {
                return untracked_diff(path);
            }
            let mut a = vec!["diff"];
            a.extend(common);
            if *staged {
                a.push("--cached");
            }
            a.extend(["--", path.as_str()]);
            run(repo, &a)
        }
        DiffTarget::Uncommitted { path, untracked } => {
            if *untracked {
                return untracked_diff(path);
            }
            let mut a = vec!["diff"];
            a.extend(common);
            a.extend(["HEAD", "--", path.as_str()]);
            run(repo, &a)
        }
        DiffTarget::Revs { base, rev, path, orig } => {
            let mut a: Vec<&str> = match base {
                Some(b) => {
                    let mut v = vec!["diff"];
                    v.extend(common);
                    v.extend([b.as_str(), rev.as_str()]);
                    v
                }
                None => {
                    let mut v = vec!["show", "--format="];
                    v.extend(common);
                    v.push(rev.as_str());
                    v
                }
            };
            a.push("--");
            if let Some(o) = orig {
                a.push(o.as_str());
            }
            a.push(path.as_str());
            run(repo, &a)
        }
    }
}

// ---------------------------------------------------------------------------
// Workspace discovery
// ---------------------------------------------------------------------------

const SKIP_DIRS: &[&str] = &["node_modules", "target", "build", "dist", "vendor", "__pycache__", ".venv", "venv"];

/// Absolute, resolved form of `p`. On Windows without the `\\?\` prefix that
/// `canonicalize` adds (shells, editors and users do not expect it), and with
/// backslashes, so that git's `C:/x` and `C:\x` compare equal.
pub fn canonical(p: &Path) -> PathBuf {
    let c = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    #[cfg(windows)]
    {
        let s = c.to_string_lossy().replace('/', "\\");
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
        return PathBuf::from(s);
    }
    #[cfg(not(windows))]
    c
}

pub fn discover(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if is_repo(dir) {
        let p = canonical(dir);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if depth == 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut subs: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            !n.starts_with('.') && !SKIP_DIRS.contains(&n.as_ref())
        })
        .map(|e| e.path())
        .collect();
    subs.sort();
    for s in subs {
        discover(&s, depth - 1, out);
    }
}

/// Parse a VSCode `.code-workspace` file (JSON with comments) into folder paths.
pub fn read_code_workspace(file: &Path) -> Result<Vec<PathBuf>> {
    let raw = std::fs::read_to_string(file)?;
    let clean = strip_jsonc(&raw);
    let v: serde_json::Value = serde_json::from_str(&clean)?;
    let base = file.parent().unwrap_or(Path::new("."));
    let mut out = vec![];
    if let Some(folders) = v.get("folders").and_then(|f| f.as_array()) {
        for f in folders {
            if let Some(p) = f.get("path").and_then(|p| p.as_str()) {
                let pb = PathBuf::from(p);
                out.push(if pb.is_absolute() { pb } else { base.join(pb) });
            }
        }
    }
    Ok(out)
}

fn strip_jsonc(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else if c == ',' {
            // drop trailing commas
            let mut j = i + 1;
            while j < b.len() && b[j].is_whitespace() {
                j += 1;
            }
            if j < b.len() && (b[j] == '}' || b[j] == ']') {
                i += 1;
            } else {
                out.push(c);
                i += 1;
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn canonical_has_no_verbatim_prefix() {
        let t = std::env::temp_dir();
        let c = canonical(&t);
        let s = c.to_string_lossy();
        assert!(!s.starts_with(r"\\?\") && !s.contains('/'), "{s}");
        assert_eq!(canonical(Path::new(&s.replace('\\', "/"))), c);
    }
    #[test]
    fn jsonc() {
        let s = "{ // c\n \"folders\": [ {\"path\": \"a\"}, /* x */ {\"path\": \"b//c\"}, ], }";
        let v: serde_json::Value = serde_json::from_str(&strip_jsonc(s)).unwrap();
        assert_eq!(v["folders"][1]["path"], "b//c");
    }
}

/// Contents of `spec` (e.g. `:path`, `HEAD:path`), or None when it does not exist.
pub fn show_blob(dir: &Path, spec: &str) -> Result<Option<Vec<u8>>> {
    let out = git_cmd(dir).args(["cat-file", "blob", spec]).stdin(Stdio::null()).stderr(Stdio::null()).output()?;
    Ok(if out.status.success() { Some(out.stdout) } else { None })
}
