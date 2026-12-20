//! Pull requests (GitHub) and merge requests (GitLab): list them, fetch one
//! into the repository to review it like a commit, read and write its threads.
//!
//! The forge comes from each repository's remote, so one workspace can mix
//! gitlab.com, a company GitLab and GitHub. Hosts whose name does not say what
//! they are go in config.toml:
//!
//! ```toml
//! [[forges]]
//! host = "git.example.com"
//! kind = "gitlab"            # or "github" (GitHub Enterprise)
//! token_env = "WORK_TOKEN"   # optional: where to read a token
//! ```
//!
//! Access: the official CLI when it is installed (`gh`, `glab`, each logged in
//! per host by the user), else a token from an environment variable, else
//! anonymous (public projects, read only). revisor never stores credentials.
//! The code itself always comes through git: the PR's ref is fetched and
//! diffed locally.

use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    GitHub,
    GitLab,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Forge {
    pub kind: Kind,
    /// Web host, e.g. gitlab.com.
    pub host: String,
    /// Project path: owner/repo, or group/subgroup/project.
    pub project: String,
    /// Git remote the PR refs are fetched from.
    pub remote: String,
    token_env: Option<String>,
    api: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub source: String,
    pub target: String,
    pub draft: bool,
    pub updated: String,
    pub url: String,
    pub body: String,
    pub comments: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: String,
    pub author: String,
    pub body: String,
    pub created: String,
}

/// A discussion: on lines of a file, or about the whole request.
#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    pub id: String,
    pub path: Option<String>,
    /// Line on the new side, or on the old side for removed lines.
    pub line: Option<u32>,
    pub old_side: bool,
    pub resolved: bool,
    pub resolvable: bool,
    pub outdated: bool,
    pub notes: Vec<Note>,
}

/// A request fetched into the repository.
#[derive(Clone, Debug)]
pub struct Opened {
    pub pr: Pr,
    pub base: String,
    pub head: String,
    /// GitLab's diff refs (needed to place new comments).
    pub start: String,
    pub details: crate::git::Details,
}

/// Verdict of a review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approve,
    RequestChanges,
}

impl Kind {
    pub fn noun(self) -> &'static str {
        match self {
            Kind::GitHub => "pull request",
            Kind::GitLab => "merge request",
        }
    }

    /// `#12` on GitHub, `!12` on GitLab.
    pub fn sigil(self) -> char {
        match self {
            Kind::GitHub => '#',
            Kind::GitLab => '!',
        }
    }

    fn cli(self) -> &'static str {
        match self {
            Kind::GitHub => "gh",
            Kind::GitLab => "glab",
        }
    }
}

/// Host and path of a remote URL (scp-like, ssh://, https://).
pub fn parse_remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (host, path) = if let Some(rest) = url.split_once("://").map(|(_, r)| r) {
        let (auth, path) = rest.split_once('/')?;
        let host = auth.rsplit('@').next()?;
        (host.split(':').next()?.to_string(), path.to_string())
    } else {
        // user@host:path
        let (left, path) = url.split_once(':')?;
        // A local path, or a Windows drive (C:/repos/app).
        if left.contains('/') || left.contains('\\') || left.len() == 1 {
            return None;
        }
        (left.rsplit('@').next()?.to_string(), path.to_string())
    };
    let path = path.trim_matches('/').trim_end_matches(".git").to_string();
    if host.is_empty() || !path.contains('/') {
        return None;
    }
    Some((host.to_lowercase(), path))
}

/// A `[[forges]]` entry.
#[derive(Clone, Debug, Default)]
struct Conf {
    /// The host as remotes name it (maybe an SSH alias).
    host: String,
    kind: Option<Kind>,
    token_env: Option<String>,
    api: Option<String>,
    /// The real host, when `host` is an SSH alias.
    server: Option<String>,
}

fn configured() -> Vec<Conf> {
    let Some(toml::Value::Array(a)) = crate::theme::config_get("forges") else { return vec![] };
    a.iter()
        .filter_map(|t| {
            let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
            let kind = match s("kind")?.to_lowercase().as_str() {
                "github" => Some(Kind::GitHub),
                "gitlab" => Some(Kind::GitLab),
                _ => None,
            };
            Some(Conf { host: s("host")?.to_lowercase(), kind, token_env: s("token_env"), api: s("api"), server: s("server").map(|h| h.to_lowercase()) })
        })
        .collect()
}

fn kind_of(host: &str, conf: &[Conf]) -> Option<Kind> {
    if let Some(c) = conf.iter().find(|c| c.host == host) {
        // An alias without a kind: judge by the real host's name.
        return c.kind.or_else(|| c.server.as_deref().filter(|s| *s != host).and_then(|s| kind_of(s, &[])));
    }
    if host == "github.com" || host.contains("github") {
        Some(Kind::GitHub)
    } else if host.contains("gitlab") {
        Some(Kind::GitLab)
    } else {
        None
    }
}

/// The forge of a repository: from its `upstream`, `origin` or first remote.
pub fn detect(repo: &Path) -> Result<Forge, String> {
    let remotes = crate::git::run(repo, &["remote"]).map_err(|e| e.to_string())?;
    let names: Vec<&str> = remotes.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if names.is_empty() {
        return Err("This repository has no remote.".into());
    }
    let conf = configured();
    let mut order: Vec<&str> = ["upstream", "origin"].into_iter().filter(|n| names.contains(n)).collect();
    let rest: Vec<&str> = names.iter().copied().filter(|n| !order.contains(n)).collect();
    order.extend(rest);
    for name in order {
        let Ok(url) = crate::git::run(repo, &["remote", "get-url", name]) else { continue };
        let Some((host, project)) = parse_remote(&url) else { continue };
        let Some(kind) = kind_of(&host, &conf) else { continue };
        let c = conf.iter().find(|c| c.host == host).cloned().unwrap_or_default();
        let host = c.server.unwrap_or(host);
        return Ok(Forge { kind, host, project, remote: name.to_string(), token_env: c.token_env, api: c.api });
    }
    Err("No GitHub or GitLab remote. A self-hosted one goes in config.toml:\n[[forges]]\nhost = \"git.example.com\"\nkind = \"gitlab\"".into())
}

/// Find a program on PATH (with PATHEXT on Windows).
fn installed(cmd: &str) -> bool {
    crate::sessions::find_program(cmd).is_some()
}

impl Forge {
    pub fn web(&self) -> String {
        format!("https://{}/{}", self.host, self.project)
    }

    pub fn label(&self) -> String {
        format!("{} · {}", self.host, self.project)
    }

    fn api_base(&self) -> String {
        if let Some(a) = &self.api {
            return a.trim_end_matches('/').to_string();
        }
        match (self.kind, self.host.as_str()) {
            (Kind::GitHub, "github.com") => "https://api.github.com".into(),
            (Kind::GitHub, h) => format!("https://{h}/api/v3"),
            (Kind::GitLab, h) => format!("https://{h}/api/v4"),
        }
    }

    fn token(&self) -> Option<String> {
        let mut vars: Vec<String> = self.token_env.iter().cloned().collect();
        match (self.kind, self.host.as_str()) {
            (Kind::GitHub, "github.com") => vars.extend(["GH_TOKEN".into(), "GITHUB_TOKEN".into()]),
            (Kind::GitLab, "gitlab.com") => vars.push("GITLAB_TOKEN".into()),
            _ => {}
        }
        vars.iter().find_map(|v| std::env::var(v).ok().filter(|t| !t.trim().is_empty()))
    }

    /// Whether writing (comments, reviews) can work: a CLI or a token.
    pub fn can_write(&self) -> bool {
        installed(self.kind.cli()) || self.token().is_some()
    }

    /// GitLab's URL-encoded project id.
    fn pid(&self) -> String {
        self.project.replace('/', "%2F")
    }

    /// One REST (or GraphQL, with endpoint "graphql") call.
    fn call(&self, method: &str, endpoint: &str, body: Option<&Value>) -> Result<Value, String> {
        let mut errs = vec![];
        if installed(self.kind.cli()) {
            match self.via_cli(method, endpoint, body) {
                Ok(v) => return Ok(v),
                // The forge answered (refused, not found…): that is the answer.
                Err((e, true)) => return Err(e),
                // Not logged in for this host: try a token, or anonymously.
                Err((e, false)) => errs.push(e),
            }
        }
        match self.via_curl(method, endpoint, body) {
            Ok(v) => return Ok(v),
            Err(e) => errs.push(e),
        }
        let mut msg = errs.join("\n");
        // Not logged in: say that first, it is what the user can fix.
        if msg.to_lowercase().contains("rate limit") {
            msg = format!("{} limits use without login; sign in (`{} auth login --hostname {}`) or wait an hour.\n{msg}", self.host, self.kind.cli(), self.host);
        } else if !self.can_write() && (msg.contains(" 401") || msg.contains(" 403") || msg.contains(" 404")) {
            msg = format!("Sign in to {} to see this: `{} auth login --hostname {}`, or a token.\n{msg}", self.host, self.kind.cli(), self.host);
        }
        if !self.can_write() {
            msg.push_str(&format!(
                "\n\nTo use {} here, install `{}` and run `{} auth login --hostname {}`, or set a token ({}).",
                self.host,
                self.kind.cli(),
                self.kind.cli(),
                self.host,
                self.token_env.clone().unwrap_or_else(|| match self.kind {
                    Kind::GitHub => "GH_TOKEN".into(),
                    Kind::GitLab => "GITLAB_TOKEN, or token_env in [[forges]]".into(),
                })
            ));
        }
        Err(msg)
    }

    /// Err((message, the forge answered)): false when the CLI could not ask
    /// (not logged in for this host, not runnable).
    fn via_cli(&self, method: &str, endpoint: &str, body: Option<&Value>) -> Result<Value, (String, bool)> {
        let cli = self.kind.cli();
        let mut c = Command::new(crate::sessions::find_program(cli).unwrap_or_else(|| cli.into()));
        c.args(["api", "--hostname", &self.host, "-X", method, endpoint]);
        if body.is_some() {
            c.args(["--input", "-"]);
            if self.kind == Kind::GitLab {
                c.args(["-H", "Content-Type: application/json"]);
            }
        }
        // No prompts, no pager, no colors.
        c.env("GH_PROMPT_DISABLED", "1").env("GLAB_NO_PROMPT", "1").env("NO_COLOR", "1").env("GH_PAGER", "").env("PAGER", "");
        let out = run(c, body.map(|b| b.to_string())).map_err(|e| (e, false))?;
        if !out.0 {
            // The CLI prints the forge's answer on stdout, its own error on stderr.
            let status = out.2.lines().map(|l| l.trim()).find(|l| l.contains("(HTTP ")).map(|l| l.trim_start_matches("gh: ").trim_start_matches("glab: ").to_string());
            let reason = api_message(&out.1);
            let answered = status.is_some() || reason.is_some();
            let msg = match (reason, status) {
                (Some(r), Some(s)) => format!("{r} ({s})"),
                (Some(r), None) => r,
                (None, Some(s)) => s,
                (None, None) => format!("{cli}: {}", last_line(&out.2).unwrap_or_else(|| last_line(&out.1).unwrap_or_default())),
            };
            return Err((msg, answered));
        }
        parse(&out.1).map_err(|e| (e, true))
    }

    fn via_curl(&self, method: &str, endpoint: &str, body: Option<&Value>) -> Result<Value, String> {
        let url = if endpoint == "graphql" {
            // api.github.com/graphql, or <host>/api/graphql for Enterprise.
            format!("{}/graphql", self.api_base().trim_end_matches("/v3"))
        } else {
            format!("{}/{}", self.api_base(), endpoint)
        };
        let mut c = Command::new("curl");
        c.args(["-sS", "-L", "-X", method, "-H", "Accept: application/json", "-w", "\n%{http_code}", "-K", "-"]);
        if let Some(b) = body {
            c.args(["-H", "Content-Type: application/json", "--data-binary", &b.to_string()]);
        }
        c.arg(&url);
        // The token goes through stdin, so it is not on the command line.
        let header = match (self.token(), self.kind) {
            (Some(t), Kind::GitHub) => format!("header = \"Authorization: Bearer {}\"\n", t.trim()),
            (Some(t), Kind::GitLab) => format!("header = \"PRIVATE-TOKEN: {}\"\n", t.trim()),
            (None, _) => String::new(),
        };
        let (_, out, err) = run(c, Some(header)).map_err(|e| if e.contains("not found") { "curl is not installed".into() } else { e })?;
        let (text, code) = out.rsplit_once('\n').unwrap_or(("", out.as_str()));
        let code: u16 = code.trim().parse().unwrap_or(0);
        if code == 0 {
            return Err(format!("{}: {}", self.host, last_line(&err).unwrap_or_else(|| "no answer".into())));
        }
        if !(200..300).contains(&code) {
            return Err(format!("{} answered {code}{}", self.host, api_message(text).map(|m| format!(": {m}")).unwrap_or_default()));
        }
        parse(text)
    }

    fn graphql(&self, query: &str, vars: Value) -> Result<Value, String> {
        let v = self.call("POST", "graphql", Some(&json!({ "query": query, "variables": vars })))?;
        if let Some(e) = v.get("errors").and_then(|e| e.as_array()).and_then(|a| a.first()) {
            return Err(e.get("message").and_then(|m| m.as_str()).unwrap_or("GraphQL error").to_string());
        }
        Ok(v)
    }

    // --- reading ------------------------------------------------------------

    /// Open requests, most recently updated first.
    pub fn list(&self) -> Result<Vec<Pr>, String> {
        let v = match self.kind {
            Kind::GitHub => self.call("GET", &format!("repos/{}/pulls?state=open&per_page=50&sort=updated&direction=desc", self.project), None)?,
            Kind::GitLab => self.call("GET", &format!("projects/{}/merge_requests?state=opened&per_page=50&order_by=updated_at", self.pid()), None)?,
        };
        let a = v.as_array().ok_or("unexpected answer")?;
        Ok(a.iter().filter_map(|p| self.pr_of(p)).collect())
    }

    fn pr_of(&self, p: &Value) -> Option<Pr> {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        Some(match self.kind {
            Kind::GitHub => Pr {
                number: p.get("number")?.as_u64()?,
                title: s(&p["title"]),
                author: s(&p["user"]["login"]),
                source: s(&p["head"]["ref"]),
                target: s(&p["base"]["ref"]),
                draft: p["draft"].as_bool().unwrap_or(false),
                updated: s(&p["updated_at"]),
                url: s(&p["html_url"]),
                body: s(&p["body"]),
                comments: None,
            },
            Kind::GitLab => Pr {
                number: p.get("iid")?.as_u64()?,
                title: {
                    let t = s(&p["title"]);
                    t.strip_prefix("Draft:").or_else(|| t.strip_prefix("[Draft]")).or_else(|| t.strip_prefix("WIP:")).map(|x| x.trim().to_string()).unwrap_or(t)
                },
                author: s(&p["author"]["username"]),
                source: s(&p["source_branch"]),
                target: s(&p["target_branch"]),
                draft: p["draft"].as_bool().or(p["work_in_progress"].as_bool()).unwrap_or(false),
                updated: s(&p["updated_at"]),
                url: s(&p["web_url"]),
                body: s(&p["description"]),
                comments: p["user_notes_count"].as_u64(),
            },
        })
    }

    /// Fetch a request's code and list its changes against where it branched.
    pub fn open(&self, repo: &Path, pr: &Pr) -> Result<Opened, String> {
        let n = pr.number;
        let src = match self.kind {
            Kind::GitHub => format!("refs/pull/{n}/head"),
            Kind::GitLab => format!("refs/merge-requests/{n}/head"),
        };
        let dst = format!("refs/heads/{}", pr.target);
        // Into FETCH_HEAD only: nothing is added to the repository's refs.
        crate::git::run(repo, &["fetch", "--no-tags", "--no-recurse-submodules", &self.remote, &src, &dst]).map_err(|e| format!("git fetch: {e}"))?;
        let fh = std::fs::read_to_string(crate::git::absolute_git_dir(repo).ok_or("no git dir")?.join("FETCH_HEAD")).map_err(|e| e.to_string())?;
        let shas: Vec<&str> = fh.lines().filter_map(|l| l.split('\t').next()).filter(|s| s.len() >= 40).collect();
        let (head, target) = match shas.as_slice() {
            [h, t, ..] => (h.to_string(), t.to_string()),
            _ => return Err("git fetch did not bring the request".into()),
        };
        // GitLab knows the exact diff refs; GitHub diffs against the merge base.
        let mut start = target.clone();
        let mut base = crate::git::run(repo, &["merge-base", &head, &target]).map(|s| s.trim().to_string()).unwrap_or(target.clone());
        if self.kind == Kind::GitLab {
            if let Ok(v) = self.call("GET", &format!("projects/{}/merge_requests/{n}", self.pid()), None) {
                let r = &v["diff_refs"];
                if let (Some(b), Some(s), Some(h)) = (r["base_sha"].as_str(), r["start_sha"].as_str(), r["head_sha"].as_str()) {
                    if h == head && crate::git::run(repo, &["cat-file", "-e", b]).is_ok() {
                        base = b.to_string();
                        start = s.to_string();
                    }
                }
            }
        }
        let details = crate::git::load_details(repo, &head, Some(&base)).map_err(|e| e.to_string())?;
        Ok(Opened { pr: pr.clone(), base, head, start, details })
    }

    /// Every thread of a request: on lines, and general comments.
    pub fn threads(&self, n: u64) -> Result<Vec<Thread>, String> {
        match self.kind {
            Kind::GitLab => {
                let v = self.call("GET", &format!("projects/{}/merge_requests/{n}/discussions?per_page=100", self.pid()), None)?;
                Ok(v.as_array().ok_or("unexpected answer")?.iter().filter_map(gitlab_thread).collect())
            }
            Kind::GitHub if self.can_write() => self.github_threads_gql(n).or_else(|_| self.github_threads_rest(n)),
            Kind::GitHub => self.github_threads_rest(n),
        }
    }

    fn github_threads_gql(&self, n: u64) -> Result<Vec<Thread>, String> {
        let (owner, name) = self.project.split_once('/').ok_or("bad project")?;
        let q = "query($o:String!,$r:String!,$n:Int!){repository(owner:$o,name:$r){pullRequest(number:$n){\
            reviewThreads(first:100){nodes{id isResolved isOutdated path line originalLine diffSide comments(first:100){nodes{databaseId author{login} body createdAt}}}}\
            comments(first:100){nodes{databaseId author{login} body createdAt}}}}}";
        let v = self.graphql(q, json!({ "o": owner, "r": name, "n": n }))?;
        let pr = &v["data"]["repository"]["pullRequest"];
        let note = |c: &Value| Note {
            id: c["databaseId"].as_u64().map(|i| i.to_string()).unwrap_or_default(),
            author: c["author"]["login"].as_str().unwrap_or("ghost").to_string(),
            body: c["body"].as_str().unwrap_or("").to_string(),
            created: c["createdAt"].as_str().unwrap_or("").to_string(),
        };
        let mut out: Vec<Thread> = pr["reviewThreads"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| Thread {
                id: t["id"].as_str().unwrap_or("").to_string(),
                path: t["path"].as_str().map(|s| s.to_string()),
                line: t["line"].as_u64().or(t["originalLine"].as_u64()).map(|l| l as u32),
                old_side: t["diffSide"].as_str() == Some("LEFT"),
                resolved: t["isResolved"].as_bool().unwrap_or(false),
                resolvable: true,
                outdated: t["isOutdated"].as_bool().unwrap_or(false),
                notes: t["comments"]["nodes"].as_array().into_iter().flatten().map(note).collect(),
            })
            .collect();
        out.extend(pr["comments"]["nodes"].as_array().into_iter().flatten().map(|c| Thread {
            id: String::new(),
            path: None,
            line: None,
            old_side: false,
            resolved: false,
            resolvable: false,
            outdated: false,
            notes: vec![note(c)],
        }));
        Ok(out)
    }

    /// Without login GitHub has no GraphQL: review comments grouped by reply,
    /// and the conversation; no resolved state.
    fn github_threads_rest(&self, n: u64) -> Result<Vec<Thread>, String> {
        let rc = self.call("GET", &format!("repos/{}/pulls/{n}/comments?per_page=100", self.project), None)?;
        let ic = self.call("GET", &format!("repos/{}/issues/{n}/comments?per_page=100", self.project), None)?;
        let note = |c: &Value| Note {
            id: c["id"].as_u64().map(|i| i.to_string()).unwrap_or_default(),
            author: c["user"]["login"].as_str().unwrap_or("ghost").to_string(),
            body: c["body"].as_str().unwrap_or("").to_string(),
            created: c["created_at"].as_str().unwrap_or("").to_string(),
        };
        let mut out: Vec<Thread> = vec![];
        for c in rc.as_array().into_iter().flatten() {
            if let Some(root) = c["in_reply_to_id"].as_u64() {
                if let Some(t) = out.iter_mut().find(|t| t.notes.first().is_some_and(|n| n.id == root.to_string())) {
                    t.notes.push(note(c));
                    continue;
                }
            }
            out.push(Thread {
                id: String::new(),
                path: c["path"].as_str().map(|s| s.to_string()),
                line: c["line"].as_u64().or(c["original_line"].as_u64()).map(|l| l as u32),
                old_side: c["side"].as_str() == Some("LEFT"),
                resolved: false,
                resolvable: false,
                outdated: c["line"].is_null(),
                notes: vec![note(c)],
            });
        }
        out.extend(ic.as_array().into_iter().flatten().map(|c| Thread {
            id: String::new(),
            path: None,
            line: None,
            old_side: false,
            resolved: false,
            resolvable: false,
            outdated: false,
            notes: vec![note(c)],
        }));
        Ok(out)
    }

    // --- writing ------------------------------------------------------------

    /// Answer in a thread (a general comment when the thread is a general one).
    pub fn reply(&self, n: u64, t: &Thread, body: &str) -> Result<(), String> {
        match self.kind {
            Kind::GitLab if !t.id.is_empty() => self.call("POST", &format!("projects/{}/merge_requests/{n}/discussions/{}/notes", self.pid(), t.id), Some(&json!({ "body": body }))).map(|_| ()),
            Kind::GitHub if t.path.is_some() => {
                let root = t.notes.first().map(|n| n.id.clone()).ok_or("empty thread")?;
                self.call("POST", &format!("repos/{}/pulls/{n}/comments/{root}/replies", self.project), Some(&json!({ "body": body }))).map(|_| ())
            }
            _ => self.comment(n, body),
        }
    }

    /// A comment on the whole request.
    pub fn comment(&self, n: u64, body: &str) -> Result<(), String> {
        let ep = match self.kind {
            Kind::GitHub => format!("repos/{}/issues/{n}/comments", self.project),
            Kind::GitLab => format!("projects/{}/merge_requests/{n}/notes", self.pid()),
        };
        self.call("POST", &ep, Some(&json!({ "body": body }))).map(|_| ())
    }

    /// Start a thread on lines `from..=to` of `path` (new side, or old side for
    /// removed lines).
    pub fn new_thread(&self, o: &Opened, path: &str, old_path: Option<&str>, from: u32, to: u32, old_side: bool, body: &str) -> Result<(), String> {
        let n = o.pr.number;
        match self.kind {
            Kind::GitHub => {
                let side = if old_side { "LEFT" } else { "RIGHT" };
                let mut b = json!({ "body": body, "commit_id": o.head, "path": path, "line": to, "side": side });
                if from < to {
                    b["start_line"] = json!(from);
                    b["start_side"] = json!(side);
                }
                self.call("POST", &format!("repos/{}/pulls/{n}/comments", self.project), Some(&b)).map(|_| ())
            }
            Kind::GitLab => {
                let mut pos = json!({
                    "position_type": "text", "base_sha": o.base, "start_sha": o.start, "head_sha": o.head,
                    "new_path": path, "old_path": old_path.unwrap_or(path),
                });
                pos[if old_side { "old_line" } else { "new_line" }] = json!(to);
                self.call("POST", &format!("projects/{}/merge_requests/{n}/discussions", self.pid()), Some(&json!({ "body": body, "position": pos }))).map(|_| ())
            }
        }
    }

    pub fn resolve(&self, n: u64, t: &Thread, resolved: bool) -> Result<(), String> {
        match self.kind {
            Kind::GitLab => self.call("PUT", &format!("projects/{}/merge_requests/{n}/discussions/{}?resolved={resolved}", self.pid(), t.id), None).map(|_| ()),
            Kind::GitHub => {
                let m = if resolved { "resolveReviewThread" } else { "unresolveReviewThread" };
                self.graphql(&format!("mutation($id:ID!){{{m}(input:{{threadId:$id}}){{thread{{id}}}}}}"), json!({ "id": t.id })).map(|_| ())
            }
        }
    }

    /// Finish a review: approve, ask for changes, or just comment.
    pub fn review(&self, n: u64, v: Verdict, body: &str) -> Result<(), String> {
        match self.kind {
            Kind::GitHub => {
                let event = match v {
                    Verdict::Approve => "APPROVE",
                    Verdict::RequestChanges => "REQUEST_CHANGES",
                };
                self.call("POST", &format!("repos/{}/pulls/{n}/reviews", self.project), Some(&json!({ "event": event, "body": body }))).map(|_| ())
            }
            Kind::GitLab => {
                match v {
                    Verdict::Approve => {
                        self.call("POST", &format!("projects/{}/merge_requests/{n}/approve", self.pid()), Some(&json!({})))?;
                    }
                    // GitLab has no "request changes" in its REST API: take back
                    // an approval and say why.
                    Verdict::RequestChanges => {
                        let _ = self.call("POST", &format!("projects/{}/merge_requests/{n}/unapprove", self.pid()), Some(&json!({})));
                    }
                }
                if !body.trim().is_empty() {
                    self.comment(n, body)?;
                }
                Ok(())
            }
        }
    }
}

fn gitlab_thread(d: &Value) -> Option<Thread> {
    let notes: Vec<&Value> = d["notes"].as_array()?.iter().filter(|n| !n["system"].as_bool().unwrap_or(false)).collect();
    let first = *notes.first()?;
    let pos = &first["position"];
    let path = pos["new_path"].as_str().or(pos["old_path"].as_str()).map(|s| s.to_string()).filter(|_| !pos.is_null());
    let (line, old_side) = match (pos["new_line"].as_u64(), pos["old_line"].as_u64()) {
        (Some(l), _) => (Some(l as u32), false),
        (None, Some(l)) => (Some(l as u32), true),
        _ => (None, false),
    };
    Some(Thread {
        id: d["id"].as_str().unwrap_or("").to_string(),
        path,
        line,
        old_side,
        resolved: notes.iter().any(|n| n["resolved"].as_bool().unwrap_or(false)) && notes.iter().filter(|n| n["resolvable"].as_bool().unwrap_or(false)).all(|n| n["resolved"].as_bool().unwrap_or(false)),
        resolvable: first["resolvable"].as_bool().unwrap_or(false),
        outdated: false,
        notes: notes
            .iter()
            .map(|n| Note {
                id: n["id"].as_u64().map(|i| i.to_string()).unwrap_or_default(),
                author: n["author"]["username"].as_str().unwrap_or("").to_string(),
                body: n["body"].as_str().unwrap_or("").to_string(),
                created: n["created_at"].as_str().unwrap_or("").to_string(),
            })
            .collect(),
    })
}

/// Run a command with `input` on stdin: (success, stdout, stderr).
fn run(mut c: Command, input: Option<String>) -> Result<(bool, String, String), String> {
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "not found".to_string() } else { e.to_string() })?;
    if let Some(mut stdin) = child.stdin.take() {
        let data = input.unwrap_or_default();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(data.as_bytes());
        });
    }
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    Ok((o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()))
}

/// The reason in an error answer: GitHub's message and errors, GitLab's
/// message (a string, or fields with lists) or error.
fn api_message(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let flat = |x: &Value| -> Vec<String> {
        match x {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a.iter().filter_map(|e| e.as_str().map(|s| s.to_string()).or_else(|| e.get("message").and_then(|m| m.as_str()).map(|s| s.to_string()))).collect(),
            Value::Object(o) => o.iter().flat_map(|(k, v)| v.as_array().into_iter().flatten().filter_map(|e| e.as_str()).map(move |s| format!("{k} {s}"))).collect(),
            _ => vec![],
        }
    };
    let mut parts = v.get("message").map(flat).unwrap_or_default();
    parts.extend(v.get("errors").map(flat).unwrap_or_default());
    if parts.is_empty() {
        parts = v.get("error").map(flat).unwrap_or_default();
    }
    let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join(": "))
}

fn parse(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(text).map_err(|e| format!("unexpected answer: {e}"))
}

fn last_line(s: &str) -> Option<String> {
    s.lines().map(|l| l.trim()).rfind(|l| !l.is_empty()).map(|l| l.to_string())
}

/// "3d", "5h", "12m" ago, from an ISO-8601 time.
pub fn ago(iso: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(iso) else { return String::new() };
    let s = (chrono::Utc::now().timestamp() - t.timestamp()).max(0);
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        86400..2592000 => format!("{}d", s / 86400),
        2592000..31536000 => format!("{}mo", s / 2592000),
        _ => format!("{}y", s / 31536000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes() {
        assert_eq!(parse_remote("git@gitlab.com:group/sub/proj.git"), Some(("gitlab.com".into(), "group/sub/proj".into())));
        assert_eq!(parse_remote("https://github.com/o/r"), Some(("github.com".into(), "o/r".into())));
        assert_eq!(parse_remote("https://user:tok@git.example.com:8443/team/app.git/"), Some(("git.example.com".into(), "team/app".into())));
        assert_eq!(parse_remote("ssh://git@git.example.com:2222/team/app.git"), Some(("git.example.com".into(), "team/app".into())));
        assert_eq!(parse_remote("/srv/repos/app.git"), None);
        assert_eq!(parse_remote("C:/repos/app"), None);
        assert_eq!(kind_of("gitlab.company.it", &[]), Some(Kind::GitLab));
        assert_eq!(kind_of("git.company.it", &[]), None);
        assert_eq!(kind_of("git.company.it", &[Conf { host: "git.company.it".into(), kind: Some(Kind::GitLab), ..Default::default() }]), Some(Kind::GitLab));
        // An SSH alias: the kind comes from the real host.
        assert_eq!(kind_of("work", &[Conf { host: "work".into(), server: Some("gitlab.company.it".into()), ..Default::default() }]), Some(Kind::GitLab));
    }

    #[test]
    fn error_answers() {
        let gh = r#"{"message":"Unprocessable Entity","errors":["Review Can not approve your own pull request"],"status":"422"}"#;
        assert_eq!(api_message(gh).as_deref(), Some("Unprocessable Entity: Review Can not approve your own pull request"));
        let gl = r#"{"message":{"base":["Note can't be blank"]}}"#;
        assert_eq!(api_message(gl).as_deref(), Some("base Note can't be blank"));
        assert_eq!(api_message(r#"{"error":"insufficient_scope"}"#).as_deref(), Some("insufficient_scope"));
        assert_eq!(api_message("not json"), None);
    }

    #[test]
    fn gitlab_discussions() {
        let d = json!({"id":"abc","notes":[
            {"id":1,"body":"why?","author":{"username":"ada"},"created_at":"2026-01-01T00:00:00Z","system":false,"resolvable":true,"resolved":false,
             "position":{"new_path":"src/a.rs","old_path":"src/a.rs","new_line":12,"old_line":null}},
            {"id":2,"body":"fixed","author":{"username":"bob"},"created_at":"2026-01-02T00:00:00Z","system":false,"resolvable":true,"resolved":false}]});
        let t = gitlab_thread(&d).unwrap();
        assert_eq!((t.path.as_deref(), t.line, t.old_side, t.resolved, t.notes.len()), (Some("src/a.rs"), Some(12), false, false, 2));
        let sys = json!({"id":"x","notes":[{"id":3,"body":"added 1 commit","system":true}]});
        assert!(gitlab_thread(&sys).is_none());
    }
}
