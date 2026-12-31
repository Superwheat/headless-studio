#!/bin/sh
# Installs Headless Studio on Linux (x86-64) or a Mac with Apple silicon, for this user only:
#   curl -fsSL https://github.com/Superwheat/headless-studio/releases/latest/download/install.sh | sh
# It needs no administrator. Afterwards Headless Studio keeps itself up to date.
set -eu
from=${HEADLESS_STUDIO_FROM:-https://github.com/Superwheat/headless-studio/releases/latest/download}
stop() { printf '%s\n' "$@" >&2; exit 1; }

# Goes on where a lost connection ended the load. 22 is the server's own no.
get() {
  tries=5
  until curl -fL --retry 5 --connect-timeout 15 -C - "$@"; do
    e=$? tries=$((tries - 1)); [ $e != 22 ] && [ $tries -gt 0 ] || exit $e; sleep 2
  done
}

# Its Wine needs some seconds to end after the last place was closed.
rest() {
  lock=${XDG_DATA_HOME:-$HOME/.local/share}/renium-studio/run.lock
  [ ! -e "$to" ] || [ ! -e "$lock" ] || flock -w 20 "$lock" true || stop "Headless Studio is at work. Close its places, then run this again."
}

main() {
  case $(uname -s)-$(uname -m) in
    Linux-x86_64) file=headless-studio-linux-x64.tar.gz to=${XDG_DATA_HOME:-$HOME/.local/share}/headless-studio;;
    Darwin-arm64) file=headless-studio-macos-arm64.tar.gz to=$HOME/.headless-studio;;
    Darwin-*) stop "Headless Studio needs a Mac with Apple silicon.";;
    *) stop "Headless Studio runs on x86-64 Linux, on Macs with Apple silicon and on 64-bit Windows, not on $(uname -s) $(uname -m).";;
  esac
  command -v curl > /dev/null || stop "This needs curl, which is not installed here."
  [ "$(uname -s)" = Darwin ] || rest
  mkdir -p "$(dirname "$to")"
  new=$(mktemp -d "$to.XXXXXX"); trap 'rm -rf "$new"' EXIT; trap 'exit 1' HUP INT TERM

  echo "Downloading $file"
  if [ -t 2 ]; then bar=--progress-bar; else bar=-sS; fi
  get $bar -o "$new/$file" "$from/$file"
  get -sS -o "$new/SHA256SUMS" "$from/SHA256SUMS"
  want=$(sed -n "s/^\([0-9a-f]\{64\}\) [ *]$file\$/\1/p" "$new/SHA256SUMS")
  if command -v sha256sum > /dev/null; then have=$(sha256sum "$new/$file"); else have=$(shasum -a 256 "$new/$file"); fi
  [ -n "$want" ] && [ "${have%% *}" = "$want" ] || stop "$file arrived damaged. Please run this again."
  tar -xzf "$new/$file" -C "$new"

  if [ "$(uname -s)" = Darwin ]; then
    "$new/headless-studio/renium-headless" --install
  else
    rest
    rm -rf "$to.old"; [ ! -e "$to" ] || mv "$to" "$to.old"
    mv "$new/headless-studio" "$to"; rm -rf "$to.old"
  fi

  bin=$HOME/.local/bin; mkdir -p "$bin"; rm -f "$bin/renium-headless"; ln -s "$to/renium-headless" "$bin/renium-headless"
  echo "Installed Headless Studio in $to"
  case :$PATH: in *:"$bin":*) ;; *)
    case ${SHELL:-} in */zsh) rc=${ZDOTDIR:-$HOME}/.zshrc;; */bash) rc=$HOME/.bashrc;; *) rc=$HOME/.profile;; esac
    line='export PATH="$HOME/.local/bin:$PATH"'
    grep -qsxF "$line" "$rc" || printf '\n%s\n' "$line" >> "$rc"
    echo "$rc now has $bin on the PATH. In terminals that are already open, enter: $line";;
  esac
  echo
  echo "Sign in to Roblox once:  renium-headless --sign-in"
  echo "See whether it works:    renium-headless --try"
}

# Read to its end before anything happens, also when the download of this script is cut off.
main
