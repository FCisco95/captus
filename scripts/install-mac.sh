#!/bin/sh
# Build Captus, sign it, put it in /Applications and start it. The old one goes to the Trash.
# Run it with: npm run install:mac
#
# Signing always with the same certificate is what lets macOS remember the permissions. Another
# certificate: CAPTUS_SIGN_AS="name" npm run install:mac
set -eu
cd "$(dirname "$0")/.."

sign_as=${CAPTUS_SIGN_AS:-Captus Local Signing}
built=src-tauri/target/release/bundle/macos/Captus.app
installed=/Applications/Captus.app
fail() { echo "install: $1" >&2; exit 1; }

security find-certificate -c "$sign_as" >/dev/null 2>&1 || fail "no certificate called \"$sign_as\" in the keychain"

npx tauri build --bundles app
codesign --force --timestamp=none --identifier app.captus.desktop --sign "$sign_as" "$built"
codesign --verify --strict "$built"

# Quitting loses the shots in the queue, so look first.
if pgrep -x captus >/dev/null; then
  waiting=$("$installed/Contents/MacOS/captus" status 2>/dev/null) ||
    fail "Captus is running and does not say whether shots are waiting. Quit it from the menu bar, then run this again"
  [ "$waiting" = 0 ] || fail "$waiting shots are waiting in the queue. Paste or clear them, then run this again"
  pkill -x captus
  while pgrep -x captus >/dev/null; do sleep 0.2; done
fi

[ ! -e "$installed" ] || /usr/bin/trash "$installed"
# Moved, not copied: a second Captus.app on disk is easily opened by mistake.
mv "$built" "$installed"
open -g "$installed"
echo "Installed and started."
