//! Terminal sessions: the shells of the TERMINAL view and the coding agents of
//! the AGENTS view.
//!
//! An agent is the user's own CLI (Claude Code, Codex, Antigravity, OpenCode or
//! one from `[[agents]]` in config.toml), run in a pseudo terminal exactly as a
//! terminal emulator would: revisor neither ships, wraps nor talks to it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::term::{Program, Terminal};

/// A coding agent revisor knows how to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    /// Command line: the program and its arguments.
    pub command: String,
    /// Where to get it, shown when it is not installed.
    pub url: String,
    /// Its command that registers revisor's MCP server (`{revisor}`: revisor's path).
    pub mcp_add: Option<String>,
    /// Its non-interactive command, for commit messages written in the
    /// background: the prompt goes to stdin, or in place of `{prompt}`.
    pub commit_command: Option<String>,
}

/// The agent's non-interactive mode (its documented one): `claude -p`,
/// `codex exec`, `opencode run`, or `commit_command` from config.toml.
pub fn commit_command(agent: &Agent) -> Option<String> {
    if let Some(c) = &agent.commit_command {
        return Some(c.clone());
    }
    let program = split_command(&agent.command).into_iter().next().unwrap_or_default();
    match program.as_str() {
        "claude" => Some("claude -p".into()),
        "codex" => Some("codex exec -".into()),
        "opencode" => Some("opencode run {prompt}".into()),
        _ => None,
    }
}

/// Run `command` in `dir` with `prompt` (stdin, or as the `{prompt}` word);
/// its output, cleaned of code fences. Gives up after `secs` seconds.
pub fn run_prompt(command: &str, dir: &Path, prompt: &str, secs: u64) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let mut words = split_command(command);
    let inline = words.iter().any(|w| w.contains("{prompt}"));
    for w in &mut words {
        *w = w.replace("{prompt}", prompt);
    }
    let first = words.first().ok_or("empty command")?;
    let program = resolve(first).ok_or_else(|| format!("{first} is not installed"))?;
    let mut cmd = Command::new(&program.path);
    cmd.args(&program.args).args(&words[1..]).current_dir(dir).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if inline { Stdio::null() } else { Stdio::piped() });
    let mut child = cmd.spawn().map_err(|e| format!("{first}: {e}"))?;
    // Written on a thread too: a long prompt must not wait for the output to be read.
    if let (false, Some(mut si)) = (inline, child.stdin.take()) {
        let text = prompt.to_string();
        std::thread::spawn(move || {
            let _ = si.write_all(text.as_bytes());
        });
    }
    // Read the pipes on threads, so a chatty program cannot block.
    let mut so = child.stdout.take().ok_or("no output")?;
    let mut se = child.stderr.take().ok_or("no output")?;
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        s
    });
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = se.read_to_string(&mut s);
        s
    });
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if start.elapsed().as_secs() >= secs {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{first} did not answer in {secs} s"));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if !status.success() {
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        return Err(format!("{first} failed{}", if last.is_empty() { String::new() } else { format!(": {last}") }));
    }
    let msg = clean_message(&out);
    if msg.is_empty() { Err(format!("{first} gave no message")) } else { Ok(msg) }
}

/// The message alone: no code fences, no surrounding quotes or blank lines.
pub fn clean_message(s: &str) -> String {
    let mut lines: Vec<&str> = s.trim().lines().collect();
    if lines.first().is_some_and(|l| l.trim_start().starts_with("```")) {
        lines.remove(0);
        if let Some(k) = lines.iter().rposition(|l| l.trim_start().starts_with("```")) {
            lines.truncate(k);
        }
    }
    let t = lines.join("\n");
    let t = t.trim();
    let t = t.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(t);
    t.trim().to_string()
}

/// The agents offered in the AGENTS view: the built-in ones, then `[[agents]]`
/// from config.toml (`name`, `command`, optional `url`). A config entry with
/// the name of a built-in one replaces it.
pub fn agents() -> Vec<Agent> {
    let builtin = [
        ("Claude Code", "claude", "https://docs.anthropic.com/en/docs/claude-code"),
        ("Codex", "codex", "https://github.com/openai/codex"),
        ("Antigravity", "agy", "https://antigravity.google"),
        ("OpenCode", "opencode", "https://opencode.ai"),
    ];
    let mut out: Vec<Agent> = builtin.iter().map(|(n, c, u)| Agent { name: n.to_string(), command: c.to_string(), url: u.to_string(), mcp_add: None, commit_command: None }).collect();
    if let Some(toml::Value::Array(list)) = crate::theme::config_get("agents") {
        for v in list {
            let (Some(name), Some(command)) = (v.get("name").and_then(|x| x.as_str()), v.get("command").and_then(|x| x.as_str())) else { continue };
            let a = Agent {
                name: name.into(),
                command: command.into(),
                url: v.get("url").and_then(|x| x.as_str()).unwrap_or("").into(),
                mcp_add: v.get("mcp_add").and_then(|x| x.as_str()).map(String::from),
                commit_command: v.get("commit_command").and_then(|x| x.as_str()).map(String::from),
            };
            match out.iter_mut().find(|o| o.name == a.name) {
                Some(o) => *o = a,
                None => out.push(a),
            }
        }
    }
    out
}

/// Split a command line into words: spaces separate, quotes group.
pub fn split_command(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Find `name` the way the shell would: a path as is, else in PATH (with the
/// PATHEXT extensions on Windows).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    let exts: Vec<String> = if cfg!(windows) {
        let pe = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        std::iter::once(String::new()).chain(pe.split(';').filter(|e| !e.is_empty()).map(|e| e.to_lowercase())).collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
        for e in &exts {
            let c = dir.join(format!("{name}{e}"));
            if runnable(&c, e.is_empty()) {
                return Some(c);
            }
        }
    }
    None
}

/// An executable file. On Windows an extensionless file (npm's sh shim) cannot
/// be started; elsewhere the executable bit decides.
fn runnable(p: &Path, no_ext: bool) -> bool {
    if !p.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        let _ = no_ext;
        use std::os::unix::fs::PermissionsExt;
        p.metadata().map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    !no_ext
}

/// The program to start for a command line, or None when it is not installed.
pub fn resolve(command: &str) -> Option<Program> {
    let mut words = split_command(command);
    if words.is_empty() {
        return None;
    }
    let exe = find_program(&words.remove(0))?;
    let path = exe.to_string_lossy().into_owned();
    // Windows: .cmd/.bat shims (npm installs) run through cmd.
    let script = exe.extension().map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat")).unwrap_or(false);
    if cfg!(windows) && script {
        let mut args = vec!["/C".to_string(), path];
        args.extend(words);
        return Some(Program { path: std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()), args });
    }
    Some(Program { path, args: words })
}

/// Files of one repository that were dirty when an agent started, with their
/// modification time (None: deleted).
pub type Snapshot = HashMap<String, Option<SystemTime>>;

pub fn mtime(root: &Path, path: &str) -> Option<SystemTime> {
    std::fs::metadata(root.join(path)).and_then(|m| m.modified()).ok()
}

/// What an agent session needs beyond the terminal.
pub struct AgentRun {
    /// Dirty files per repository id when the agent started.
    pub before: HashMap<u64, Snapshot>,
}

pub struct Session {
    pub id: u64,
    pub title: String,
    /// None: the user's shell.
    pub program: Option<Program>,
    pub dir: PathBuf,
    /// Started on the first draw, when the size is known.
    pub term: Option<Terminal>,
    pub error: Option<String>,
    pub agent: Option<AgentRun>,
}

impl Session {
    pub fn exited(&self) -> bool {
        self.term.as_ref().map(|t| t.exited).unwrap_or(false) || self.error.is_some()
    }
}

#[derive(Default)]
pub struct Sessions {
    pub list: Vec<Session>,
    pub active: usize,
    /// Selected line of the agent launcher (AGENTS view with no session).
    pub launcher: usize,
}

impl Sessions {
    pub fn current(&self) -> Option<&Session> {
        self.list.get(self.active)
    }
    pub fn current_mut(&mut self) -> Option<&mut Session> {
        self.list.get_mut(self.active)
    }
    pub fn by_id(&mut self, id: u64) -> Option<&mut Session> {
        self.list.iter_mut().find(|s| s.id == id)
    }
    pub fn cycle(&mut self, d: isize) {
        let n = self.list.len() as isize;
        if n > 0 {
            self.active = (self.active as isize + d).rem_euclid(n) as usize;
        }
    }
    pub fn close(&mut self, k: usize) {
        if k < self.list.len() {
            self.list.remove(k);
            if self.active >= k && self.active > 0 {
                self.active -= 1;
            }
            self.active = self.active.min(self.list.len().saturating_sub(1));
        }
    }
    /// "zsh", "zsh 2"…: the first free number for this base name.
    pub fn fresh_title(&self, base: &str) -> String {
        let taken: HashSet<&str> = self.list.iter().map(|s| s.title.as_str()).collect();
        if !taken.contains(base) {
            return base.to_string();
        }
        (2..).map(|n| format!("{base} {n}")).find(|t| !taken.contains(t.as_str())).unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Links in terminal output: `src/app.rs:42:7`, `./a/b.rs(12)`, URLs
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Url(String),
    /// A path as printed (relative or absolute), with a 1-based line and column.
    File { path: String, line: Option<usize>, col: Option<usize> },
}

/// The link under column `col` (in characters) of a line of terminal text.
pub fn link_at(text: &str, col: usize) -> Option<Link> {
    let chars: Vec<char> = text.chars().collect();
    if col >= chars.len() || chars[col].is_whitespace() {
        return None;
    }
    // The whitespace-delimited word under the cursor.
    let mut a = col;
    while a > 0 && !chars[a - 1].is_whitespace() {
        a -= 1;
    }
    let mut b = col;
    while b < chars.len() && !chars[b].is_whitespace() {
        b += 1;
    }
    let word: String = chars[a..b].iter().collect();
    // Strip the punctuation prose and markdown put around paths.
    let lead: &[char] = &['(', '[', '{', '<', '"', '\'', '`', '*', '_'];
    let trail: &[char] = &[')', ']', '}', '>', '"', '\'', '`', ',', ';', '.', '!', '?', '*', '_', ':'];
    let mut w = word.trim_start_matches(lead);
    if let Some(i) = w.find("://")
        && w[..i].chars().all(|c| c.is_ascii_alphabetic())
        && i > 0
    {
        let url = w.trim_end_matches(trail);
        // Keep a closing parenthesis that belongs to the URL: wiki/Foo_(bar).
        let url = if url.matches('(').count() > url.matches(')').count() && w[url.len()..].starts_with(')') { &w[..url.len() + 1] } else { url };
        return Some(Link::Url(url.to_string()));
    }
    // `Update(src/main.rs)`: an agent's tool name, the path in parentheses.
    if let Some(open) = w.find('(')
        && open > 0
        && w[..open].chars().all(|c| c.is_ascii_alphabetic())
        && !w[open + 1..].trim_end_matches(trail).chars().all(|c| c.is_ascii_digit() || c == ',' || c == ' ')
    {
        w = &w[open + 1..];
    }
    // `path(12)` / `path(12,3)` (MSBuild, TypeScript).
    let mut line = None;
    let mut colno = None;
    // Trailing punctuation, but keep a `)` that may close `(12,3)`.
    w = w.trim_end_matches(|c| c != ')' && trail.contains(&c));
    if let Some(open) = w.rfind('(')
        && w.ends_with(')')
    {
        let inner = &w[open + 1..w.len() - 1];
        let mut it = inner.split(',').map(|n| n.trim().parse::<usize>());
        if let Some(Ok(l)) = it.next() {
            line = Some(l);
            colno = it.next().and_then(|c| c.ok());
            w = &w[..open];
        }
    }
    // `path:12` / `path:12:3` / `path#L12` (keep `C:\x` drive letters).
    if line.is_none() {
        if let Some((p, l)) = w.rsplit_once("#L")
            && let Ok(l) = l.parse()
        {
            line = Some(l);
            w = p;
        } else {
            let parts: Vec<&str> = w.split(':').collect();
            let nums = parts.iter().rev().take_while(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())).count().min(2);
            if nums > 0 && parts.len() > nums {
                let n: Vec<usize> = parts[parts.len() - nums..].iter().filter_map(|x| x.parse().ok()).collect();
                line = n.first().copied();
                colno = n.get(1).copied();
                w = &w[..w.len() - parts[parts.len() - nums..].iter().map(|x| x.len() + 1).sum::<usize>()];
            }
        }
    }
    let w = w.trim_end_matches(trail);
    // Looks like a path: has a separator or an extension, no odd characters.
    let pathy = (w.contains('/') || w.contains('\\') || w.rsplit_once('.').is_some_and(|(n, e)| !n.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()) && e.chars().any(|c| c.is_ascii_alphabetic())))
        && !w.chars().any(|c| matches!(c, '|' | '*' | '?' | '<' | '>' | '"' | '$' | '='));
    if w.is_empty() || !pathy {
        return None;
    }
    Some(Link::File { path: w.to_string(), line: line.filter(|l| *l > 0), col: colno.filter(|c| *c > 0) })
}

/// Repository index and repository-relative path for a path printed in a
/// terminal whose shell started in `cwd`. Tries the path as given (absolute or
/// relative to `cwd`), then relative to each repository.
pub fn locate(path: &str, cwd: &Path, repos: &[PathBuf]) -> Option<(usize, String)> {
    let p = path.strip_prefix("a/").or_else(|| path.strip_prefix("b/")).filter(|_| !Path::new(path).exists()).unwrap_or(path);
    let p = Path::new(p);
    let mut candidates: Vec<PathBuf> = vec![];
    if p.is_absolute() {
        candidates.push(p.to_path_buf());
    } else {
        candidates.push(cwd.join(p));
        candidates.extend(repos.iter().map(|r| r.join(p)));
    }
    for c in candidates {
        if !c.is_file() {
            continue;
        }
        let c = crate::git::canonical(&c);
        // The deepest repository that contains it.
        if let Some((i, root)) = repos.iter().enumerate().filter(|(_, r)| c.starts_with(r)).max_by_key(|(_, r)| r.as_os_str().len()) {
            let rel = c.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
            return Some((i, rel));
        }
    }
    None
}

/// Open a URL with the system's handler.
pub fn open_url(url: &str) {
    let (cmd, args): (&str, Vec<&str>) = if cfg!(windows) {
        ("explorer.exe", vec![url])
    } else if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if std::env::var_os("WSL_DISTRO_NAME").is_some() && find_program("wslview").is_none() {
        ("explorer.exe", vec![url])
    } else if find_program("wslview").is_some() {
        ("wslview", vec![url])
    } else {
        ("xdg-open", vec![url])
    };
    if let Ok(mut c) = std::process::Command::new(cmd).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
        std::thread::spawn(move || c.wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(p: &str, l: Option<usize>, c: Option<usize>) -> Option<Link> {
        Some(Link::File { path: p.into(), line: l, col: c })
    }

    #[test]
    fn commit_messages() {
        assert_eq!(clean_message("```\nfeat: x\n\nbody\n```\n"), "feat: x\n\nbody");
        assert_eq!(clean_message("  \"fix: y\"  "), "fix: y");
        let a = Agent { name: "Claude Code".into(), command: "claude --verbose".into(), url: String::new(), mcp_add: None, commit_command: None };
        assert_eq!(commit_command(&a).as_deref(), Some("claude -p"));
        #[cfg(unix)]
        {
            let dir = std::env::temp_dir();
            assert_eq!(run_prompt("sh -c 'cat >/dev/null; echo \"feat: from stdin\"'", &dir, "diff", 10).as_deref(), Ok("feat: from stdin"));
            assert_eq!(run_prompt("echo {prompt}", &dir, "fix: inline", 10).as_deref(), Ok("fix: inline"));
            assert!(run_prompt("sh -c 'exit 3'", &dir, "x", 10).is_err());
        }
    }

    #[test]
    fn links() {
        let t = "  Edited src/app.rs:42:7 and README.md, see https://example.com/a_(b). ok";
        assert_eq!(link_at(t, 12), file("src/app.rs", Some(42), Some(7)));
        assert_eq!(link_at(t, 30), file("README.md", None, None));
        assert_eq!(link_at(t, 50), Some(Link::Url("https://example.com/a_(b)".into())));
        assert_eq!(link_at(t, 1), None);
        assert_eq!(link_at(t, 72), None);
        assert_eq!(link_at("Update(src/main.rs)", 8), file("src/main.rs", None, None));
        assert_eq!(link_at("● Read `src/term.rs` (120 lines)", 9), file("src/term.rs", None, None));
        assert_eq!(link_at("error at lib/x.ts(12,3): bad", 10), file("lib/x.ts", Some(12), Some(3)));
        assert_eq!(link_at(r"C:\work\api\main.go:9", 5), file(r"C:\work\api\main.go", Some(9), None));
        assert_eq!(link_at("see docs/guide.md#L30", 6), file("docs/guide.md", Some(30), None));
        assert_eq!(link_at("ratio 3.5 here", 6), None);
        assert_eq!(link_at("echo $HOME/x", 7), None);
        assert_eq!(link_at("plain words", 2), None);
    }

    #[test]
    fn commands() {
        assert_eq!(split_command(r#"claude --model "opus 4" -p ''"#), vec!["claude", "--model", "opus 4", "-p", ""]);
        assert_eq!(split_command("  codex  "), vec!["codex"]);
        assert!(split_command("").is_empty());
    }

    #[test]
    fn locate_paths() {
        let d = std::env::temp_dir().join(format!("revisor-locate-{}", std::process::id()));
        let repo = d.join("api");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/x.rs"), "").unwrap();
        let repos = vec![crate::git::canonical(&repo)];
        assert_eq!(locate("src/x.rs", &repo, &repos), Some((0, "src/x.rs".into())));
        assert_eq!(locate("api/src/x.rs", &d, &repos), Some((0, "src/x.rs".into())));
        assert_eq!(locate("b/src/x.rs", &d, &repos), Some((0, "src/x.rs".into())));
        assert_eq!(locate("src/none.rs", &repo, &repos), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sessions_titles_and_close() {
        let mut s = Sessions::default();
        for t in ["zsh", "zsh 2"] {
            s.list.push(Session { id: 0, title: t.into(), program: None, dir: PathBuf::new(), term: None, error: None, agent: None });
        }
        assert_eq!(s.fresh_title("zsh"), "zsh 3");
        assert_eq!(s.fresh_title("Codex"), "Codex");
        s.active = 1;
        s.close(0);
        assert_eq!((s.list.len(), s.active), (1, 0));
        s.cycle(1);
        assert_eq!(s.active, 0);
    }
}
