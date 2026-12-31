#!/bin/bash
# bash linux/tests/driver.sh /path/to/renium-headless
# Wine hides VK_* from the adapter probe. A bad choice still needs an explanation.
set -eu
unset VK_DRIVER_FILES VK_ICD_FILENAMES
"$1" --adapter
if error=$(VK_ICD_FILENAMES=/dev/null "$1" --adapter 2>&1); then exit 1; fi
echo "$error"
[[ $error == *VK_ICD_FILENAMES* && $error == *VK_DRIVER_FILES* ]]
