# revisor

**One terminal workspace to review everything: your agent's changes and your team's pull requests, across all your repositories.**

![revisor: repositories, files, a terminal and a diff side by side; a change marked reviewed, a search, a pull request thread answered and resolved under its line, then a new theme from Settings](docs/demo.gif)

Agents write code faster than we can read it. **The hard part is no longer writing, it is
checking: what changed, where, and is it right.** IDEs are built for typing code, and git
TUIs show one repository at a time.

**revisor is built for the review.** Your agent runs in one pane, its changes show up in the
others, and you go through them file by file until everything is checked.

**It is not an IDE and does not want to be one.** It is not an editor either: you can fix a
line where you read it, but for real editing you keep your own editor.

## What it does

- **Every repository at once.** Open a folder or a `.code-workspace`: all the git
  repositories in it, plus the files beside them.
- **Review mode.** Changes inline, a *reviewed* checkbox per file, jump to the next
  unreviewed change, stage or revert a single hunk, commit and push.
- **Your agent, beside the review.** Claude Code, Codex, OpenCode, Antigravity or any
  CLI. Files it touches are marked, `Ctrl+click` opens its `file:line` links, and
  `Alt+A` sends it a comment on the lines you selected.
- **Pull and merge requests.** GitHub and GitLab, also multiple gitlab instances side by side.
  Each thread sits under its line in the diff: read it, reply,
  resolve, or start one on the lines you selected. Approve or request changes.
- **The rest you need around it.** Git Graph, file tree, search, terminals, a layout
  you arrange by dragging, 23 themes. Settings (`,` or ⚙ in the status bar) has them
  all, with a live preview, next to icons, agent and editor.

## Lightweight

One static binary of about 4 MB, a few MB of memory, no runtime. It runs over SSH, in
WSL, in containers and on small boards. A lite build (about 1.8 MB) is there for the
smallest machines.

## Install

Linux, WSL, macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/r-dimajo/revisor/main/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/r-dimajo/revisor/main/install.ps1 | iex
```

Then run `revisor` in the folder that holds your repositories. It needs `git`. `F1`
lists the keys. Everything else is in the [guide](docs/guide.md).

For pull and merge requests, log in once with the official CLI: `gh auth login` for
GitHub, `glab auth login --hostname <host>` for each GitLab instance (or use a token).
The guide covers [setup, company instances and several GitLabs at once](docs/guide.md#pull-and-merge-requests).

With Rust: `cargo install --locked --git https://github.com/r-dimajo/revisor`.

## License

MIT or Apache-2.0, at your option ([MIT](LICENSE-MIT), [Apache](LICENSE-APACHE)).
Third-party notices are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Claude Code,
Codex, Antigravity and OpenCode are trademarks of their owners; revisor is not
affiliated with them.
