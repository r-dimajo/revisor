# anygit

A fast, native terminal Git client built around **workspaces with many repositories**,
modelled on VSCode's Source Control view and the *Git Graph* extension, with full
mouse support.

![anygit: four repositories, the Git Graph and a syntax-highlighted diff](docs/screenshot.png)

```sh
curl -fsSL https://raw.githubusercontent.com/r-dimajo/anygit/main/install.sh | sh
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
- **One file view for every change.** Selecting a file, in Source Control or in a
  commit of the graph, shows the whole file with its changes inline, like VSCode's diff
  editor: deleted lines in red between the lines, added and modified lines tinted, marks
  in the gutter, and unchanged regions folded away. Working-tree files are editable;
  staged versions and commits are read-only. Stage, unstage or revert a single change,
  and jump through every change of every repository with `Alt+N` / `Alt+P`. The classic
  patch is one key away (`Alt+X`). See
  [Reviewing AI-generated code](#reviewing-ai-generated-code).
- **Syntax highlighting that matches the theme.** Over 200 languages (the grammars
  `bat` uses) are detected from the file name, extension or shebang. Diffs and the editor
  are colored with each theme's own palette, so Dracula code looks like Dracula and
  Gruvbox code looks like Gruvbox.
- **Everything is interactive.** Right-click a commit, branch label, remote branch, tag,
  stash or the uncommitted node for the same actions git-graph offers. Each one opens a
  dialog with the usual options (`--no-ff`, squash, force delete, reset mode, include
  untracked…).
- **Git OUTPUT panel.** Like VSCode's *Output › Git*, the bottom-right panel has a
  **CHANGES | OUTPUT** tab bar (`O` toggles it). Every command you run (commit, push,
  checkout…) is listed with its time, repository, exit code, duration and full
  stdout/stderr. Failures are shown in red, and a `✗N` badge on the tab counts the
  errors you haven't looked at yet. Error dialogs have a *Show Output* button. Tick
  *Background* to also see the refresh commands anygit runs on its own. Drag over lines
  to select and copy them (double-click copies a command with its output), or use the
  panel's menu (`m`) to copy the last command or everything.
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
- **Panes like zellij.** The bottom bar stays short: the context menu (`m`), the modes
  and help. The `×` in a pane's title hides it (for example the graph, to give the file
  view the whole column); its number in the bottom bar brings it back. `Ctrl+p` enters
  pane mode, where `1`–`4` hide or show a pane, `b` puts
  Changes beside the graph instead of below it, `s` hides the side bar (also `Ctrl+b`
  everywhere) and `r` resets. Drag any border with the mouse, or press `Ctrl+n` for
  resize mode. `Alt+h/j/k/l` moves focus to the pane on that side, `Alt+=`/`Alt+-`
  grows or shrinks the focused pane, and `Alt+f` makes it fullscreen. The layout and
  sizes are saved.
- **Fast.** Every git call runs on a background thread, so the UI never blocks. Laying
  out a 30,000-commit graph takes about 7 ms. Idle CPU stays under 1% and memory at a
  few MB. History loads 1,000 commits at a time and the next page loads when you reach
  the end.

## Reviewing AI-generated code

![Reviewing a change in the built-in editor, Tokyo Night theme](docs/editor.png)

Coding agents leave changes in several repositories at once. anygit lists every repository
with pending changes, and the file view lets you go through all of them in one pass:

1. Run `anygit` in the folder that holds your repositories.
2. Select a changed file in *Source Control* (`2`, then `j`/`k`). It shows in the file
   view on the right, with unchanged regions folded. Press `Enter` (or `e`) to move into
   it. Keys now type text, so switch panes with `Alt+1`–`Alt+5`; `Esc` goes back to the
   list.
3. `Alt+N` jumps to the next change. After the last change of a file it opens the next
   changed file, then the next repository with changes. `Alt+P` goes back.
4. For each change: **`Alt+S` stages it** (accept), **`Alt+R` reverts it** (reject, undo
   with `Ctrl+Z`), or fix the code in place and save with `Ctrl+S`. The buttons on the
   change under the cursor do the same with the mouse. Staging moves to the next change.
5. Commit what you staged.

Notes:

- Changes are shown against the **index**, so a staged change stops being highlighted:
  what is left is what you haven't reviewed. A file under *Staged Changes* shows the
  index against `HEAD` (read-only), and `Alt+U` unstages one change. A file of a commit
  in the graph shows that commit against its parent (read-only); `e` opens the working
  copy instead.
- `Alt+C` folds or unfolds the unchanged regions (click a fold to open it), `Alt+D`
  turns the inline deleted lines off, `Alt+X` switches to the classic patch. While you
  type, a new change is only marked in the gutter, so the text does not jump; its
  deleted lines show up when you save.
- Edits are kept when you look at another file: the file gets a `●` in Source Control,
  and quitting asks whether to save.
- If an agent (or another editor) writes the file while it is open, anygit reloads it. If
  you have unsaved edits, it warns you instead.
- Keys follow VSCode and micro: `Ctrl+S`, `Ctrl+Z`/`Ctrl+Y`, `Ctrl+C`/`X`/`V` (whole line
  when nothing is selected), `Ctrl+A`, `Ctrl+D` duplicate line, `Ctrl+K` cut line,
  `Alt+↑`/`Alt+↓` move lines, `Tab`/`Shift+Tab` indent, `Ctrl+F` find, `Ctrl+G` go to
  line, `F9` or right-click for the menu, `Ctrl+W` closes.
- `Ctrl+V` pastes what you copied in anygit. To paste from other programs, use your
  terminal's paste (`Ctrl+Shift+V`, `Cmd+V`). Copying also reaches the system clipboard
  (OSC 52, `wl-copy`, `xclip`).
- **External editor.** `Ctrl+O` in the editor (or `E` in *Source Control*) opens the
  file in your own editor at the cursor's line. anygit suspends itself and comes back
  when the editor exits. It uses `editor` from the config, else `$VISUAL`, else
  `$EDITOR`. [TTT](https://tttedit.dev), micro, Helix, Vim/Neovim, nano, Emacs, Kakoune,
  Sublime, Zed and VSCode get the right "open at line" arguments:

  ```toml
  # ~/.config/anygit/config.toml
  editor = "ttt"            # or "micro", "hx", "nvim", "code --wait", ...
  ```

### What anygit is not

anygit is where changes get reviewed before they enter the history, not an IDE. It
won't grow a project-wide file explorer, language servers, a debugger or a terminal:
writing new code belongs in your editor, one `Ctrl+O` away. What it does add is
anything that helps you understand, accept, reject or touch up a change.

## Install

Linux (including WSL) and macOS, x86_64 and arm64:

```sh
curl -fsSL https://raw.githubusercontent.com/r-dimajo/anygit/main/install.sh | sh
```

The script downloads the latest release for your platform from GitHub, checks its
SHA-256 checksum and installs a single static binary to `~/.local/bin`. It tells you if
that folder is not on your `PATH`. Options:

```sh
curl -fsSL https://raw.githubusercontent.com/r-dimajo/anygit/main/install.sh | sh -s -- --dir /usr/local/bin
curl -fsSL https://raw.githubusercontent.com/r-dimajo/anygit/main/install.sh | sh -s -- --version v0.2.0
```

If no prebuilt binary fits your system, the script builds from source with `cargo`. You
can also do that yourself:

```sh
cargo install --locked --git https://github.com/r-dimajo/anygit
# or, from a clone:
cargo install --path .
```

Requires `git` in `PATH`. Works best in a true-color terminal (kitty, WezTerm, Ghostty,
Alacritty, foot, iTerm2, Windows Terminal). Pick the `terminal` theme for terminals
without true color.

### Updates

anygit checks GitHub for a new release at most once a day, in the background. When there
is one, the status bar shows `⬆ anygit X available (U)`. Press `U` (or click it) to
download, verify and install it in place, then restart. `U` also checks on demand. From
the shell:

```sh
anygit update           # install the latest release
anygit update --check   # only report
```

The check sends one request to `api.github.com` and nothing else. Turn it off with
`check_updates = false` in `~/.config/anygit/config.toml`, or set
`ANYGIT_NO_UPDATE_CHECK=1`.

To uninstall, delete the binary (`rm ~/.local/bin/anygit`) and, optionally,
`~/.config/anygit`.

### Try it on a demo workspace

```sh
scripts/demo-workspace.sh /tmp/anygit-demo   # four repos with branches, a remote and uncommitted changes
anygit /tmp/anygit-demo
```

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
| Global | `1`–`5` / `Alt+1`–`5` jump to pane · `Tab` cycle panes · `Alt+hjkl` focus · `Ctrl+p` pane mode · `Ctrl+b` side bar · `Ctrl+n` resize mode · `Alt+= / Alt+-` grow/shrink · `Alt+f` / `z` fullscreen · `[` `]` switch repo · `f` fetch · `p` pull · `P` push · `S` sync · `R` refresh · `O` git output · `i` write message · `v` tree/list · `T` color theme · `I` icon theme · `U` update · `m` context menu · `?` help · `q` quit |
| Function keys | `F1` help · `F2` commit message · `F3` find · `F4` tree/list · `F5` refresh · `F6` branches · `F7` pull · `F8` push · `F9` context menu · `F10` quit |
| Menus | `j`/`k` move · `1`–`9` pick · first letter jumps · `Enter` run · `Esc` close |
| Source Control | `Ctrl+Enter` / `Alt+Enter` / `Ctrl+s` commit · `Space` stage/unstage (file, folder, group) · `Enter` / `e` focus the file · `E` external editor · `h`/`l` collapse/expand folder · `d` discard · `a` / `u` stage/unstage all · `c` primary button |
| Git Graph | `Enter`/`l` details · `Esc`/`h` close · `J`/`K` next/prev file (`Enter` opens its diff) · `y` copy hash · `m` actions menu · `o` checkout · `b` branch · `t` tag · `r` toggle remotes · `c` compact rows · `/` find · `n`/`N` |
| Patch view | `x` / `e` back to the file view · `j`/`k` scroll · `{` `}` previous/next hunk · `h`/`l` horizontal scroll |
| File view | `Ctrl+S` save · `Esc` back to the list · `Ctrl+W` close · `Alt+N` / `Alt+P` next/previous change (across files and repos) · `Alt+S` / `Alt+U` / `Alt+R` stage / unstage / revert change · `Alt+C` fold unchanged · `Alt+D` inline diff · `Alt+X` patch view · `Ctrl+Z` / `Ctrl+Y` undo/redo · `Ctrl+C` `X` `V` · `Ctrl+A` · `Ctrl+D` duplicate line · `Ctrl+K` cut line · `Alt+↑↓` move lines · `Ctrl+F` / `F3` find · `Ctrl+G` go to line · `Ctrl+O` external editor · `F9` menu · `Alt+1`–`5` panes · read-only views: `j`/`k`, `g`/`G`, `/`, `e` edit working copy |
| Output | `O` show/hide · `j`/`k` scroll · drag to select, double-click a command · `y` / `Ctrl+c` copy · `m` menu · `G` follow · `v` background commands · `x` clear · `c` back to Changes |
| Pane mode (`Ctrl+p`) | `1`–`4` show/hide pane · `b` Changes beside/below the graph · `s` side bar · `z` zoom · `r` reset layout · `Esc` done |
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

Code colors come from the theme too. Every built-in theme carries its editor palette,
and a custom theme can set any of these in a `[syntax]` table. Missing ones are derived
from the theme colors:

```toml
[syntax]
comment = "#6a9955"
keyword = "#569cd6"      # also: control, string, escape, regex, number, constant,
function = "#dcdcaa"     # function, type, variable, property, parameter, operator,
type = "#4ec9b0"         # punctuation, macro, attribute, tag, heading, link,
string = "#ce9178"       # inserted, deleted, plain
```

```sh
anygit theme-install themes/synthwave-night.toml   # copy into ~/.config/anygit/themes
anygit theme-export gruvbox-dark > mine.toml       # start from an existing theme
anygit themes                                      # list
```

Config keys in `~/.config/anygit/config.toml`: `theme`, `icons` (`seti`, `material`,
`codicons`, `dots`, `none`), `file_view` (`tree` or `list`), `compact_graph`,
`graph_columns` (widths of graph, date, author and commit columns; 0 means auto for the
graph and hidden for the others), `[layout]` (`hidden` panes, `changes = "below"` or
`"beside"`, and pane sizes), `editor` (external editor command) and
`check_updates` (`false` turns off the daily update check). `--icons NAME` / `--no-icons` override the icon set.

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
| `src/editor.rs` | File view: any version of a file (working tree, index, commit) diffed live against another; inline deleted rows, folding, gutter marks, per-change revert/stage/unstage text, editing, undo, find |
| `src/syntax.rs` | Language detection and highlighting (syntect with bat's grammars); TextMate scopes are mapped to theme token colors |
| `src/update.rs` | Release check and self-update (curl/wget, sha256sum, tar) |
| `install.sh` | `curl \| sh` installer; release binaries are built by `.github/workflows/release.yml` on `v*` tags |
| `scripts/` | `demo-workspace.sh` (sample repositories), `screenshot.sh` + `ansi2png` (the README images) |

anygit calls the `git` CLI instead of libgit2, so hooks, credential helpers, signing,
`includeIf` and the rest of your git config behave exactly as in your shell.
