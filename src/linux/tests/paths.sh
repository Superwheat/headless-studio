#!/bin/bash
# bash linux/tests/paths.sh /path/to/renium-headless
# The listener writes by renaming a file beside its destination, as Studio does on Save As.
set -eu
d=$(mktemp -d)
trap 'rm -rf -- "$d"' EXIT
mkdir "$d/dir" "$d/dir."
echo keep > "$d/dir/Port.json"
for name in dir/port.json dir/Port.json. 'dir/Port.json ' dir./Port.json; do
    "$1" --listen "$d/$name" --idle 0.1
    grep -qx keep "$d/dir/Port.json"
done
