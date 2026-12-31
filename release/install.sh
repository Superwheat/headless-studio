#!/bin/sh
# Installs Headless Studio on Linux (x86-64) or a Mac with Apple silicon, for this user only:
#   curl -fsSL https://github.com/Superwheat/headless-studio/releases/latest/download/install.sh | sh
# It needs no administrator. Afterwards Headless Studio keeps itself up to date.
set -eu
from=${HEADLESS_STUDIO_FROM:-https://github.com/Superwheat/headless-studio/releases/latest/download}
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
    stop "Headless Studio is at work. Close its places, then run this again."
}

# After a hard stop, reclaim only folders marked by an installer that has gone.
recover() {
  for owner in "$to".??????/.install-*; do
    new=${owner%/*} pid=${owner##*/.install-}
    [ ! -L "$new" ] && [ -f "$owner" ] && [ ! -L "$owner" ] || continue
    case $pid in ''|*[!0-9]*) continue;; esac
    kill -0 "$pid" 2>/dev/null && continue
    if [ -e "$new/previous" ] || [ -L "$new/previous" ]; then
      [ ! -e "$to" ] || [ -f "$to/renium-headless" ] || stop "The previous installation is in $new/previous."
      (lock; cleanup)
    else
      cleanup
    fi
  done
}

replace() {
  lock
  if [ -e "$to" ]; then
    [ -f "$to/renium-headless" ] || stop "Move $to aside before installing."
    mv "$to" "$new/previous"
  fi
  mv -T "$kit" "$to"
  exec 6>&- 9>&- 8>&-
}

main() {
  case $(uname -s)-$(uname -m) in
    Linux-x86_64) file=headless-studio-linux-x64.tar.gz to=${XDG_DATA_HOME:-$HOME/.local/share}/headless-studio;;
    Darwin-arm64) file=headless-studio-macos-arm64.tar.gz to=$HOME/.headless-studio;;
    Darwin-*) stop "Headless Studio needs a Mac with Apple silicon.";;
    *) stop "Headless Studio runs on x86-64 Linux, on Macs with Apple silicon and on 64-bit Windows, not on $(uname -s) $(uname -m).";;
  esac
  command -v curl > /dev/null || stop "This needs curl, which is not installed here."
  [ "$(uname -s)" = Darwin ] || command -v flock > /dev/null || stop "Headless Studio needs flock (util-linux)."
  bin=$HOME/.local/bin
  [ ! -e "$bin/renium-headless" ] || [ -L "$bin/renium-headless" ] || stop "Move $bin/renium-headless aside before installing."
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
  kit=$new/files/headless-studio
  launcher=$kit/renium-headless
  [ -f "$launcher" ] && [ -s "$launcher" ] && [ -x "$launcher" ] || stop "$file has no executable launcher."

  if [ "$(uname -s)" = Darwin ]; then
    n=$(cat "$kit/build.txt")
    "$launcher" --install
  else
    for part in app/build.txt app/renium-headless.exe app/renium_backend.dll lib/renium-prep lib/renium-setup package.txt; do
      [ -f "$kit/$part" ] && [ -s "$kit/$part" ] || stop "$file is missing $part."
    done
    n=$(cat "$kit/app/build.txt")
    replace
  fi

  ln -sfn "$to/renium-headless" "$bin/renium-headless"
  if [ "$n" -ge 1000000 ]; then n=$((n / 1000000)).$((n / 1000 % 1000)).$((n % 1000)); fi
  echo "Installed Headless Studio $n in $to"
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
