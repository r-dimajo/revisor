# revisor

A terminal workspace for **reviewing code across many Git repositories**: Source
Control, Git Graph, an editable diff view, files, search and a shell, in one small
binary. Keep your coding agent (Claude Code, Codex, Gemini, opencode…) in one terminal
tab and revisor in the next.

![revisor: four repositories, the Git Graph and a syntax-highlighted diff](docs/screenshot.png)

```sh
curl -fsSL https://raw.githubusercontent.com/r-dimajo/revisor/main/install.sh | sh
```

Linux (including WSL) and macOS, x86_64 and arm64. Installs one static binary
(~4 MB) to `~/.local/bin`; options: `sh -s -- --dir /usr/local/bin`,
`--version v0.1.1`.

On Windows 10/11 (x86_64 and arm64), in PowerShell:

```powershell
irm https://raw.githubusercontent.com/r-dimajo/revisor/main/install.ps1 | iex
```

It installs to `%LOCALAPPDATA%\Programs\revisor` and adds it to your `PATH`. Use
Windows Terminal; the built-in terminal starts PowerShell.

Needs `git` in `PATH`. Or build it: `cargo install --locked --git
https://github.com/r-dimajo/revisor`.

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

## Views and layout

Eight views, each with its number: **1** Repositories, **2** Source Control, **3** Git
Graph, **4** Editor, **5** Output (every git command revisor runs), **6** Files,
**7** Search (all repositories, `git grep`), **8** Terminal (your `$SHELL` in the repo).

The Editor shows a file opened from Source Control or the Graph with its changes inline
(green and red); a file opened from Files or Search plainly, like any editor. Each way
remembers its own Fold / Inline / Patch toggles.

Views live in tabbed groups. **Drag a tab** by its title onto another group's tabs, onto
one side of a group to split it, or onto a screen edge to make a new bar. Drag borders
to resize. `×` closes a view, its number brings it back. The layout is saved.

## Keys

The status bar shows only the modes; `F1` lists every key.

| | |
|---|---|
| Anywhere | `Alt+1`–`8` go to a view (plain `1`–`8` in lists) · `Alt+hjkl` move focus · `m` / right-click menu · `F1` help · `q` quit |
| Modes | `Ctrl+p` views: `1`–`8` show/hide, `HJKL` move, `x` close, `s` side bar, `z` zoom, `r` reset · `Ctrl+n` resize |
| Repositories | `[` `]` previous/next · `f` fetch · `p` pull · `P` push · `S` sync |
| Source Control | `Space` stage/unstage · `r` reviewed · `d` discard · `i` message · `Ctrl+Enter` commit |
| File view | `Ctrl+PgUp`/`Ctrl+PgDn` previous/next tab · `Ctrl+W` close tab · `Ctrl+S` save · `Alt+V` reviewed & next · `Alt+N`/`Alt+P` next/previous change · `Alt+S`/`Alt+R`/`Alt+U` stage/revert/unstage · `Alt+C` fold · `Alt+X` patch |
| Search | type to search · `Alt+C` case · `Alt+W` word · `Alt+R` regex · `Tab` files to include |
| Terminal | everything goes to the shell except `Alt+1`–`8` and `Alt+hjkl` |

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

revisor calls the `git` CLI, so hooks, credential helpers, signing and the rest of your
git config behave exactly as in your shell.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Third-party notices are in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
