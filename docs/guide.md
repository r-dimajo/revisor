# revisor guide

The [README](../README.md) is the short version. This is everything else.

## Install options

The script installs one static binary to `~/.local/bin` (Linux and WSL; x86_64 and
arm64). On macOS it builds from source, which needs [Rust](https://rustup.rs).
`sh -s -- --dir /usr/local/bin` picks another folder, `--version v0.2.0` a release (a
build from source goes to `~/.cargo/bin`). On Windows 10/11 it goes to `%LOCALAPPDATA%\Programs\revisor` and into your
`PATH`; use Windows Terminal (the built-in terminal starts PowerShell).

## Reviewing

```sh
revisor                       # every repository under the current folder
revisor ~/work ~/oss/app      # several roots, or a VSCode .code-workspace file
```

1. **Source Control** lists the changes of the selected repository. Selecting a file
   shows it beside the graph with its changes inline, and you can edit it right there.
2. Tick the **☐ reviewed** box next to a file (`r`) when you are done with it. The mark
   is independent of staging and goes away by itself if the file changes again.
3. `Alt+V` marks the open file reviewed and jumps to the next unreviewed one, in any
   repository. `Alt+N` / `Alt+P` step through the changes.
4. Stage, revert or unstage a single change with `Alt+S` / `Alt+R` / `Alt+U`, then
   commit and push from the same screen.

## Coding agents

**9** Agents runs your coding agent beside the review, in the workspace folder, so it
sees every repository: Claude Code (`claude`), Codex (`codex`), Antigravity (`agy`),
OpenCode (`opencode`) or any CLI you add. The first time it asks which one you use;
revisor remembers it and starts it on every launch. `⇄ Change agent` (or right-click)
switches.

```toml
[[agents]]                 # in config.toml
name = "Aider"
command = "aider --no-auto-commits"
```

It is the CLI you installed and signed in to, run in a terminal as any terminal would:
revisor does not ship, change or talk to it, and never touches its credentials.

- **Ctrl+click** a `file:line` (or a URL) in its output to open it in the Editor.
- **Alt+A** in the Editor writes a review comment on the selected lines into the agent's
  prompt (`src/auth.rs:12-15: use the config value`), without sending it: add a few,
  then press Enter in the agent.
- Files the agent changes after it started get a **✦** in Source Control, so you know
  what to review.

### Let the agent show you things (MCP)

`revisor mcp` is an MCP server. Right-click the Agents view → **Connect to revisor**
registers it with your agent's own command (shown before it runs), for example
`claude mcp add --scope user revisor -- revisor mcp`. The agent then gets four tools:

- `show_changes`: open a changed file as an inline diff, ready for your review;
- `open_file`: show you a file at a line;
- `review_status`: the changed files of every repository, and which ones you marked
  reviewed;
- `propose_commit_message`: put a commit message in a repository's commit box, for you
  to check and commit (it never commits), when you ask for one in the chat.

The **✦ Generate** button on the commit message box has the agent write that message in
the background, without touching your conversation: revisor runs its non-interactive
mode (`claude -p`, `codex exec`, `opencode run`) with the diff, and puts the answer in
the box. For other CLIs set `commit_command` in their `[[agents]]` entry (the prompt
goes to stdin, or in place of `{prompt}`). Right-click the button to set rules it
always follows, saved as `commit_instructions` in config.toml:

```toml
commit_instructions = "Conventional Commits, one line, no Co-Authored-By trailer"
```

Add `mcp_add = "…{revisor} mcp"` to an `[[agents]]` entry for other CLIs.

## Pull and merge requests

View `5` lists the open pull requests (GitHub) or merge requests (GitLab) of the
active repository. Opening one fetches its code with git and shows it like a commit:
the changed files with reviewed checkboxes, the diff in the editor, and every thread
(on lines, or about the whole request) with its state. In the editor, each thread
sits under its line, folded or open (resolved ones start folded): read the
conversation, reply and resolve right there. `Alt+M` opens a new thread under the
selected lines, with the box to write it in place (`Enter` sends, `Esc` cancels).
From the view you can also comment on the whole request, approve and request changes.

The code comes with plain `git fetch`, using the credentials git already has (your
SSH key or credential helper). Lists, threads and comments go through the forge's API,
set up below. revisor never stores credentials.

### Setting up GitHub

Install [`gh`](https://cli.github.com) and log in once:

```sh
gh auth login
```

That is all: revisor runs `gh api` for every call. Without `gh`, put a token in
`GH_TOKEN` (or `GITHUB_TOKEN`): a fine-grained token with *Pull requests: read and
write* on the repositories, or a classic one with the `repo` scope. With no login and
no token, public repositories are read only, and GitHub allows few anonymous calls an
hour.

GitHub Enterprise: `gh auth login --hostname github.example.com`. A host whose name
does not contain `github` needs a `[[forges]]` entry with `kind = "github"` (below).

### Setting up GitLab

Install [`glab`](https://gitlab.com/gitlab-org/cli) and log in for each instance you
use:

```sh
glab auth login                                  # gitlab.com
glab auth login --hostname gitlab.example.com    # your company's GitLab
```

The token glab asks for needs the `api` scope (`read_api` only lets you read).
Without `glab`, put a token in an environment variable: `GITLAB_TOKEN` for gitlab.com,
any name you like for other instances, given as `token_env` in `config.toml`.
gitlab.com hides threads from anonymous users, so reading them needs a login too.

### Several GitLab instances at once

Nothing to switch: each repository uses the host of its remote (`upstream` first, then
`origin`, then the others), so one workspace can mix gitlab.com, a company GitLab and
GitHub. glab keeps one login per host, and revisor asks glab for the right one.

A host whose name contains `gitlab` (or `github`) is recognized by itself. Anything
else goes in `~/.config/revisor/config.toml` (Windows: `%APPDATA%\revisor\config.toml`),
one `[[forges]]` entry per host:

```toml
# The company GitLab, with glab logged in for it: only the kind is needed.
[[forges]]
host = "git.example.com"
kind = "gitlab"

# Another instance, without glab: a token from an environment variable.
[[forges]]
host = "code.client.org"
kind = "gitlab"
token_env = "CLIENT_GITLAB_TOKEN"

# Remotes that use an SSH alias from ~/.ssh/config (git@work:group/app.git):
# `server` is the real host, used for the API, the login and the links.
[[forges]]
host = "work"
server = "gitlab.example.com"

# GitLab served under a path, or on another port: the API address.
[[forges]]
host = "intranet.example.com"
kind = "gitlab"
api = "https://intranet.example.com/gitlab/api/v4"
```

If the company uses its own certificate authority, tell glab
(`glab config set ca_cert /path/to/ca.pem --host git.example.com`) and, for calls made
with a token, curl (`CURL_CA_BUNDLE=/path/to/ca.pem`).

To check a setup, open view `5` on a repository: the header shows the host and project
it found. When something is missing, the view says what: no remote it knows, not logged
in for that host, or the forge's own error.

## Views and layout

Views are grouped in **tabs**, each with its own layout and its own editor. A first
start has three: **Workspace** (Files and Search, an editor over a terminal, the agent),
**Changes** (Source Control, Git Graph, the diff, the output) and **Reviews** (pull
requests and their files).
`Alt+1`–`9` go to a tab. `+` adds one; right-click a tab to add a view, rename it,
reset its layout, move or close it. The repositories are in every tab, with one
selection for all. The tab bar goes on top, at the bottom or on the left: see Settings
(`⚙ Settings` at the end of the tab bar, or `,`).

The views: Repositories, Source Control, Git Graph, Editor, Pull Requests, Files,
Search (`git grep`), Terminal (shells, as many as you like), Agents, and Output (every
git command revisor runs; it opens by itself on errors).

Files, Search, Terminal and Agents work on the whole workspace folder: its repositories
(with their branch) and the files beside them, like launch scripts or local settings,
which you can open and edit too. Files shows everything on disk, git-ignored files
included, except `.git`; Search leaves out ignored files, and dependency and cache
folders (`node_modules`, `target`, …). The switch on the Files border (or `w`) narrows Files to the
active repository. Right-click a file or folder for New File/Folder, Cut, Copy, Paste,
Rename, Delete and Copy (Relative) Path; repository folders themselves are left alone.

The Editor shows a file opened from Source Control or the Graph with its changes inline
(green and red); a file opened from Files or Search plainly, like any editor. Each way
remembers its own Fold / Inline / Patch toggles.

Views live in tabbed groups. **Drag a tab** by its title onto another group's tabs, onto
one side of a group to split it, or onto a screen edge to make a new bar. Drag borders
to resize. `_` folds a group in place, with all its tabs, to one line (or a narrow
column); click it to open it again. `×` closes a view; the tab's menu (Add View) brings
it back. Layouts are saved.

To move fast through a long file or list, drag its scrollbar, or hold Alt while turning
the wheel to scroll a page at a time.

Long lines and names cut with `…` scroll sideways, in the editor and in every list: two
fingers on a trackpad, a wheel that tilts, or `Shift` and the wheel. In Terminal and
Agents the program gets it.

## Keys

The status bar shows only the modes, each view its own keys on its bottom border; `F1` lists every key.

| | |
|---|---|
| Anywhere | `Alt+1`–`9` go to a tab (plain `1`–`9` in lists) · `Alt+arrows` move focus · `m` / right-click menu · `,` settings · `F1` help · `q` quit |
| Modes | `Ctrl+p` views: `a` add, `HJKL` move, `x` close, `s` side bar, `z` zoom · `Ctrl+n` resize |
| Repositories | `[` `]` previous/next · `f` fetch · `p` pull · `P` push · `S` sync |
| Source Control | `Space` stage/unstage · `r` reviewed · `d` discard · `i` message · `Ctrl+Enter` commit |
| File view | `Ctrl+PgUp`/`Ctrl+PgDn` previous/next tab · `Ctrl+W` close tab · `Ctrl+S` save · `Alt+V` reviewed & next · `Alt+N`/`Alt+P` next/previous change · `Alt+S`/`Alt+R`/`Alt+U` stage/revert/unstage · `Alt+C` fold · `Alt+X` patch |
| Pull Requests | `Enter` open · `Space` reviewed · `a` reply · `x` resolve · `c` comment · `m` approve / request changes · `Esc` back · in a file `Alt+M` comments on the selected lines |
| Search | type to search · `Alt+C` case · `Alt+W` word · `Alt+R` regex · `Tab` files to include |
| Terminal, Agents | everything goes to the program except `Alt+1`–`9` and `Alt+arrows` · drag selects and copies (a program that uses the mouse itself gets the drag: hold `Shift` for your own terminal's selection) · `Ctrl+click` opens a file:line · Terminal: `Alt+N` new shell, `Alt+W` close, `Alt+,`/`Alt+.` switch |

## Themes and config

`T` picks a color theme (23 built in, live preview), `I` an icon set. A custom theme
needs only `bg`, `fg` and `accent`:

```toml
extends = "tokyo-night"   # optional
bg = "#0d0221"
fg = "#e8e3f5"
accent = "#ff2a6d"
```

**Settings** (`,`, or ⚙ Settings at the end of the tab bar) gathers the theme,
the file icons, the coding agent, the commit message rules, the external editor, update
checks and where the tabs go. It warns only about what would not work: an agent or
editor not on your PATH, or icons that need a Nerd Font when your terminal's font is
not one (read from Windows Terminal and Alacritty; WezTerm, Ghostty and kitty draw the
icons themselves; `nerd_font = true` or `false` in config.toml settles it by hand).

For themes, `revisor theme-install FILE` adds one, `revisor theme-export NAME` prints one. Settings
live in `~/.config/revisor/config.toml` (`theme`, `icons`, `editor`, `check_updates`…).
File icons start as colored dots, which work with any font; with a
[Nerd Font](https://www.nerdfonts.com) in your terminal, press `I` for the Seti or
Material icons.

revisor checks GitHub for a new release at every start (and hourly while open); a new one opens the update dialog and stays as `⬆` on the tab bar. `U` installs it in place.
`check_updates = false` or `REVISOR_NO_UPDATE_CHECK=1` turns that off.

## Builds

The default build highlights about 200 languages with the grammars `bat` uses (~4 MB).
For small machines and containers there is a lite build: a built-in highlighter for
about 35 languages, ~1.8 MB, a few MB of memory.

```sh
cargo build --release                         # full (default)
cargo build --release --no-default-features   # lite
scripts/demo-workspace.sh /tmp/demo           # a workspace to try it on
```

Claude Code, Codex, Antigravity and OpenCode are trademarks of their owners; revisor is
not affiliated with them.

revisor calls the `git` CLI, so hooks, credential helpers, signing and the rest of your
git config behave exactly as in your shell.
