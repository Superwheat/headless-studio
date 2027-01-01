#!/bin/sh
# Installs Rodium on Linux (x86-64) or a Mac with Apple silicon, for this user only:
#   curl -fsSL https://github.com/Superwheat/rodium/releases/latest/download/install.sh | sh
# It needs no administrator. Afterwards Rodium keeps itself up to date.
set -eu
from=${RODIUM_FROM:-${HEADLESS_STUDIO_FROM:-https://github.com/Superwheat/rodium/releases/latest/download}}
stop() { printf '%s\n' "$@" >&2; exit 1; }

# Resume a cut-off download. If the server ignores ranges, start over.
get() {
  tries=5
  until curl -fL --retry 5 --connect-timeout 15 -C - "$1" -o "$2" "$from/$3"; do
    e=$? tries=$((tries - 1))
    [ "$e" != 22 ] && [ "$tries" -gt 0 ] || exit "$e"
    [ "$e" != 33 ] || rm -f "$2"
    sleep 2
  done
}

cleanup() {
  # A failed or interrupted second rename must leave the previous copy usable.
  if { [ -e "$new/previous" ] || [ -L "$new/previous" ]; } && [ ! -e "$to" ]; then
    mv "$new/previous" "$to" || stop "The previous installation is in $new/previous."
  fi
  rm -rf "$new"
}

# Take the launcher's locks in its order, only for the switch. Wine can take
# a few seconds to finish after the last place closes.
lock() {
  state=${XDG_DATA_HOME:-$HOME/.local/share}/renium-studio
  mkdir -p -m 700 "$state"
  exec 6>"$state/update.lock" 9>"$state/setup.lock" 8>"$state/run.lock"
  flock -w 20 6 && flock -w 20 9 && flock -w 20 8 ||
    stop "Rodium is at work. Close its places, then run this again."
}

# After a hard stop, reclaim only folders marked by an installer that has gone.
recover() {
  for owner in "$to".??????/.install-*; do
    new=${owner%/*} pid=${owner##*/.install-}
    [ ! -L "$new" ] && [ -f "$owner" ] && [ ! -L "$owner" ] || continue
    case $pid in ''|*[!0-9]*) continue;; esac
    kill -0 "$pid" 2>/dev/null && continue
    if [ -e "$new/previous" ] || [ -L "$new/previous" ]; then
      [ ! -e "$to" ] || [ -f "$to/rodium" ] || [ -f "$to/renium-headless" ] || stop "The previous installation is in $new/previous."
      (lock; cleanup)
    else
      cleanup
    fi
  done
}

replace() {
  lock
  if [ -e "$to" ]; then
    [ -f "$to/rodium" ] || [ -f "$to/renium-headless" ] || stop "Move $to aside before installing."
    mv "$to" "$new/previous"
  fi
  mv -T "$kit" "$to"
  exec 6>&- 9>&- 8>&-
}

main() {
  case $(uname -s)-$(uname -m) in
    Linux-x86_64) file=rodium-linux-x64.tar.gz to=${XDG_DATA_HOME:-$HOME/.local/share}/rodium;;
    Darwin-arm64) file=rodium-macos-arm64.tar.gz to=$HOME/.rodium;;
    Darwin-*) stop "Rodium needs a Mac with Apple silicon.";;
    *) stop "Rodium runs on x86-64 Linux, on Macs with Apple silicon and on 64-bit Windows, not on $(uname -s) $(uname -m).";;
  esac
  command -v curl > /dev/null || stop "This needs curl, which is not installed here."
  [ "$(uname -s)" = Darwin ] || command -v flock > /dev/null || stop "Rodium needs flock (util-linux)."
  # Keep a previous installation in place. Both paths will lead to the same files.
  program=$to
  if [ "$(uname -s)" = Darwin ]; then
    alias=$HOME/.headless-studio
  else
    alias=${to%/*}/headless-studio
    if [ ! -L "$alias" ] && [ -f "$alias/renium-headless" ] && { [ ! -e "$to" ] || [ "$alias" -ef "$to" ]; }; then
      to=$alias alias=$program
    fi
  fi
  bin=$HOME/.local/bin
  [ ! -e "$bin/rodium" ] || [ -L "$bin/rodium" ] || stop "Move $bin/rodium aside before installing."
  mkdir -p "$bin" "$(dirname "$to")"
  recover
  new=$(mktemp -d "$to.XXXXXX"); trap cleanup EXIT; trap 'exit 1' HUP INT TERM
  : > "$new/.install-$$"

  echo "Downloading $file"
  if [ -t 2 ]; then bar=--progress-bar; else bar=-sS; fi
  get "$bar" "$new/$file" "$file"
  get -sS "$new/SHA256SUMS" SHA256SUMS
  want=$(awk -v file="$file" 'NF == 2 && ($2 == file || $2 == "*" file) {print $1}' "$new/SHA256SUMS")
  if command -v sha256sum > /dev/null; then have=$(sha256sum "$new/$file"); else have=$(shasum -a 256 "$new/$file"); fi
  [ -n "$want" ] && [ "${have%% *}" = "$want" ] || stop "$file arrived damaged. Please run this again."
  mkdir "$new/files"
  tar -xzf "$new/$file" -C "$new/files"
  kit=$new/files/rodium
  launcher=$kit/rodium
  [ -f "$launcher" ] && [ -s "$launcher" ] && [ -x "$launcher" ] || stop "$file has no executable launcher."

  if [ "$(uname -s)" = Darwin ]; then
    n=$(cat "$kit/build.txt")
    "$launcher" --install
  else
    for part in app/build.txt app/renium-headless.exe app/renium_backend.dll lib/renium-prep lib/renium-setup package.txt; do
      [ -f "$kit/$part" ] && [ -s "$kit/$part" ] || stop "$file is missing $part."
    done
    n=$(cat "$kit/app/build.txt")
    ln -s rodium "$kit/renium-headless"
    replace
  fi

  # rbx 0.8.1 looks in the original folder, even when the command is on PATH.
  [ -e "$alias" ] || [ -L "$alias" ] || ln -s "$to" "$alias"
  [ -e "$bin/renium-headless" ] || [ -L "$bin/renium-headless" ] || ln -s rodium "$bin/renium-headless"
  ln -sfn "$program/rodium" "$bin/rodium"
  if [ "$n" -ge 1000000 ]; then n=$((n / 1000000)).$((n / 1000 % 1000)).$((n % 1000)); fi
  echo "Installed Rodium $n in $program"
  case :$PATH: in *:"$bin":*) ;; *)
    case ${SHELL:-} in */zsh) rc=${ZDOTDIR:-$HOME}/.zshrc;; */bash) rc=$HOME/.bashrc;; *) rc=$HOME/.profile;; esac
    line='export PATH="$HOME/.local/bin:$PATH"'
    grep -qsxF "$line" "$rc" || printf '\n%s\n' "$line" >> "$rc"
    echo "$rc now has $bin on the PATH. In terminals that are already open, enter: $line";;
  esac
  echo
  echo "Sign in to Roblox once:  rodium --sign-in"
  echo "See whether it works:    rodium --try"
}

# Read to its end before anything happens, also when the download of this script is cut off.
main
