#!/usr/bin/env bash
# Starts Rodium on Linux. Options, stdin and stdout are those of app/renium-headless.exe (docs/HEADLESS.md).
# The first start fetches Roblox Studio from Roblox and prepares it on this machine; later starts open at once.
# Newer builds that it fetches of itself lie in $B, each whole, as $B/N; whichever is started gives way to the newest. docs/updates.md
set -o pipefail; SELF=$(readlink -f "$0"); H=${SELF%/*} DATA=${XDG_DATA_HOME:-$HOME/.local/share}; D=$DATA/renium-studio SETUP=$H/lib/renium-setup
# Wine can start this script but refuses the statically linked renium-setup.
if [ "$1" = --players ]; then shift; exec "$SETUP" players "$@"; fi
# Roblox's sign-in page in the person's browser, for renium-headless.exe, which was started without a display, and the link it ends with. Ctrl+C is not for what opens there.
case $1 in
  --browse) DISPLAY=$RENIUM_DISPLAY WAYLAND_DISPLAY=$RENIUM_WAYLAND_DISPLAY exec setsid "$SETUP" browse "$2" "$SELF" "$RENIUM_DRIVER";;
  roblox-studio-auth:*) exec "$SETUP" link "$1";;
esac
export RENIUM_DISPLAY=${DISPLAY:-$RENIUM_DISPLAY} RENIUM_WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-$RENIUM_WAYLAND_DISPLAY}; unset DISPLAY WAYLAND_DISPLAY
# Bound setup, including a lock held by another stalled start.
# An open headless session has its own lifetime.
LIMIT="timeout -k 10 1h"
# flock has its own timeout. Avoid starting another process while other sessions wait.
setup_lock() { flock -w3600 "$@"; }
fetched() { [ "${H%/*}" = "$B" ]; }
works() { [ -e "$1/worked-headless" ]; }
new() { fetched && ! works "$H"; }  # it has not worked yet: the one before waits for it, and goes on when it fails
exec 8>&- 9>&-
# Our Wine takes the person's language from this.
p=${LC_ALL:-${LC_MESSAGES:-$LANG}}; p=${p%%[.@]*}; export RENIUM_LANGUAGE=${RENIUM_LANGUAGE:-${p:-C}}
# On a cold start let the driver answer status while the launcher prepares Studio.
listener= answer=
unset RENIUM_PREPARING
for arg in "$@"; do [ "$arg" != --listen ] || listener=1; done
fail() { [ -z "$answer" ] || { echo "$1" > "$answer.part" && mv "$answer.part" "$answer"; }; printf '%s\n' "$@" >&2; exit 1; }
room() { df -Pk "$D" | { read -r _; read -r _ _ _ free _ && [ "$free" -gt "$1" ]; }; }  # KB
full() { fail "The disk is full. Rodium needs about 3 GB for Roblox Studio in $D. Make room and try again."; }
step() { [ -z "$answer" ] || echo "$1" > "$answer.progress"; echo "$1" >&2; }
trap 'exit 130' PIPE  # so that what the trap for EXIT says still gets out
have() { command -v "$1" > /dev/null; }
mkdir -p "$D" && chmod 700 "$D" || fail "Rodium cannot write to its folder $D."; B=$(readlink -f "$D")/builds-headless; APP=$D/headless; ! fetched || APP=$H/engine
for p in flock timeout grep; do have $p || fail "Rodium needs the program $p, which is not installed here."; done
# Wine opens files by Windows' rules, and keeps its sockets in /tmp whatever TMPDIR says.
for p in "$H" "$D"; do case $p/ in *["\"*:<>?|\\"]*|*[[:cntrl:]]*|*[!/.]./*|*" /"*) fail "Rodium cannot use the folder $p. A name in it has a character Windows does not allow, or ends with a dot or a space.";; esac; done
p=/tmp; [ -d "$p/.wine-$UID" ] || [ -w $p ] || fail "Rodium cannot write to its folder $p."
# Wine's folder has links in it, which exFAT and FAT cannot hold.
[ -e "$D/prefix" ] || { ln -s . "$D/link.$$" 2> /dev/null && rm "$D/link.$$"; } || fail "Rodium cannot use the drive with $D, which is not made for Linux. Set XDG_DATA_HOME to a folder on another drive."
p=$(ulimit -Hn); [ "$p" = unlimited ] || [ "$p" -ge 1024 ] || fail "Rodium needs more open files than the $p this system allows it. Raise the limit (ulimit -n) to 1024 or more."
LOG=$D/last-headless-start.txt; case $1 in --make-ready|--other) LOG=$D/last-update.txt;; esac
# Wine needs a moment to end after the last session has: running -w5 waits that long.
running() { ( flock ${1:--n} 8 ) 8> "$D/run.lock" && return 1 || return 0; }

# Windows starts no program whose path has 260 letters. When the folder's own name takes most of them, it is Wine's drive R:.
LONG=
w() { local p=Z:$1; [ -z "$LONG" ] || case $1 in "$D"/*) p=R:${1#"$D"};; esac; echo "${p//\//\\}"; }
number() { cat "$1/app/build.txt" 2> /dev/null || echo 0; }; builds() { [ -d "$B" ] && [ -e "$H/app/build.txt" ] || return 0; ls "$B" 2> /dev/null | grep -x '[0-9]*' | sort -rn; }
wanted() { ! grep -qs '"updates": *false' "$D"/prefix/drive_c/users/*/AppData/Local/ReniumStudio/settings.json; }
lately() { [ -n "$(find "$1" -mmin -1440 2> /dev/null)" ]; }
# The Wine folder of Renium Studio, which has a window, serves here too.
same_wine() { local p w made; read -r p w < "$1/package.txt" && read -r made < "$D/prefix.made" && { [ "$made" = "$w" ] || [ "$made" = "${w%-engine}" ]; }; } 2> /dev/null
# What a newer build needs: itself, and its copy of Studio when it has the Wine that is there. Prints how much has arrived, then the number.
update() { local n; room 3000000 || return 4
  $LIMIT "$SETUP" update "$D" "$H" "$1" 2>> "$LOG" | tee "$D/update.$$"; n=$(tail -n 1 "$D/update.$$" | grep -x '[0-9]*'); rm -f "$D/update.$$"; [ -n "$n" ] && [ ! -e "$B/$n/ready" ] || return 0
  [ ! -s "$D/studio/current" ] || ! same_wine "$B/$n" || "$B/$n/renium-headless" --make-ready > /dev/null || return 1; : > "$B/$n/ready"; }

# Try a new build in the background, at most once a day. Only one waiter per build.
try() { [ -e "$1/ready" ] && [ ! -e "$1/unfit" ] && ! works "$1" && ! lately "$1/tried" && wanted || return
  if ! same_wine "$1"; then
    # Leave update.lock free for --other while the last session and its Wine services finish.
    exec 6<> "$1/ready"; flock -n 6 || return
    exec 9>&-
    ( flock 8 ) 8> "$D/run.lock" || return
    # A start that got here first keeps its Wine. Otherwise finish the trial before it chooses a build.
    exec 5> "$D/switch.lock"
    flock -n 5 && ! running && [ "$(builds | head -n 1)" = "${1##*/}" ] && wanted || return
  fi
  : > "$1/tried"; exec 9>&-
  if nice -n 15 "$1/renium-headless" --try < /dev/null >&2 5>&- 6>&-; then
    : > "$1/worked-headless"
  elif ! same_wine "$H"; then
    # Put the working Wine back before the next start.
    exec 9> "$D/setup.lock"; setup_lock 9 || return
    wine_folder; finish_wine
  fi
}
if [ "$1" != --other ] && { ! fetched || works "$H"; }; then
  case $1 in --help|-h|--version) ;; *) exec 5<> "$D/switch.lock"; setup_lock -s 5 || exit 1;; esac
  for n in $(builds); do
    b=$B/$n; [ "$n" -ge "$(number "$H")" ] && [ "$b" != "$H" ] && [ -x "$b/renium-headless" ] && [ ! -e "$b/unfit" ] && works "$b" || continue
    same_wine "$b" || ! running || continue
    exec "$b/renium-headless" "$@"
  done
fi

# Give installations on PATH the new command too. The old starter follows future updates.
bin=$HOME/.local/bin
if fetched && [ ! -e "$bin/rodium" ] && [ "$bin/renium-headless" -ef "$DATA/headless-studio/renium-headless" ]; then
  ln -s renium-headless "$bin/rodium" 2>/dev/null || :
fi

case $1 in
  --help|-h) cat "$H/lib/help.txt"; exit;;
  --version)
    n=$(number "$H")
    if [[ $n =~ ^[1-9][0-9]{6,9}$ ]]; then n=$((n / 1000000)).$((n / 1000 % 1000)).$((n % 1000)); fi
    if [ "$n" = 0 ]; then echo "Rodium, compiled from its source"; else echo "Rodium $n"; fi
    exit;;
esac

# Only our own Wine, whatever else is set up on this machine.
for v in "${!WINE@}"; do unset "$v"; done
export WINEPREFIX=$D/prefix WINESERVER=$H/wine/bin/wineserver WINELOADER=$H/wine/bin/wine PATH=$H/wine/bin:$PATH WINEDEBUG=${RENIUM_WINEDEBUG:--all} WINEDLLOVERRIDES="dxgi,d3d11,d3d10core,d3d9,dcomp=n;mscoree,mshtml,winemenubuilder.exe="
export DXVK_LOG_PATH=none DXVK_LOG_LEVEL=${DXVK_LOG_LEVEL:-error}
# Limit worker arenas and keep glibc from raising its mmap threshold as it frees large picture buffers.
export MALLOC_ARENA_MAX=${MALLOC_ARENA_MAX:-4} MALLOC_MMAP_THRESHOLD_=${MALLOC_MMAP_THRESHOLD_:-131072}
# malloc_trim cannot return blocks in the workers' thread caches after Stop.
[[ :$GLIBC_TUNABLES: == *:glibc.malloc.tcache_count=* ]] ||
  export GLIBC_TUNABLES=${GLIBC_TUNABLES:+$GLIBC_TUNABLES:}glibc.malloc.tcache_count=0
# Without a card our own driver draws, not the system's, which may have none or one with errors; unless the person has chosen a driver.
if [ -z "$VK_ICD_FILENAMES$VK_DRIVER_FILES" ]; then
  export RENIUM_LAVAPIPE=$H/lib/lavapipe.json
  # NVIDIA 580 needs Mesa alongside it for VK_EXT_headless_surface. Older loaders ignore VK_ADD_DRIVER_FILES.
  export XDG_CONFIG_DIRS=${XDG_CONFIG_DIRS:-/etc/xdg}:$H/lib
fi
# Without UTF-8 Wine cannot open a folder with a letter beyond English in its name.
[ "$(locale charmap 2> /dev/null)" = UTF-8 ] || { unset LC_ALL; export LC_CTYPE=C.UTF-8; }
# Work without a window: Wine shows none of its own notices, and touches no graphics card.
quietly() { $LIMIT env -u DISPLAY -u WAYLAND_DISPLAY $NICE wine "$@" >> "$LOG" 2>&1 9>&-; }

stopped() { room 300000 || full; fail "Getting Rodium ready stopped unexpectedly." "What happened is written in $LOG"; }
if [ "$1" = --other ]; then
  # The updater takes the setup lock too, through --make-ready. Wait for it before holding up other starts.
  answer=$3
  trap '[ -s "$answer" ] || echo "Getting another Studio ready stopped unexpectedly" > "$answer"' EXIT
  exec 6> "$D/update.lock"; setup_lock 6 || exit 1
fi
: > "$LOG"; exec 9> "$D/setup.lock"
setup_lock 9 || stopped
# Skip the system's Vulkan probe on a NixOS server without a card or a chosen driver.
if [ -d /run/opengl-driver/share/vulkan/icd.d ] &&
   [[ -d /dev/dri || -c /dev/nvidiactl || -n "$VK_DRIVER_FILES$VK_ICD_FILENAMES$VK_ADD_DRIVER_FILES" ]]; then
  # NixOS keeps the loader among the drivers' dependencies. Ask Nix only when the driver set changes.
  if ! read -r drivers loader 2> /dev/null < "$D/nix-vulkan" || [ ! "$drivers" -ef /run/opengl-driver ] || [ ! -r "$loader/libvulkan.so.1" ]; then
    drivers=$(readlink -f /run/opengl-driver) loader=
    for p in "$drivers" /run/current-system/sw $(nix-store -qR "$drivers" 2> /dev/null | grep -F -- -vulkan-loader-); do
      [ -r "$p/lib/libvulkan.so.1" ] || continue
      loader=$p/lib
      echo "$drivers $loader" > "$D/nix-vulkan"
      break
    done
  fi
  [ -z "$loader" ] || export LD_LIBRARY_PATH=${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}$loader
fi
# Before half a gigabyte is loaded for a system it cannot run on
same_wine "$H" || wine --version > /dev/null 2>> "$LOG" || {
  if [ $? = 127 ] && grep -qsx 'ID=nixos' /etc/os-release; then
    p="nix-ld (programs.nix-ld.enable = true)"
    fail "Rodium needs the program $p, which is not installed here."
  fi
  fail "Rodium cannot run on this Linux. It needs glibc 2.31 or newer, as in Ubuntu 20.04 and Debian 11." "What happened is written in $LOG"
}
read -r P W < "$H/package.txt"
# Two unpacked releases can run together. Neither may replace the other's prepared Studio.
if [ "$APP" = "$D/headless" ]; then
  [[ $P =~ ^[0-9a-f]{16}$ ]] || fail "Getting Rodium ready stopped unexpectedly." "$H/package.txt"
  APP=$APP/$P
fi

# exit code of the fetching: 3 no connection, 4 disk full. It ends by itself when nothing arrives for ten minutes, and a slow connection takes hours.
# fetch FILE [OPTION...]: a Studio, whose folder and number then stand in studio/FILE: Roblox's newest, or with --proven the one this build was proven with
fetch() { local to=$1; shift; timeout -k 10 1d "$SETUP" fetch "$D/studio" "$@" 2>> "$LOG" | tee "$D/fetch.$to" | while read -r a b c; do case $a in version-*|"") continue;; esac; [ -n "$SHOW" ] || [ -z "$answer" ] || echo "Downloading Roblox Studio from Roblox: $a of $b MB." > "$answer.progress"; [ -n "$SHOW" ] || continue; if [ -n "$c" ]; then step "No connection to Roblox. The download goes on by itself once it is back: $a of $b MB."; else step "Downloading Roblox Studio from Roblox: $a of $b MB."; fi; done; local e=${PIPESTATUS[0]}
  if [ $e = 0 ]; then tail -1 "$D/fetch.$to" > "$D/studio/$to.new" && mv "$D/studio/$to.new" "$D/studio/$to" || e=1; fi
  rm -f "$D/fetch.$to"; return $e; }
# Studio's files as we use them: linked, so they take no second place on the disk. It is made only when everything we change is found in this Studio,
# or in place of the copy $3, which Roblox refuses.
prepare() { rm -rf "$APP/$2" "$APP/$2.made"; mkdir -p "$APP"
  if [ -x "$H/lib/renium-prep" ]; then
    # It keeps the setup lock (9): when only this script is ended, it goes on, and the next start must not write the same folder beside it.
    $LIMIT $NICE "$H/lib/renium-prep" prepare "$D/studio/Versions/$1" "$APP/$2" --backend "$H/app/renium_backend.dll" --link ${3:+--instead-of "$3"} >> "$LOG" 2>&1
  else
    quietly "$(w "$H/app/renium-prep.exe")" prepare "$(w "$D/studio/Versions/$1")" "$(w "$APP/$2")" --backend "$(w "$H/app/renium_backend.dll")" --link ${3:+--instead-of "$(w "$3")"}
  fi || return 1
  # Never publish a candidate that only passed preparation. The trial cannot
  # ask this launcher for a fallback or wait on its own setup lock.
  if [ "$4" = check ]; then
    ( unset RENIUM_STARTER RENIUM_PREPARING; quietly "$(w "$H/app/renium-headless.exe")" --bundle "$(w "$APP/$2")" --try < /dev/null ) || return 2
  fi
  echo "$1 $P" > "$APP/$2.made"; }
# A slow CDN answer must not take a working copy back to an older release.
ahead() { [ -n "$1" ] && [ "$1" != "$2" ] && [ "$(printf '%s\n' "$1" "$2" | sort -V | tail -1)" = "$1" ]; }
matches() { [ -r "$1" ] && [ "$(< "$1")" = "$2" ]; }
made() { [ -d "$APP/$2" ] && matches "$APP/$2.made" "$1 $P"; }
# Rodium marks a copy whose engine ended before it opened a place, and one that has opened a place.
fit() { [ -n "$2" ] && made "$1" "$2" && [ ! -e "$APP/$2/.renium-unfit" ]; }
# What this build cannot use is not loaded again each time.
avoid() { : > "$APP/$1/.renium-unfit"; echo "$1 $P" > "$D/studio/unfit"; }
become() { echo "$1 $2" > "$D/studio/current.new" && mv "$D/studio/current.new" "$D/studio/current"; }
if [ "$1" = --make-ready ]; then read -r V N < "$D/studio/current"; NICE="nice -n 15" prepare "$V" "$N"; exit; fi

# renium-headless.exe asks for another copy of Studio, as Roblox "refused" the one it has or its engine "failed" to open a place. The file $3 gets "ok" and the copy's folder, or what is wrong.
other() { local V N v n; read -r V N < "$D/studio/current"
  # Another session may already have replaced the copy that failed in this one.
  if [ "$2" != "$N" ] && { [ "$1" != refused ] || ahead "$N" "$2"; }; then
    made "$V" "$N" || prepare "$V" "$N" || { echo "this version of Rodium cannot use Studio $N"; return; }
    echo "ok $APP/$N"; return
  elif [ "$1" = refused ]; then
    N=$2
    if ! { read -r v n < "$D/studio/newest" && ahead "$n" "$N" && fit "$v" "$n"; }; then
      fetch newest || { echo "Roblox no longer accepts Studio $N, and the newer one could not be loaded: $(tail -n 1 "$LOG")"; return; }
      read -r v n < "$D/studio/newest"; ahead "$n" "$N" || { echo "Roblox no longer accepts Studio $N, but offers no newer one"; return; }
    fi
    local trial=check
    [ "$3" != --sign-in ] || trial=
    fit "$v" "$n" || prepare "$v" "$n" "" "$trial" || {
      [ $? != 2 ] && prepare "$v" "$n" "$APP/$N" "$trial"
    } || { echo "Roblox no longer accepts Studio $N, and this version of Rodium cannot use $n"; return; }
    rm -f "$D/studio/before"
  else
    avoid "$N"; read -r v n < "$D/studio/before"
    if [ "$n" = "$N" ] || ! fit "$v" "$n"; then
      fetch proven --proven && read -r v n < "$D/studio/proven" && [ "$n" != "$N" ] && { fit "$v" "$n" || prepare "$v" "$n"; } || { echo "the engine of Studio $N does not start here"; return; }
    fi
  fi 2> /dev/null
  become "$v" "$n" && echo "ok $APP/$n"; }
if [ "$1" = --other ]; then other "$2" "$4" "$5" > "$answer.part"; mv "$answer.part" "$answer"; exit; fi

# Somebody may have cleared Studio's folder away.
if [ -s "$D/studio/current" ]; then read -r V N < "$D/studio/current"; made "$V" "$N" || [ -d "$D/studio/Versions/$V" ] || rm "$D/studio/current"; fi
# Only an initial installation or a different kit can take a long time here.
if [ -n "$listener" ] && [ -s "$D/studio/current" ]; then
  read -r V N < "$D/studio/current"; made "$V" "$N" && listener=
fi
first_studio() {
  [ ! -s "$D/studio/current" ] || return 0
  SHOW=1; step "Waiting for Roblox"; fetch current --proven; e=$?; case $e in 0|3|4) ;; *) fetch current; e=$?;; esac  # Roblox may not hand it out any more
  case $e in 0) ;;
    3) fail "Rodium could not reach Roblox. Check your internet connection and try again. What has arrived so far is kept." "$(tail -n 1 "$LOG")";;
    4) full;;
    *) fail "Getting Rodium ready stopped unexpectedly." "$(tail -n 1 "$LOG")";; esac; SHOW=
}
[ -n "$listener" ] || first_studio

# Wine's folder: made once, and brought up to date when this package's Wine or libraries change. Sign-in and settings live in it and stay.
wine_folder() {
  C=$WINEPREFIX/drive_c changed=
  same_wine "$H" && return
  ! running -w5 || fail "Another version of Rodium is open. Close it and start this one again."
  # Wine runs wineboot --init before the first program. Let that one pass also update an existing folder.
  step "Getting Rodium ready"; $LIMIT wineserver -w && : > "$D/prefix.made" && rm -f "$WINEPREFIX/.update-timestamp" || stopped
  WINEDEBUG=${RENIUM_WINEDEBUG:--all,err+virtual} quietly reg import "$(w "$H/windows/renium.reg")" || {
    grep -qF 'err:virtual:map_image_into_view failed to set' "$LOG" &&
      fail "Linux blocked Wine from running code. Check the drive's noexec setting and look for execmod in the SELinux audit log." "What happened is written in $LOG"
    stopped
  }
  cp -f "$H"/windows/*.dll "$C/windows/system32/" && cp -f "$H"/fonts/*.ttf "$C/windows/Fonts/" || stopped
  # Only this brings the folder up to date. Wine by itself would for each build.
  echo disable > "$WINEPREFIX/.update-timestamp" || stopped
  changed=1
}
wine_folder
[ ${#D} -le 160 ] || { ln -sfn "$D" "$WINEPREFIX/dosdevices/r:" && LONG=1 || stopped; }

finish_wine() {
  [ -n "$changed" ] || return 0
  # Studio's own fonts for emoji and for scripts few systems have one for
  read -r V N < "$D/studio/current"; cp -f "$D/studio/Versions/$V"/content/fonts/{TwemojiMozilla,Noto*}.ttf "$C/windows/Fonts/" 2>> "$LOG"
  for u in "$C"/users/*; do case ${u##*/} in Public|Default*) ;; *) L=$u/AppData/Local/Roblox/ClientSettings; mkdir -p "$L"; [ -e "$L/StudioAppSettings.json" ] || cp "$D/studio/ClientSettings/StudioAppSettings.json" "$L/";; esac; done
  echo "$W" > "$D/prefix.made" || stopped
}

ready() {
[ -z "$listener" ] || first_studio
finish_wine
# A newer Studio that an earlier start has fetched and prepared takes over, unless Rodium is open; then what is older goes. A .part is a load that was cut off; the next one goes on with it.
# When the last session has left, its download or preparation can still be writing here.
exec 6> "$D/update.lock"
if ! running && flock -n 6; then
  if [ "$APP" = "$D/headless/$P" ]; then for old in "$D"/headless/*; do [ "$old" = "$APP" ] || rm -rf "$old"; done; fi
  read -r V N < "$D/studio/current"; k= K=; [ ! -s "$D/studio/before" ] || read -r k K < "$D/studio/before"
  if [ -s "$D/studio/newest" ]; then read -r v n < "$D/studio/newest"; ahead "$n" "$N" && fit "$v" "$n" && { cp "$D/studio/current" "$D/studio/before"; k=$V K=$N V=$v N=$n; become "$V" "$N"; }; fi
  [ ! -e "$APP/$N/.renium-unfit" ] || ! fit "$k" "$K" || { avoid "$N"; V=$k N=$K; become "$V" "$N"; }
  # The one before stays until this one has opened a place.
  [ ! -e "$APP/$N/.renium-worked" ] || { rm -f "$D/studio/before"; k= K=; }
  [ -z "$N" ] || for old in "$D"/studio/Versions/* "$APP"/*; do case ${old##*/} in "$V"|"$N"|"$N.made"|*.part) ;; *) [ -n "$K" ] && case ${old##*/} in "$k"|"$K"|"$K.made") true;; *) false;; esac || rm -rf "$old";; esac; done
  # Our Wine's copies of what engines share (patch 0029) are for this Studio and this package; it makes them again.
  matches "$WINEPREFIX/pages/for" "$V $P" || { rm -rf "$WINEPREFIX/pages"; mkdir -p "$WINEPREFIX/pages"; echo "$V $P" > "$WINEPREFIX/pages/for"; }
  # The build before a newer one stays, without its copy of Studio; those before it go.
  if works "$H"; then rm -rf "$D/headless"; k=; for n in $(builds); do [ "$n" -lt "$(number "$H")" ] || continue; rm -rf "$B/$n${k:-/engine}"; k=/; done; fi
fi
exec 6>&-
# The lock file is open for reading, too: a home on NFS gives no shared lock without.
read -r V N < "$D/studio/current"; made "$V" "$N" || { step "Getting Roblox Studio ready"; prepare "$V" "$N" || stopped; }
setup_lock -s 8 || stopped; echo "$H" > "$D/open"
exec 9>&-

# While the person works: is there a newer Studio? It is ready at the next start.
newer() { local n; lately "$B/looked" || ! wanted || { mkdir -p "$B"; : > "$B/looked"; update "$N"; }; n=$(builds | head -n 1); [ "${n:-0}" -le "$(number "$H")" ] || try "$B/$n"; }
follow() { local v n bad; read -r bad v 2> /dev/null < "$D/studio/unfit"; [ "$v" = "$P" ] || bad=
  fetch newest ${bad:+--have "$bad"} && read -r v n < "$D/studio/newest" && ahead "$n" "$N" && [ "$n" != "$bad" ] && ! made "$v" "$n" || return
  NICE="nice -n 15" prepare "$v" "$n" "" check || ! room 300000 || {
    mkdir -p "$APP/$n"; avoid "$n"
    echo "Rodium could not prepare Studio $n. Continuing with $N." > "$APP/$N/.renium-update"
  }; }
if [ -z "$RENIUM_KEEP_STUDIO" ] && ! new; then
  ( flock -n 9 || exit; unset answer; follow; newer ) 9> "$D/update.lock" 5>&- 8>&- > /dev/null 2>&1 &
fi

room 20000 || full  # the engine ends at once when it can write nothing
}

# Keep descriptor 8 in the listener. The worker takes its shared lock before releasing setup.
exec 8<> "$D/run.lock" || stopped
if [ -n "$listener" ]; then
  starting=$(mktemp -d "$D/.starting-XXXXXX") || stopped
  (
    answer=$starting/answer
    trap '[ -s "$answer" ] || echo "Getting Roblox Studio ready stopped unexpectedly" > "$answer"' EXIT
    ready
    echo "ok $APP/$N" > "$answer.part" && mv "$answer.part" "$answer" || exit 1
    trap - EXIT
  ) &
  export RENIUM_PREPARING=$(w "$starting")
else
  ready
  set -- --bundle "$(w "$APP/$N")" "$@"
fi

# A server without a sound card: ALSA complains there about every device it tries, between the lines that matter.
[ -e /dev/snd ] || exec 2> >(exec grep --line-buffered -v '^ALSA lib' >&2)
RENIUM_STARTER=$(w "$SELF") RENIUM_BUILDS=$(w "$B") RENIUM_WINE_LOG="$LOG" RENIUM_DRIVER=$$ exec wine "$(w "$H/app/renium-headless.exe")" "$@" 9>&-
