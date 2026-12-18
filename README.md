# anygit

A fast, native terminal Git client built around **workspaces with many repositories**,
modelled on VSCode's Source Control view and the *Git Graph* extension, with full
mouse support.

```
╭─ REPOSITORIES ──────────── 4 ─╮╭─ GIT GRAPH · api ───────────────────────────────── ⎇ main ─╮
│▌ api          ⎇ main* 1↑  3   ││Branches: Show All ▾  ☑ Show Remote Branches   ⌕ Find ⟳ ⤓ ↓ ↑ │
│  lib                  ⎇ main  ││ Graph  Description                       Date        Commit  │
│  tools             ⎇ develop  ││ ◌      Uncommitted Changes (3)           *           *       │
│  web          ⎇ main*  1      ││ ┆ ●     feature/ui  origin  Start UI…    18 Dec 2026 d5392c0a│
╰───────────────────────────────╯│ ◉─┼─╯   ⎇ main  Local only commit        18 Dec 2026 39f2d764│
╭─ SOURCE CONTROL · api ────────╮│ ●─┼─╮   ◇ v0.1.0  Merge branch 'feat…'   18 Dec 2026 fcdc5431│
│ ╭───────────────────────────╮ ││ ●─╯ │  Fix typo in README              18 Dec 2026 fb1c0ae4│
│ │ Message (Ctrl+Enter …)    │ │╰─────────────────────────────────────────────────────────────╯
│ ╰───────────────────────────╯ │╭─ CHANGES · README.md (Working Tree) ───────────── +1 −0 ─╮
│        ✓ Commit         │ ▾  ││ @@ -4,3 +4,4 @@                                            │
│ ⌄ Staged Changes          1   ││   6    6   ahead                                           │
│   README.md                M  ││        7 + change                                          │
```

## Why

VSCode handles many repositories in one window really well, but it is not a terminal app.
lazygit is a great terminal app, but it handles one repository at a time. anygit covers
both cases:

- **One active repository at a time.** It is highlighted in *Repositories*. Switching
  it (click, `j`/`k`, `[` / `]`) switches the Source Control view and the graph together.
  The graph has no separate repository selector.
- **VSCode-style commit flow.** Message box, a big *Commit* button with a ▾ dropdown
  (Amend, Commit & Push, Commit & Sync, Undo Last Commit, Stash…), and Staged/Changes
  groups with inline `+` `−` `↶` buttons. When nothing is staged it offers to stage all
  and commit, like VSCode's smart commit. When there is nothing to commit, the button
  becomes *Sync Changes 1↓ 2↑* or *Publish Branch*.
- **Git Graph style graph.** Ordered (`--date-order`) lane graph with colored branches,
  branch/remote/tag/stash labels, and an *Uncommitted Changes* node. Clicking a commit
  expands its details inline: hash, parents, author, message, changed files with +/−
  counts. Clicking a file shows its diff. Like git-graph, a connector row between
  commits keeps each branch a continuous line, and the merge and branch curves are drawn
  there, so a commit row holds only its dot. *Compact* (`c`) packs one commit per row
  instead.
- **Everything is interactive.** Right-click a commit, branch label, remote branch, tag,
  stash or the uncommitted node for the same actions git-graph offers. Each one opens a
  dialog with the usual options (`--no-ff`, squash, force delete, reset mode, include
  untracked…).
- **Git OUTPUT panel.** Like VSCode's *Output › Git*, the bottom-right panel has a
  **CHANGES | OUTPUT** tab bar (`O` toggles it). Every command you run (commit, push,
  checkout…) is listed with its time, repository, exit code, duration and full
  stdout/stderr. Failures are shown in red, and a `✗N` badge on the tab counts the
  errors you haven't looked at yet. Error dialogs have a *Show Output* button. Tick
  *Background* to also see the refresh commands anygit runs on its own.
- **File trees with icons.** File lists (Staged / Changes and a commit's changed files)
  show as a folder tree, with single-child folders compacted like VSCode (`src/net/http`),
  or as a flat list (`v` or `F4`). Folders collapse, and staging or discarding a folder
  acts on everything under it. File-type icons come in several sets: `seti`, `material`
  and `codicons` (these need a [Nerd Font](https://www.nerdfonts.com)), `dots` (any font)
  or `none`. Press `I` to try them with a live preview.
- **Keyboard first, htop style.** Each pane has a number (`1` Repositories, `2` Source
  Control, `3` Git Graph, `4` Changes, `5` Output), shown in its title and in the bottom
  bar. Press the number to jump there, or `Alt+1-5` while typing. `F1`–`F10` cover the
  common actions, `m` / `F9` opens the context menu of the selection, and inside menus
  `1`–`9` or an item's first letter picks it.
- **Resizable graph columns.** Drag the `│` edges in the graph header. Double-click an
  edge to reset it, and right-click the header to hide Date, Author or Commit. From the
  keyboard: `Ctrl+n`, then `c` picks a column and `<` / `>` resize it.
- **Panes like zellij.** Drag any border with the mouse, or press `Ctrl+n` for resize
  mode. `Alt+h/j/k/l` moves focus, `Alt+=`/`Alt+-` grows or shrinks the focused pane,
  and `Alt+f` makes it fullscreen.
- **Fast.** Every git call runs on a background thread, so the UI never blocks. Laying
  out a 30,000-commit graph takes about 7 ms. Idle CPU stays under 1% and memory at a
  few MB. History loads 1,000 commits at a time and the next page loads when you reach
  the end.

## Install

```sh
cargo install --path .
```

Requires `git` in `PATH`. Works best in a true-color terminal (kitty, WezTerm, Ghostty,
Alacritty, foot, iTerm2, Windows Terminal). Pick the `terminal` theme for terminals
without true color.

## Usage

```sh
anygit                         # scan the current folder (depth 3) for repositories
anygit ~/work ~/oss/project    # several roots
anygit my.code-workspace       # a VSCode multi-root workspace
anygit --depth 5 --theme nord
```

Inside the app, *+ Add Repository…* (or `a` in the Repositories pane) adds more
repositories.

## Keys

| Where | Keys |
|---|---|
| Global | `1`–`5` / `Alt+1`–`5` jump to pane · `Tab` cycle panes · `Alt+hjkl` focus · `Ctrl+n` resize mode · `Alt+= / Alt+-` grow/shrink · `Alt+f` / `z` fullscreen · `[` `]` switch repo · `f` fetch · `p` pull · `P` push · `S` sync · `R` refresh · `O` git output · `i` write message · `v` tree/list · `T` color theme · `I` icon theme · `m` context menu · `?` help · `q` quit |
| Function keys | `F1` help · `F2` commit message · `F3` find · `F4` tree/list · `F5` refresh · `F6` branches · `F7` pull · `F8` push · `F9` context menu · `F10` quit |
| Menus | `j`/`k` move · `1`–`9` pick · first letter jumps · `Enter` run · `Esc` close |
| Source Control | `Ctrl+Enter` / `Alt+Enter` / `Ctrl+s` commit · `Space` stage/unstage (file, folder, group) · `h`/`l` collapse/expand folder · `d` discard · `a` / `u` stage/unstage all · `c` primary button |
| Git Graph | `Enter`/`l` details · `Esc`/`h` close · `J`/`K` next/prev file (`Enter` opens its diff) · `y` copy hash · `m` actions menu · `o` checkout · `b` branch · `t` tag · `r` toggle remotes · `c` compact rows · `/` find · `n`/`N` |
| Diff | `j`/`k` scroll · `{` `}` previous/next hunk · `h`/`l` horizontal scroll |
| Output | `O` show/hide · `j`/`k` scroll · `G` follow · `v` background commands · `x` clear · `c` back to Changes |
| Resize mode (`Ctrl+n`) | `hjkl` move borders · `+`/`-` grow/shrink · `c` pick graph column · `<` `>` narrow/widen it · `0` reset columns |
| Mouse | click, right-click menus, double-click a branch label to check it out, drag pane borders and graph column edges, wheel |

Interactive programs (`git rebase -i`, `$EDITOR`, a shell in the repository) run in the
foreground: anygit suspends itself and comes back when they exit.

## Themes

Built in: `dark-modern` (default), `light-modern`, `retrowave`, `gruvbox-dark`,
`gruvbox-light`, `catppuccin-mocha`, `catppuccin-macchiato`, `catppuccin-frappe`,
`catppuccin-latte`, `ayu-dark`, `ayu-mirage`, `ayu-light`, `dracula`, `nord`,
`tokyo-night`, `one-dark`, `solarized-dark`, `solarized-light`, `monokai`, `everforest`,
`rose-pine`, `kanagawa`, `terminal` (uses your terminal's own palette).

Press `T` to open the picker. Moving through the list previews each theme live, `Enter`
keeps it (saved to `~/.config/anygit/config.toml`), and `Esc` reverts.

A custom theme is a small TOML file. Only `bg`, `fg` and `accent` are required, and every
other color is derived from them:

```toml
extends = "tokyo-night"     # optional: start from a built-in theme
bg = "#0d0221"
fg = "#e8e3f5"
accent = "#ff2a6d"
graph = ["#ff2a6d", "#01cdfe", "#05ffa1", "#b967ff"]
```

```sh
anygit theme-install themes/synthwave-night.toml   # copy into ~/.config/anygit/themes
anygit theme-export gruvbox-dark > mine.toml       # start from an existing theme
anygit themes                                      # list
```

Config keys in `~/.config/anygit/config.toml`: `theme`, `icons` (`seti`, `material`,
`codicons`, `dots`, `none`), `file_view` (`tree` or `list`), `compact_graph`, and
`graph_columns` (widths of graph, date, author and commit columns; 0 means auto for the
graph and hidden for the others). `--icons NAME` / `--no-icons` override the icon set.

*Customize Current Theme…* in the picker opens the current theme in `$EDITOR` and
reloads it when you save and quit.

## Architecture

| File | Role |
|---|---|
| `src/git.rs` | `git` CLI runner (detached from the TTY, no prompts) and parsers for status, log, refs, stashes, details and diffs |
| `src/graph.rs` | Lane layout. Cells store up/down/left/right connectivity and become box-drawing glyphs at render time |
| `src/app.rs` | State, background jobs over a channel, git actions, menus and dialogs, keyboard and mouse handling |
| `src/ui.rs` | Rendering straight into the ratatui buffer. Every clickable thing registers a hit rectangle |
| `src/theme.rs` | Theme engine and built-in themes |
| `src/widgets.rs` | Text editor, context menu, dialog |
| `src/tree.rs` | Flat path list → collapsible, compacted folder tree |
| `src/icons.rs` | File type detection and the icon sets |

anygit calls the `git` CLI instead of libgit2, so hooks, credential helpers, signing,
`includeIf` and the rest of your git config behave exactly as in your shell.
