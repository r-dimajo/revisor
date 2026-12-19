#!/usr/bin/env bash
# Create a small multi-repository workspace to try revisor (and to take the
# README screenshots): a Rust API, a TypeScript web app, infrastructure scripts
# and docs, with branches, merges, tags, a remote, and uncommitted
# "AI-generated" changes waiting for review.
#
#   scripts/demo-workspace.sh [DIR]     (default: /tmp/revisor-demo)
#   revisor DIR
set -euo pipefail

DIR=${1:-/tmp/revisor-demo}
rm -rf "$DIR"
mkdir -p "$DIR/.remotes"
cd "$DIR"

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
T=1765000000 # fixed clock: every run gives the same hashes
who() { export GIT_AUTHOR_NAME="$1" GIT_AUTHOR_EMAIL="$2" GIT_COMMITTER_NAME="$1" GIT_COMMITTER_EMAIL="$2"; }
commit() {
  T=$((T + 5400))
  GIT_AUTHOR_DATE="@$T +0100" GIT_COMMITTER_DATE="@$T +0100" git commit -q -m "$1" "${@:2}"
}
merge() {
  T=$((T + 3600))
  GIT_AUTHOR_DATE="@$T +0100" GIT_COMMITTER_DATE="@$T +0100" git merge -q --no-ff -m "$2" "$1"
}
new_repo() {
  git init -q -b main "$1"
  cd "$1"
  git config user.useConfigOnly false
  git config commit.gpgsign false
}
publish() { # bare "origin" next to the workspace, so ahead/behind and remote branches show
  git init -q --bare -b main "$DIR/.remotes/$1.git"
  git remote add origin "$DIR/.remotes/$1.git"
  git push -q origin --all 2>/dev/null
  git push -q origin --tags 2>/dev/null
  git branch -q -u origin/main main
}
ada() { who "Ada Moreno" "ada@example.com"; }
sam() { who "Sam Okafor" "sam@example.com"; }
mia() { who "Mia Chen" "mia@example.com"; }

# ---------------------------------------------------------------- api (Rust)
new_repo api
ada
mkdir -p src
cat > Cargo.toml <<'EOF'
[package]
name = "api"
version = "0.1.0"
edition = "2021"

[dependencies]
axum = "0.7"
serde = { version = "1", features = ["derive"] }
tokio = { version = "1", features = ["full"] }
EOF
cat > src/main.rs <<'EOF'
use axum::{routing::get, Router};

mod handlers;

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/health", get(handlers::health))
        .route("/users/:id", get(handlers::user));
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
EOF
cat > src/handlers.rs <<'EOF'
use axum::{extract::Path, Json};
use serde::Serialize;

#[derive(Serialize)]
pub struct User {
    id: u64,
    name: String,
}

/// Liveness probe.
pub async fn health() -> &'static str {
    "ok"
}

/// Query string of the list endpoint.
#[derive(serde::Deserialize)]
pub struct Page {
    pub offset: Option<u64>,
    pub limit: Option<u64>,
}

impl Page {
    /// At most 100 users per page.
    pub fn limit(&self) -> u64 {
        self.limit.unwrap_or(20).min(100)
    }

    pub fn offset(&self) -> u64 {
        self.offset.unwrap_or(0)
    }
}

/// The ids of one page of users.
pub fn page_ids(page: &Page) -> std::ops::Range<u64> {
    page.offset()..page.offset() + page.limit()
}

pub async fn user(Path(id): Path<u64>) -> Json<User> {
    Json(User { id, name: format!("user-{id}") })
}
EOF
printf '# api\n\nHTTP service for the demo workspace.\n' > README.md
git add -A && commit "Initial API skeleton"
sam
printf 'target/\n' > .gitignore
git add -A && commit "Ignore build output"
git checkout -q -b feature/rate-limit
cat >> src/handlers.rs <<'EOF'

pub const MAX_REQUESTS_PER_MINUTE: u32 = 120;
EOF
git add -A && commit "Add rate limit constant"
ada
git checkout -q main
sed -i 's/HTTP service for the demo workspace./HTTP service for the demo workspace.\n\nRun with `cargo run`./' README.md
git add -A && commit "Document how to run the service"
sam
merge feature/rate-limit "Merge branch 'feature/rate-limit'"
git tag v0.1.0
ada
sed -i 's/version = "0.1.0"/version = "0.2.0"/' Cargo.toml
git add -A && commit "Release 0.2.0"
git checkout -q -b feature/metrics
printf '\n## Metrics\n\nPrometheus metrics are served on `/metrics`.\n' >> README.md
git add -A && commit "Describe the metrics endpoint"
git checkout -q main
publish api
git branch -q -D feature/metrics
mia
sed -i 's/Run with `cargo run`./Run with `cargo run --release`./' README.md
git add -A && commit "Run the release build in the README"
# Uncommitted changes, as an AI assistant would leave them.
cat > src/handlers.rs <<'EOF'
use axum::{extract::Path, http::StatusCode, Json};
use serde::Serialize;

#[derive(Serialize)]
pub struct User {
    id: u64,
    name: String,
    email: Option<String>,
}

/// Liveness probe.
pub async fn health() -> &'static str {
    "ok"
}

/// Query string of the list endpoint.
#[derive(serde::Deserialize)]
pub struct Page {
    pub offset: Option<u64>,
    pub limit: Option<u64>,
}

impl Page {
    /// At most 100 users per page.
    pub fn limit(&self) -> u64 {
        self.limit.unwrap_or(20).min(100)
    }

    pub fn offset(&self) -> u64 {
        self.offset.unwrap_or(0)
    }
}

/// The ids of one page of users.
pub fn page_ids(page: &Page) -> std::ops::Range<u64> {
    page.offset()..page.offset() + page.limit()
}

/// Look a user up by id. Ids above 10 000 do not exist.
pub async fn user(Path(id): Path<u64>) -> Result<Json<User>, StatusCode> {
    if id > 10_000 {
        return Err(StatusCode::NOT_FOUND);
    }
    let name = format!("user-{id}");
    Ok(Json(User { id, email: Some(format!("{name}@example.com")), name }))
}

pub const MAX_REQUESTS_PER_MINUTE: u32 = 120;
EOF
cat > src/auth.rs <<'EOF'
//! Bearer token check (generated draft, needs review).

pub fn is_authorized(header: Option<&str>) -> bool {
    match header {
        Some(h) => h.starts_with("Bearer ") && h.len() > 7,
        None => false,
    }
}
EOF
sed -i 's/edition = "2021"/edition = "2024"/' Cargo.toml
git add Cargo.toml
cd ..

# ------------------------------------------------------- web (TypeScript)
new_repo web
mia
mkdir -p src
cat > package.json <<'EOF'
{
  "name": "web",
  "private": true,
  "scripts": { "dev": "vite", "build": "vite build" },
  "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" }
}
EOF
cat > src/App.tsx <<'EOF'
import { useEffect, useState } from "react";

type User = { id: number; name: string };

export default function App() {
  const [users, setUsers] = useState<User[]>([]);

  useEffect(() => {
    fetch("/api/users").then((r) => r.json()).then(setUsers);
  }, []);

  return (
    <ul>
      {users.map((u) => (
        <li key={u.id}>{u.name}</li>
      ))}
    </ul>
  );
}
EOF
git add -A && commit "Scaffold the web app"
ada
git checkout -q -b feature/dashboard
cat > src/Dashboard.tsx <<'EOF'
export function Dashboard({ count }: { count: number }) {
  return <h1>{count} users online</h1>;
}
EOF
git add -A && commit "Start the dashboard"
git checkout -q main
mia
printf 'node_modules/\ndist/\n' > .gitignore
git add -A && commit "Ignore node_modules and dist"
publish web
cat > src/App.tsx <<'EOF'
import { useEffect, useState } from "react";

type User = { id: number; name: string; email?: string };

export default function App() {
  const [users, setUsers] = useState<User[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    fetch("/api/users")
      .then((r) => (r.ok ? r.json() : Promise.reject(r.statusText)))
      .then(setUsers)
      .catch((e) => setError(String(e)));
  }, []);

  if (error) return <p className="error">Failed to load users: {error}</p>;

  return (
    <ul>
      {users.map((u) => (
        <li key={u.id}>
          {u.name} {u.email && <small>{u.email}</small>}
        </li>
      ))}
    </ul>
  );
}
EOF
cd ..

# ------------------------------------------------------------ infra (shell)
new_repo infra
sam
cat > deploy.sh <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "Deploying ${1:?usage: deploy.sh ENV}"
EOF
cat > docker-compose.yml <<'EOF'
services:
  api:
    build: ../api
    ports: ["8080:8080"]
EOF
git add -A && commit "Deploy script and compose file"
publish infra
# A teammate pushed a fix: main is one commit behind origin.
git clone -q "$DIR/.remotes/infra.git" "$DIR/.remotes/infra-tmp"
(cd "$DIR/.remotes/infra-tmp" && git config user.useConfigOnly false && ada && sed -i 's/8080:8080/80:8080/' docker-compose.yml && git commit -qam "Expose the API on port 80" && git push -q origin main)
rm -rf "$DIR/.remotes/infra-tmp"
git fetch -q origin
cd ..

# --------------------------------------------------------- docs (Markdown)
new_repo docs
mia
cat > index.md <<'EOF'
# Demo workspace

- **api**: Rust HTTP service
- **web**: React front end
- **infra**: deployment
EOF
git add -A && commit "Workspace overview"
printf '\n## Getting started\n\nRun `revisor` in this folder.\n' >> index.md
cd ..

echo "Demo workspace ready: revisor $DIR"
