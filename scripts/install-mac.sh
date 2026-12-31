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
# The old app waits here until the new one runs. No .app at the end, so nobody opens it by mistake.
aside=/Applications/.Captus.previous
fail() { echo "install: $1" >&2; exit 1; }

security find-certificate -c "$sign_as" >/dev/null 2>&1 || fail "no certificate called \"$sign_as\" in the keychain"

# Left by a run that was killed halfway.
if [ -e "$aside" ]; then
  if [ -e "$installed" ]; then /usr/bin/trash "$aside"; else mv "$aside" "$installed"; fi
fi

npx tauri build --bundles app
codesign --force --timestamp=none --identifier app.captus.desktop --sign "$sign_as" "$built"
codesign --verify --strict "$built"

# Quitting loses the shots in the queue, so look first.
if pgrep -x captus >/dev/null; then
  waiting=$("$installed/Contents/MacOS/captus" status 2>/dev/null) ||
    fail "Captus is running and does not say whether shots are waiting. Quit it from the menu bar, then run this again"
  [ "$waiting" = 0 ] || fail "$waiting shots are waiting in the queue. Paste or clear them, then run this again"
fi

# From here until the new app runs, every failure puts the old one back and starts it.
finish() {
  code=$?
  trap - EXIT INT TERM HUP
  if [ "$code" != 0 ]; then
    if [ -e "$aside" ]; then
      # The new one goes back to where it was built, or away if only half of it arrived.
      if [ -e "$installed" ]; then
        if [ -e "$built" ]; then rm -rf "$installed"; else mv "$installed" "$built"; fi || true
      fi
      # Never into a folder that is still there: the old app would end up inside the new one.
      if [ ! -e "$installed" ] && mv "$aside" "$installed"; then
        echo "install: failed, the old Captus is back" >&2
      else
        echo "install: failed. The old Captus is at $aside, rename it to Captus.app" >&2
      fi
    fi
    # Opening one that still runs would show its settings.
    pgrep -x captus >/dev/null || [ ! -e "$installed" ] || open -g "$installed" || true
  fi
  exit "$code"
}
trap finish EXIT
trap 'exit 130' INT TERM HUP

if pgrep -x captus >/dev/null; then
  pkill -x captus || true
  tries=0
  while pgrep -x captus >/dev/null; do
    tries=$((tries + 1))
    [ "$tries" -lt 50 ] || fail "Captus does not quit. Quit it from the menu bar, then run this again"
    sleep 0.2
  done
fi

[ ! -e "$installed" ] || mv "$installed" "$aside"
# Moved, not copied: a second Captus.app on disk is easily opened by mistake.
mv "$built" "$installed"
codesign --verify --strict "$installed"
open -g "$installed"
# The new one runs. Putting the old one back now would move it away from under itself.
trap - EXIT INT TERM HUP
if [ -e "$aside" ]; then
  # Under its own name, so it can be found in the Trash.
  old=$(mktemp -d)/Captus.app
  { mv "$aside" "$old" && /usr/bin/trash "$old"; } || echo "install: the old Captus did not go to the Trash" >&2
fi
echo "Installed and started."
