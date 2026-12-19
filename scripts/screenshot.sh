#!/usr/bin/env bash
# Regenerate the README screenshots (docs/*.png) from the demo workspace.
# Needs tmux and the DejaVu fonts (fonts-dejavu-core; or set ANSI2PNG_FONTS).
#
#   scripts/screenshot.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)
SOCK=revisor-shots-$$
trap 'tmux -L $SOCK kill-server 2>/dev/null || true; rm -rf "$WORK"' EXIT

cargo build --release --quiet --manifest-path "$ROOT/Cargo.toml"
cargo build --release --quiet --manifest-path "$ROOT/scripts/ansi2png/Cargo.toml"
target_dir() { cargo metadata --format-version 1 --no-deps --manifest-path "$1" | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p'; }
REVISOR="$(target_dir "$ROOT/Cargo.toml")/release/revisor"
ANSI2PNG="$(target_dir "$ROOT/scripts/ansi2png/Cargo.toml")/release/ansi2png"

"$ROOT/scripts/demo-workspace.sh" "$WORK/work" >/dev/null

# shot NAME COLS ROWS THEME KEYS... (tmux key names; "type:text" types text, "_" is a space)
shot() {
  local name=$1 cols=$2 rows=$3 theme=$4
  shift 4
  rm -rf "$WORK/work" && "$ROOT/scripts/demo-workspace.sh" "$WORK/work" >/dev/null
  tmux -L $SOCK -f /dev/null new-session -d -s shot -x "$cols" -y "$rows" \
    -e COLORTERM=truecolor -e XDG_CONFIG_HOME="$WORK/config" -e REVISOR_NO_UPDATE_CHECK=1 \
    "cd '$WORK/work' && '$REVISOR' --icons dots --theme $theme"
  sleep 2.5
  for k in "$@"; do
    case $k in
      type:*) t=${k#type:}; tmux -L $SOCK send-keys -t shot -l "${t//_/ }" ;;
      *) tmux -L $SOCK send-keys -t shot "$k" ;;
    esac
    sleep 0.4
  done
  sleep 1.5
  tmux -L $SOCK capture-pane -t shot -e -p >"$WORK/$name.ans"
  tmux -L $SOCK kill-server
  "$ANSI2PNG" "$WORK/$name.ans" "$ROOT/docs/$name.png" "$cols" "$rows" 18 "revisor — ~/work"
  echo "docs/$name.png"
}

mkdir -p "$ROOT/docs"
# Overview: four repositories, the graph, and a changed file in the file view.
shot screenshot 150 42 dark-modern 2 j j j j r j 3
# Reviewing an AI change in the file view (inline diff, folded regions, Stage/Revert).
shot editor 150 42 tokyo-night 2 j j j j j Enter
