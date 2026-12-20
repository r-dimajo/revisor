# revisor guide

The [README](../README.md) is the short version. This is everything else.

## Install options

The script installs one static binary to `~/.local/bin` (Linux and WSL, macOS; x86_64
and arm64). `sh -s -- --dir /usr/local/bin` picks another folder, `--version v0.2.0` a
release. On Windows 10/11 it goes to `%LOCALAPPDATA%\Programs\revisor` and into your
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

## Views and layout

Nine views, each with its number: **1** Repositories, **2** Source Control, **3** Git
Graph, **4** Editor, **5** Output (every git command revisor runs), **6** Files,
**7** Search (`git grep`), **8** Terminal (shells, as many as you like, listed on the
right), **9** Agents.

Files, Search, Terminal and Agents work on the whole workspace folder: its repositories
(with their branch) and the files beside them, like launch scripts or local settings,
which you can open and edit too. Dependency and cache folders (`node_modules`,
`target`, …) are left out. The switch on the Files border (or `w`) narrows it to the
active repository. Right-click a file or folder for New File/Folder, Cut, Copy, Paste,
Rename, Delete and Copy (Relative) Path; repository folders themselves are left alone.

The Editor shows a file opened from Source Control or the Graph with its changes inline
(green and red); a file opened from Files or Search plainly, like any editor. Each way
remembers its own Fold / Inline / Patch toggles.

Views live in tabbed groups. **Drag a tab** by its title onto another group's tabs, onto
one side of a group to split it, or onto a screen edge to make a new bar. Drag borders
to resize. `_` folds a group in place, with all its tabs, to one line (or a narrow
column); click it, or press one of its numbers, to open it again. `×` closes a view,
its number brings it back. The layout is saved.

To move fast through a long file or list, drag its scrollbar, or hold Shift or Alt
while turning the wheel to scroll a page at a time.

## Keys

The status bar shows only the modes; `F1` lists every key.

Tip: `F1` also works while a dialog is open.

| | |
|---|---|
| Anywhere | `Alt+1`–`9` go to a view (plain `1`–`9` in lists) · `Alt+hjkl` move focus · `m` / right-click menu · `F1` help · `q` quit |
| Modes | `Ctrl+p` views: `1`–`9` show/hide, `HJKL` move, `x` close, `s` side bar, `z` zoom, `r` reset · `Ctrl+n` resize |
| Repositories | `[` `]` previous/next · `f` fetch · `p` pull · `P` push · `S` sync |
| Source Control | `Space` stage/unstage · `r` reviewed · `d` discard · `i` message · `Ctrl+Enter` commit |
| File view | `Ctrl+PgUp`/`Ctrl+PgDn` previous/next tab · `Ctrl+W` close tab · `Ctrl+S` save · `Alt+V` reviewed & next · `Alt+N`/`Alt+P` next/previous change · `Alt+S`/`Alt+R`/`Alt+U` stage/revert/unstage · `Alt+C` fold · `Alt+X` patch |
| Search | type to search · `Alt+C` case · `Alt+W` word · `Alt+R` regex · `Tab` files to include |
| Terminal, Agents | everything goes to the program except `Alt+1`–`9` and `Alt+hjkl` · `Ctrl+click` opens a file:line · Terminal: `Alt+N` new shell, `Alt+W` close, `Alt+,`/`Alt+.` switch |

## Themes and config

`T` picks a color theme (23 built in, live preview), `I` an icon set. A custom theme
needs only `bg`, `fg` and `accent`:

```toml
extends = "tokyo-night"   # optional
bg = "#0d0221"
fg = "#e8e3f5"
accent = "#ff2a6d"
```

`revisor theme-install FILE` adds one, `revisor theme-export NAME` prints one. Settings
live in `~/.config/revisor/config.toml` (`theme`, `icons`, `editor`, `check_updates`…).

revisor checks GitHub for a new release once a day; `U` installs it in place.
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
