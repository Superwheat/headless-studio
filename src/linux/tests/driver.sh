#!/bin/bash
# bash linux/tests/driver.sh /path/to/renium-headless [--gpu]
# Wine hides VK_* from the adapter probe. A bad choice still needs an explanation.
set -eu
unset VK_DRIVER_FILES VK_ICD_FILENAMES VK_ADD_DRIVER_FILES
adapter=$("$1" --adapter)
echo "$adapter"
[[ ${2-} != --gpu || $adapter == *'"graphics_card":true'* ]]
if error=$(VK_ICD_FILENAMES=/dev/null "$1" --adapter 2>&1); then exit 1; fi
echo "$error"
[[ $error == *VK_ICD_FILENAMES* && $error == *VK_DRIVER_FILES* ]]
