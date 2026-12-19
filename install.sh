#!/bin/sh
# revisor installer.
#
#   curl -fsSL https://raw.githubusercontent.com/r-dimajo/revisor/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/r-dimajo/revisor/main/install.sh | sh -s -- --dir /usr/local/bin
#
# Options (or environment variables):
#   --version vX.Y.Z   REVISOR_VERSION       release tag to install (default: latest)
#   --dir DIR          REVISOR_INSTALL_DIR   install directory (default: ~/.local/bin)
#   --help
#
# The whole script lives in main(), called on the last line, so a truncated
# download never runs half an installer.

set -u

REPO="r-dimajo/revisor"

if [ -t 2 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != "dumb" ]; then
    C_B="$(printf '\033[1m')"; C_R="$(printf '\033[31m')"; C_G="$(printf '\033[32m')"
    C_Y="$(printf '\033[33m')"; C_C="$(printf '\033[36m')"; C_0="$(printf '\033[0m')"
else
    C_B=""; C_R=""; C_G=""; C_Y=""; C_C=""; C_0=""
fi

info() { printf '%s==>%s %s\n' "$C_C$C_B" "$C_0" "$*" >&2; }
ok()   { printf '%s ok%s %s\n' "$C_G$C_B" "$C_0" "$*" >&2; }
warn() { printf '%swarn%s %s\n' "$C_Y$C_B" "$C_0" "$*" >&2; }
die()  { printf '%serror%s %s\n' "$C_R$C_B" "$C_0" "$*" >&2; exit 1; }
has()  { command -v "$1" >/dev/null 2>&1; }

usage() {
    cat <<EOF
Install revisor, a terminal Git client for multi-repo workspaces.

Usage: install.sh [--version vX.Y.Z] [--dir DIR]

  --version TAG   release to install (default: latest; env REVISOR_VERSION)
  --dir DIR       where to put the binary (default: ~/.local/bin; env REVISOR_INSTALL_DIR)
  -h, --help      show this help

Piped usage:  curl -fsSL https://raw.githubusercontent.com/$REPO/main/install.sh | sh -s -- --dir DIR
EOF
}

# fetch URL DEST: download to a file ("-" for stdout).
fetch() {
    if has curl; then
        if [ "$2" = "-" ]; then curl -fsSL --retry 2 "$1"; else curl -fsSL --retry 2 -o "$2" "$1"; fi
    elif has wget; then
        wget -q -O "$2" "$1"
    else
        die "neither curl nor wget is installed"
    fi
}

detect_target() {
    os="$(uname -s)"; arch="$(uname -m)"
    case "$arch" in
        x86_64 | amd64) arch="x86_64" ;;
        aarch64 | arm64) arch="aarch64" ;;
        *) echo ""; return ;;
    esac
    case "$os" in
        Linux) echo "$arch-unknown-linux-musl" ;;
        Darwin)
            # A shell running under Rosetta reports x86_64 on Apple silicon.
            if [ "$arch" = "x86_64" ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = "1" ]; then arch="aarch64"; fi
            echo "$arch-apple-darwin" ;;
        *) echo "" ;;
    esac
}

latest_tag() {
    # The releases/latest page redirects to .../releases/tag/<tag>; no API rate limit.
    tag=""
    if has curl; then
        tag="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest" 2>/dev/null | sed -n 's#.*/releases/tag/##p')"
    fi
    if [ -z "$tag" ]; then
        tag="$(fetch "https://api.github.com/repos/$REPO/releases/latest" - 2>/dev/null |
            sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
    fi
    echo "$tag"
}

sha256_of() {
    if has sha256sum; then sha256sum "$1" | cut -d' ' -f1
    elif has shasum; then shasum -a 256 "$1" | cut -d' ' -f1
    else echo ""; fi
}

cargo_fallback() {
    if has cargo; then
        warn "$1; building from source with cargo instead (this takes a few minutes)"
        # cargo installs into its own bin dir (~/.cargo/bin), which rustup puts on PATH.
        set -- install --locked --git "https://github.com/$REPO"
        if [ -n "$VERSION" ]; then set -- "$@" --tag "$VERSION"; fi
        cargo "$@" revisor || die "cargo install failed"
        finish "${CARGO_HOME:-$HOME/.cargo}/bin/revisor"
        exit 0
    fi
    die "$1, and cargo is not available to build from source.
      Install Rust (https://rustup.rs) and run:  cargo install --locked --git https://github.com/$REPO"
}

path_hint() {
    dir="$1"
    case ":${PATH:-}:" in *":$dir:"*) return ;; esac
    warn "$dir is not on your PATH. Add it with:"
    case "$(basename "${SHELL:-sh}")" in
        fish) printf '    fish_add_path %s\n' "$dir" >&2 ;;
        zsh)  printf "    echo 'export PATH=\"%s:\$PATH\"' >> ~/.zshrc && source ~/.zshrc\n" "$dir" >&2 ;;
        bash) printf "    echo 'export PATH=\"%s:\$PATH\"' >> ~/.bashrc && source ~/.bashrc\n" "$dir" >&2 ;;
        *)    printf "    echo 'export PATH=\"%s:\$PATH\"' >> ~/.profile && . ~/.profile\n" "$dir" >&2 ;;
    esac
}

finish() {
    bin="$1"
    v="$("$bin" --version 2>/dev/null | head -n 1)"
    ok "installed ${C_B}${v:-revisor}${C_0} to $bin"
    path_hint "$(dirname "$bin")"
    has git || warn "git was not found on PATH; revisor needs git to work"
    info "run ${C_B}revisor${C_0} inside a folder containing git repositories"
}

main() {
    VERSION="${REVISOR_VERSION:-}"
    INSTALL_DIR="${REVISOR_INSTALL_DIR:-$HOME/.local/bin}"
    while [ $# -gt 0 ]; do
        case "$1" in
            --version) [ $# -ge 2 ] || die "--version needs a value"; VERSION="$2"; shift 2 ;;
            --version=*) VERSION="${1#*=}"; shift ;;
            --dir) [ $# -ge 2 ] || die "--dir needs a value"; INSTALL_DIR="$2"; shift 2 ;;
            --dir=*) INSTALL_DIR="${1#*=}"; shift ;;
            -h | --help) usage; exit 0 ;;
            *) usage >&2; die "unknown option: $1" ;;
        esac
    done
    case "$VERSION" in "" | v*) ;; *) VERSION="v$VERSION" ;; esac
    case "$INSTALL_DIR" in "~"/*) INSTALL_DIR="$HOME/${INSTALL_DIR#"~/"}" ;; esac

    target="$(detect_target)"
    [ -n "$target" ] || cargo_fallback "no prebuilt binary for $(uname -s)/$(uname -m)"
    info "platform: $target"

    if [ -z "$VERSION" ]; then
        VERSION="$(latest_tag)"
        [ -n "$VERSION" ] || cargo_fallback "could not determine the latest release"
    fi
    info "version: $VERSION"

    base="${REVISOR_DOWNLOAD_BASE:-https://github.com/$REPO/releases/download}"
    asset="revisor-$target.tar.gz"
    tmp="$(mktemp -d 2>/dev/null || mktemp -d -t revisor)" || die "cannot create a temp dir"
    trap 'rm -rf "$tmp"' EXIT
    trap 'rm -rf "$tmp"; exit 130' INT TERM

    info "downloading $asset"
    if ! fetch "$base/$VERSION/$asset" "$tmp/$asset" 2>/dev/null; then
        cargo_fallback "download of $base/$VERSION/$asset failed"
    fi
    if fetch "$base/$VERSION/$asset.sha256" "$tmp/$asset.sha256" 2>/dev/null; then
        want="$(cut -d' ' -f1 <"$tmp/$asset.sha256" | tr -d '\r\n')"
        got="$(sha256_of "$tmp/$asset")"
        if [ -z "$got" ]; then
            warn "no sha256sum/shasum found; skipping checksum verification"
        elif [ "$want" != "$got" ]; then
            die "checksum mismatch for $asset (expected $want, got $got)"
        else
            ok "checksum verified"
        fi
    else
        die "could not download $asset.sha256; refusing to install an unverified binary"
    fi

    tar -xzf "$tmp/$asset" -C "$tmp" || die "could not extract $asset"
    src=""
    for f in "$tmp/revisor" "$tmp"/*/revisor; do
        if [ -f "$f" ]; then src="$f"; break; fi
    done
    [ -n "$src" ] || die "archive does not contain an revisor binary"

    mkdir -p "$INSTALL_DIR" 2>/dev/null || die "cannot create $INSTALL_DIR (try --dir or run with sudo)"
    staged="$INSTALL_DIR/.revisor.tmp.$$"
    if ! cp "$src" "$staged" 2>/dev/null; then
        die "cannot write to $INSTALL_DIR (permission denied?). Use --dir DIR or: curl -fsSL ... | sudo sh -s -- --dir /usr/local/bin"
    fi
    if ! { chmod 755 "$staged" && mv -f "$staged" "$INSTALL_DIR/revisor"; }; then
        rm -f "$staged"
        die "could not move the binary into $INSTALL_DIR"
    fi
    finish "$INSTALL_DIR/revisor"
}

main "$@"
