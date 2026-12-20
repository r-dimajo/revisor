//! `revisor mcp`: an MCP server (JSON-RPC over stdio) that lets the coding
//! agent show things to the user in the running revisor.
//!
//! The agent CLI starts `revisor mcp` itself (registered with its own, official
//! `mcp add` command, which revisor runs only when the user asks). That process
//! forwards each tool call to the revisor the user is running, over a localhost
//! socket guarded by a random token. revisor puts the address and the token in
//! the environment of its terminals (`REVISOR_BRIDGE`), and in a file of its
//! config folder for agents that do not pass their environment on.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};

/// A tool call from the agent, for the main loop; the answer goes back on `reply`.
pub struct Call {
    pub tool: String,
    pub args: Value,
    pub reply: Sender<Result<String, String>>,
}

/// What the agent may ask: (name, description, input schema).
fn tools() -> Value {
    json!([
        {
            "name": "open_file",
            "description": "Show a file to the user in revisor, the code review tool they are running beside you, optionally at a line (and selecting up to end_line). Use it to point the user at code you want them to look at. Paths may be absolute or relative to your working directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File to show." },
                    "line": { "type": "integer", "description": "1-based line to show." },
                    "end_line": { "type": "integer", "description": "Last line of a range to select." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "show_changes",
            "description": "Show the user the uncommitted changes of a file in revisor as an inline diff, ready for review. When you finish a task, call it once for every file you changed: each one opens in its own tab. Without a path, shows the next changed file to review.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Changed file to review." } }
            }
        },
        {
            "name": "propose_commit_message",
            "description": "Put a commit message in the commit box of a repository in revisor, for the user to review and commit. It does not commit. Use it when the user asks you for a commit message.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": { "type": "string", "description": "The repository: its path (absolute or relative to your working directory) or its name." },
                    "message": { "type": "string", "description": "The commit message: a subject line, then optionally a blank line and a body." }
                },
                "required": ["message"]
            }
        },
        {
            "name": "review_status",
            "description": "List the uncommitted changed files of every git repository in the user's revisor workspace, with the ones the user already marked as reviewed. Use it to see what the user has checked.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

// ---------------------------------------------------------------------------
// In revisor: the bridge
// ---------------------------------------------------------------------------

/// File with the address and token of the revisor started last.
fn bridge_file() -> PathBuf {
    crate::theme::config_dir().join("bridge")
}

/// A token nobody else can guess: hashes seeded by the OS's randomness.
fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..2)
        .map(|k| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(k ^ std::process::id() as u64);
            h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
            format!("{:016x}", h.finish())
        })
        .collect()
}

/// Listen for `revisor mcp` on localhost; the bridge (`ADDR TOKEN`) goes in the
/// terminals' environment. Calls reach the app once `serve` starts.
pub fn listen() -> Option<(TcpListener, String)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let bridge = format!("{} {}", listener.local_addr().ok()?, token());
    write_private(&bridge_file(), &bridge);
    Some((listener, bridge))
}

pub fn serve(listener: TcpListener, bridge: &str, tx: Sender<crate::app::Msg>) {
    let token = bridge.split(' ').nth(1).unwrap_or_default().to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (tx, token) = (tx.clone(), token.clone());
            std::thread::spawn(move || serve_bridge(stream, &token, &tx));
        }
    });
}

/// Forget the bridge file if it is still ours (on exit).
pub fn unlisten(bridge: &str) {
    let f = bridge_file();
    if std::fs::read_to_string(&f).is_ok_and(|s| s.trim() == bridge) {
        let _ = std::fs::remove_file(f);
    }
}

fn write_private(path: &std::path::Path, text: &str) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    if let Ok(mut f) = o.open(path) {
        let _ = f.write_all(text.as_bytes());
    }
}

/// One request per connection: `{"token", "tool", "args"}` in, `{"ok", "text"}` out.
fn serve_bridge(stream: TcpStream, token: &str, tx: &Sender<crate::app::Msg>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut line = String::new();
    let mut r = BufReader::new(&stream);
    if r.read_line(&mut line).is_err() {
        return;
    }
    let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    let answer = if req.get("token").and_then(|t| t.as_str()) != Some(token) {
        Err("not allowed".to_string())
    } else {
        let (rtx, rrx) = channel();
        let call = Call { tool: req["tool"].as_str().unwrap_or("").to_string(), args: req.get("args").cloned().unwrap_or(json!({})), reply: rtx };
        match tx.send(crate::app::Msg::Mcp(call)) {
            Ok(()) => rrx.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| Err("revisor did not answer".into())),
            Err(_) => Err("revisor is closing".into()),
        }
    };
    let out = match answer {
        Ok(t) => json!({ "ok": true, "text": t }),
        Err(e) => json!({ "ok": false, "text": e }),
    };
    let mut w = &stream;
    let _ = writeln!(w, "{out}");
}

// ---------------------------------------------------------------------------
// `revisor mcp`: the server the agent starts
// ---------------------------------------------------------------------------

/// The running revisor: from the environment, else from the bridge file.
fn find_bridge() -> Option<(String, String)> {
    let s = std::env::var("REVISOR_BRIDGE").ok().filter(|s| !s.is_empty()).or_else(|| std::fs::read_to_string(bridge_file()).ok())?;
    let mut it = s.split_whitespace();
    Some((it.next()?.to_string(), it.next()?.to_string()))
}

fn forward(tool: &str, args: &Value) -> Result<String, String> {
    let not_running = "revisor is not running. Start revisor (and your agent from its AGENTS view) to show files to the user.";
    let (addr, token) = find_bridge().ok_or(not_running)?;
    let stream = TcpStream::connect_timeout(&addr.parse().map_err(|_| not_running)?, Duration::from_secs(2)).map_err(|_| not_running)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let mut w = &stream;
    writeln!(w, "{}", json!({ "token": token, "tool": tool, "args": args })).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&line).map_err(|_| "revisor gave no answer".to_string())?;
    let text = v["text"].as_str().unwrap_or("").to_string();
    if v["ok"].as_bool() == Some(true) { Ok(text) } else { Err(text) }
}

/// Answer one JSON-RPC message (None for notifications).
pub fn handle(msg: &Value, call: &dyn Fn(&str, &Value) -> Result<String, String>) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => {
            let version = msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18");
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "revisor", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "revisor is the code review tool the user runs beside you. When you finish changing files, call show_changes for each changed file so the user can review them all, and use open_file to point them at code."
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            let args = msg["params"].get("arguments").cloned().unwrap_or(json!({}));
            match call(name, &args) {
                Ok(t) => json!({ "content": [{ "type": "text", "text": t }] }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
            }
        }
        _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("unknown method {method}") } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// `revisor mcp`: serve stdin/stdout until the agent closes it.
pub fn serve_stdio() -> i32 {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg, &forward),
            Err(_) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "parse error" } })),
        };
        if let Some(r) = reply
            && writeln!(out, "{r}").and_then(|_| out.flush()).is_err()
        {
            break;
        }
    }
    0
}

/// How to register `revisor mcp` with an agent: its official command, if it has one.
pub fn add_command(agent: &crate::sessions::Agent) -> Option<String> {
    let exe = std::env::current_exe().ok()?.to_string_lossy().into_owned();
    let exe = if exe.contains(' ') { format!("\"{exe}\"") } else { exe };
    let program = crate::sessions::split_command(&agent.command).into_iter().next().unwrap_or_default();
    let tpl = match (agent.mcp_add.as_deref(), program.as_str()) {
        (Some(t), _) => t.to_string(),
        (None, "claude") => "claude mcp add --scope user revisor -- {revisor} mcp".into(),
        (None, "codex") => "codex mcp add revisor -- {revisor} mcp".into(),
        (None, "opencode") => "opencode mcp add --global revisor -- {revisor} mcp".into(),
        _ => return None,
    };
    Some(tpl.replace("{revisor}", &exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_rpc() {
        let call = |tool: &str, args: &Value| -> Result<String, String> {
            match tool {
                "open_file" => Ok(format!("opened {}", args["path"].as_str().unwrap_or(""))),
                _ => Err("unknown tool".into()),
            }
        };
        let init = handle(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}), &call).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "revisor");
        assert!(handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}), &call).is_none());
        let list = handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), &call).unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 4);
        let r = handle(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"open_file","arguments":{"path":"a.rs"}}}), &call).unwrap();
        assert_eq!(r["result"]["content"][0]["text"], "opened a.rs");
        let r = handle(&json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope"}}), &call).unwrap();
        assert_eq!(r["result"]["isError"], true);
        let r = handle(&json!({"jsonrpc":"2.0","id":5,"method":"bogus"}), &call).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }
}
