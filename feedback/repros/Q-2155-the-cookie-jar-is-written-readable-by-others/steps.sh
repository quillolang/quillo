#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
keep=$(sed -n '/fn keep(&self, file: Option<&Path>)/,/^    }/p' "$root/src/embed.rs")
if echo "$keep" | grep -qE '0o600|OpenOptionsExt|set_permissions'; then echo "jar written with a mode of its own: yes"; else echo "jar written with a mode of its own: no"; fi
