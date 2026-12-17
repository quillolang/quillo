#!/bin/sh
# Reads the shells and the runtime for what keeps the key out of a backup.
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
m="$root/mobile/android/app/src/main/AndroidManifest.xml"
if grep -qE 'allowBackup="false"|dataExtractionRules|fullBackupContent' "$m" || grep -q noBackupFilesDir "$root/mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt"; then a=yes; else a=no; fi
echo "android: session key kept out of backups: $a"
if grep -qE 'isExcludedFromBackup|NSURLIsExcludedFromBackupKey|com_apple_backup_excludeItem|ThisDeviceOnly' "$root/mobile/ios/Quillo/App.swift" "$root/src/mobile.rs" "$root/src/embed.rs"; then i=yes; else i=no; fi
echo "ios: session key kept out of backups: $i"
