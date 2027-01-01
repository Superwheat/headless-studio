#!/bin/bash
# linux/tests/studios.sh: which Studio Rodium works with when Roblox brings out new ones, with stand-ins for Wine, the engine and Roblox's server.
# Needs only bash, coreutils and util-linux; takes a few seconds.
set -u; R=$(cd "$(dirname "$0")/.." && pwd); T=$(mktemp -d); trap 'rm -rf "$T"' EXIT; export XDG_DATA_HOME=$T/data NET=$T/net; D=$XDG_DATA_HOME/renium-studio; mkdir -p "$NET" "$T/data"; bad=0
ok() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: $2, not $3"; bad=1; fi; }
# A package; the second word of package.txt names its Wine.
package() { H=$T/$1; mkdir -p "$H"/{app,lib,wine/bin,windows,fonts}; cp "$R/renium-headless.sh" "$H/rodium"; ln -s rodium "$H/renium-headless"; echo "$2 wine-engine" > "$H/package.txt"; touch "$H/windows/renium.reg" "$H/windows/a.dll" "$H/fonts/a.ttf" "$H/app/renium_backend.dll"
  # Roblox's server: net/newest and net/proven name a Studio, net/VERSION says how it is (unknown: Renium does not know all of it; crash; refused)
  cat > "$H/lib/renium-setup" <<'S'
#!/bin/bash
case $1 in players) echo "$*";;
fetch) f=newest; [ "${3-}" != --proven ] || f=proven; [ -s "$NET/$f" ] || exit 2; read -r v n < "$NET/$f"
  [ "${4-}" = "$n" ] || [ -d "$2/Versions/$v" ] || { mkdir -p "$2/Versions/$v/content/fonts" "$2/ClientSettings"; echo "$n" > "$2/Versions/$v/number"; touch "$2/ClientSettings/StudioAppSettings.json"; echo "$n" >> "$NET/loads"; }
  echo "1 2"; echo "$v $n";; *) exit 0;; esac
S
  cat > "$H/lib/renium-prep" <<'S'
#!/bin/bash
read -r n < "$2/number"; echo "$n $*" >> "$NET/preps"; [ ! -e "$NET/slow" ] || { echo begun >> "$NET/slow"; sleep 1; echo done >> "$NET/slow"; }; grep -qs unknown "$NET/$n" && [[ " $* " != *" --instead-of "* ]] && { echo "not found in Studio $n" >&2; exit 1; }; mkdir -p "$3"
S
  # The engine: what renium-headless.exe does when it opens a place
  cat > "$H/wine/bin/wine" <<'S'
#!/bin/bash
mkdir -p "$WINEPREFIX/drive_c/windows/"{system32,Fonts} "$WINEPREFIX/drive_c/users/me"; [ "$1" != --version ] || [ ! -e "$NET/old" ] || { echo "version \`GLIBC_2.31' not found" >&2; exit 1; }; [[ $1 = *renium-headless.exe ]] || exit 0
if [ -n "$RENIUM_PREPARING" ]; then
  reply=${RENIUM_PREPARING#Z:}; reply=${reply//\\//}/answer
  for i in {1..120}; do [ -s "$reply" ] && break; sleep .05; done
  cp "$reply.progress" "$NET/port"
  read -r ok b < "$reply"; [ "$ok" = ok ] || exit 1
else b=${3#Z:}; b=${b//\\//}; fi
if [ "${4-}" = --try ] && [ -z "$RENIUM_STARTER" ]; then
  n=${b##*/}; echo "$n" >> "$NET/trials"
  ! grep -qs 'save fails' "$NET/$n"; exit
fi
s=${RENIUM_STARTER#Z:}; s=${s//\\//}; for try in 1 2 3; do n=${b##*/}; how=$(cat "$NET/$n" 2> /dev/null); echo "$n" >> "$NET/starts"; why=
  case $how in *refused*) why=refused;; *crash*) [ -e "$b/.renium-worked" ] || why=failed;; esac
  [ -n "$why" ] || { touch "$b/.renium-worked"; echo "$n" > "$NET/open"; exit 0; }
  f=${b%/*}/other-$$; timeout 5 "$s" --other $why "$f" "$n" < /dev/null || exit 1; said=$(cat "$f"); rm "$f"; [[ $said = "ok "* ]] || { echo "$said" > "$NET/open"; exit 1; }; b=${said#ok }; done; echo gave up > "$NET/open"
S
  printf '#!/bin/bash\n' > "$H/wine/bin/wineserver"; chmod +x "$H/rodium" "$H"/lib/* "$H"/wine/bin/*; }
start() { : > "$NET/starts"; "$H/rodium" "$@" < /dev/null > "$T/out" 2>&1; for i in {1..100}; do flock -n "$D/update.lock" true && break; sleep .05; done; sleep .1; flock "$D/update.lock" true; }
opened() { cat "$NET/open"; }; tried() { echo $(cat "$NET/starts"); }; loads() { grep -cx "$1" "$NET/loads"; }; have() { echo $(ls "$D/studio/Versions"); }

package one 0123456789abcdef; echo "version-a 1" > "$NET/proven"; cp "$NET/proven" "$NET/newest"
ok "the starter passes the players straight to the Linux helper" "$("$H/rodium" --players 21:7 35:9)" "players 21:7 35:9"
start --listen "$NET/port"; ok "the cold start tells the listener what it waits for" "$(cat "$NET/port" 2>/dev/null)" "Getting Roblox Studio ready"
ok "the first start takes the proven one" "$(opened)" 1; start; ok "and the next one too" "$(opened) $(loads 1)" "1 1"
echo "version-b 2" > "$NET/newest"; start; ok "a newer one is made ready meanwhile" "$(opened) $(loads 2)" "1 1"; start; ok "the next start has it" "$(opened)" 2
start; ok "and then the older one goes" "$(opened) $(have)" "2 version-b"
echo "version-c 3" > "$NET/newest"; echo unknown > "$NET/3"; start; start; start; ok "one that Renium does not know whole is left alone, and loaded once" "$(opened) $(loads 3) $(grep -c '^3 ' "$NET/preps")" "2 1 1"
ok "the next open can explain why it kept 2" "$(cat "$D/headless/0123456789abcdef/2/.renium-update")" "Rodium could not prepare Studio 3. Continuing with 2."
echo "version-d 4" > "$NET/newest"; echo crash > "$NET/4"; start; start; ok "one whose engine ends is tried once, and the one before goes on" "$(opened): $(tried)" "2: 4 2"
"$H/renium-headless" --other failed "$NET/late" 4; ok "a second failure of 4 leaves 2 alone" "$(cat "$NET/late")" "ok $D/headless/0123456789abcdef/2"
start; start; ok "and is not tried or loaded again" "$(opened): $(tried), $(loads 4)" "2: 2, 1"
echo "version-test 4.1" > "$NET/newest"; echo "save fails" > "$NET/4.1"; start; start
ok "a Studio that opens but cannot save stays out" "$(opened): $(tried), $(grep -cx '4\.1' "$NET/trials")" "2: 2, 1"
echo "version-e 5" > "$NET/newest"; start; start; ok "the one behind it is" "$(opened)" 5
echo refused > "$NET/5"; echo "version-f 6" > "$NET/newest"; start; ok "when Roblox refuses the one that is there, the newer one opens the place at once" "$(opened): $(tried)" "6: 5 6"
echo refused > "$NET/6"; echo unknown > "$NET/7"; echo "version-g 7" > "$NET/newest"; start; ok "also when Renium does not know it whole" "$(opened): $(tried)" "7: 6 7"; start; ok "and it stays" "$(opened): $(tried)" "7: 7"
echo refused > "$NET/7"; start; ok "without a newer one it says so" "$(opened)" "Roblox no longer accepts Studio 7, but offers no newer one"
echo > "$NET/7"; echo "version-c 3" > "$NET/newest"; echo > "$NET/3"; start; start; ok "a stale answer cannot take Studio back" "$(opened)" 7
echo "version-cc 30" > "$NET/newest"; echo unknown > "$NET/30"; start; package two fedcba9876543210; echo > "$NET/30"; start; start; ok "a newer Renium tries the one again that the older one did not know" "$(opened)" 30
echo "version-dd 31" > "$NET/newest"; start; rm "$NET/newest"
"$H/renium-headless" --other refused "$NET/next" 30; ok "a refusal can use the copy already made during that session" "$(cat "$NET/next")" "ok $D/headless/fedcba9876543210/31"
rm -r "$D"; rm "$NET"/{1,2,3,4,5,6,7} 2> /dev/null; rm "$NET/proven"; echo "version-h 8" > "$NET/newest"; start; ok "without the proven one the first start takes the newest" "$(opened)" 8
rm -r "$D"; echo "version-a 1" > "$NET/proven"; echo crash > "$NET/8"; start; start; start; ok "back to the proven one" "$(opened) $(have)" "1 version-a"
rm -r "$D"/studio/Versions/* "$D"/headless/*/1; start; ok "a Studio that somebody cleared away is loaded again" "$(opened): $(tried), $(have)" "1: 1, version-a"
rm -r "$D"/studio/Versions/*; echo > "$NET/open"; package three 1111111111111111; start; ok "also when only a newer Renium needs it, which tries the newest again, too" "$(opened): $(tried), $(have)" "1: 1, version-a version-h"
# Studio 9 has worked in this build. The next build tries it in the background and has to go back to 1.
echo "version-i 9" > "$NET/newest"; start; start; echo crash > "$NET/9"
old=$H; package data/renium-studio/builds-headless/2 2222222222222222; touch "$H/ready"; echo 2 > "$H/app/build.txt"; H=$old; start
ok "a package that somebody built keeps to itself" "$(ls "$D"/builds-headless/2/tried 2> /dev/null)" ""; echo 1 > "$H/app/build.txt"; start
for i in {1..100}; do [ -e "$D/builds-headless/2/worked-headless" ] && break; sleep .05; done
ok "a trial of a newer Renium can change Studio" "$(cat "$D/studio/current") $([ -e "$D/builds-headless/2/worked-headless" ] && echo worked)" "version-a 1 worked"
echo 2 > "$H/app/build.txt"; start; ok "the same release, installed by hand, leaves the work to the one that is ready" "$(cat "$D/open")" "$(readlink -f "$D")/builds-headless/2"
# A different Wine cannot be tried until the last session and its Wine services have left.
old=$H; package data/renium-studio/builds-headless/3 3333333333333333; b=$H; H=$old
echo "3333333333333333 other-engine" > "$b/package.txt"; echo 3 > "$b/app/build.txt"; touch "$b/ready"
ok "asking for the version never tries an update" "$("$H/rodium" --version 2>/dev/null) $(cat "$D/prefix.made")" "Rodium 2 wine-engine"
exec 4<> "$D/run.lock"; flock -s 4; start 4>&-
ok "an open session keeps its Wine" "$(cat "$D/prefix.made")$([ -e "$b/tried" ] && echo ' tried')" "wine-engine"
exec 4>&-
for i in {1..100}; do [ -e "$b/worked-headless" ] && break; sleep .05; done
ok "the trial completes without another launch" "$(cat "$D/prefix.made") $([ -e "$b/worked-headless" ] && echo worked)" "other-engine worked"
# A failed preparation after the Wine switch must leave a usable installation even if nobody starts it again.
old=$H; package data/renium-studio/builds-headless/4 4444444444444444; b=$H; H=$old
echo "4444444444444444 broken-engine" > "$b/package.txt"; echo 4 > "$b/app/build.txt"; touch "$b/ready"
printf '#!/bin/sh\nexit 1\n' > "$b/lib/renium-prep"; start
for i in {1..100}; do [ -e "$b/tried" ] && break; sleep .05; done
flock -w5 "$b/ready" true
ok "a failed trial puts the tested Wine back" "$(cat "$D/prefix.made") $([ -e "$b/tried" ] && [ ! -e "$b/worked-headless" ] && echo failed)" "other-engine failed"
# A program's time limit ends the starter alone: what it had begun goes on, and the next start waits for it.
rm -r "$D"; : > "$NET/slow"; "$H/renium-headless" < /dev/null > /dev/null 2>&1 & for i in {1..100}; do [ -s "$NET/slow" ] && break; sleep .05; done; { kill -9 $!; wait $!; } 2> /dev/null; start
ok "two starts never make the same copy of Studio side by side" "$(opened) $(echo $(head -n 4 "$NET/slow"))" "1 begun done begun done"
rm -r "$D"; : > "$NET/old"; : > "$NET/loads"; start; ok "a Linux that is too old is told so before anything is loaded" "$(grep -c 'glibc 2.31' "$T/out") $(wc -l < "$NET/loads")" "1 0"
[ $bad = 0 ] && echo "all as it should be"; exit $bad
