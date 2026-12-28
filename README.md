# revisor

**From prompt to merge request, in one terminal, across all your repositories.**

![revisor: an agent asked for a change in the Workspace tab, its diff staged and committed in the Changes tab, a pull request thread answered under its line in the Reviews tab, then a new theme from Settings](docs/demo.gif)

With coding agents you no longer need an IDE with a thousand features: the agent writes
the code. What you need is everything around it. **Telling it what to do, checking what
it did, fixing a line, committing, and getting the change reviewed.** IDEs are built for
typing code, and git tools show one repository at a time.

**revisor is that whole loop in one place.** Your agent runs in one view, its changes
land in the others, you review them file by file, commit and push, then answer the
review on the pull request. One small binary, every repository of your workspace.

## What it does

- **Agents.** Claude Code, Codex, OpenCode, Antigravity or any CLI, started in your
  workspace. Files it touches are marked, `Ctrl+click` opens its `file:line` links,
  `Alt+A` sends it a comment on the lines you selected. Through MCP it opens the diffs
  it wants you to check, and ✦ Generate has it write the commit message.
- **Repositories, Source Control and Git Graph.** Every git repository in the folder
  (or `.code-workspace`) in one list. Pick one and its changes and history follow:
  stage, commit, push, switch branches, see every branch in the graph.
- **Editor.** Changes inline with syntax highlighting, a *reviewed* checkbox per file,
  jump to the next unreviewed change, stage or revert a single hunk, fix what you read.
- **Pull Requests.** GitHub and GitLab, several GitLab instances side by side. Each
  thread sits under its line in the diff: read it, reply, resolve, or start one on the
  lines you selected. Approve or request changes.
- **Files, Search and Terminal.** The whole workspace: the repositories and the files
  beside them, `git grep` across all of it, as many shells as you like.
- **Tabs, your layout.** Three tabs to start: Workspace, Changes and Reviews, each with
  only what it needs and `Alt+1`–`3` away. Add tabs and views, drag views anywhere,
  stack, fold or close them; the focused view shows its keys on its border. 23 themes,
  file icons and the rest in Settings (`,` or ⚙ on the tab bar).

## Lightweight

One static binary of about 4 MB, a few MB of memory, no runtime. It runs over SSH, in
WSL, in containers and on small boards. A lite build (about 1.8 MB) is there for the
smallest machines.

## Install

Linux, WSL, macOS (built from source there, which needs [Rust](https://rustup.rs)):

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
