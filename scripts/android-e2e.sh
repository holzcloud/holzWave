#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# The end to end proof on an arm64 emulator: the page, the bridge, the core, a pseudo terminal and the system shell.
#
#   sh scripts/android-e2e.sh floor
#   sh scripts/android-e2e.sh tracer
#   sh scripts/android-e2e.sh service
#   sh scripts/android-e2e.sh vault
#   sh scripts/android-e2e.sh tls
#   sh scripts/android-e2e.sh handover
#   sh scripts/android-e2e.sh clipboard
#   sh scripts/android-e2e.sh opener
#   sh scripts/android-e2e.sh release      (the minified release, a copy signed with the SDK debug key; see its section)
#
# What `floor` does (it starts like `vault`: emulator, debug APK, fresh install; it waits for the app's window and not for a shell,
# because below the floor no shell starts) is read the page itself through the WebView's DevTools socket (the debug build is
# debuggable; the way the touch section reads the insets) and compare it with the floor that the page's boot script holds
# (`FLOOR` in app/src/floor.ts, which the APK carries built). The WebView's version is the one its user agent names:
#   below the floor: the page shows the notice of the boot check: its label `Web view too old`, the line that names the floor and
#      the WebView's version (`holzWave needs Android System WebView N or later. This phone has version M.`) and the line to update
#      it; the application module /main.js was not inserted, the application's root and chrome are not there, and no shell of the
#      app runs;
#   at or above the floor: the application runs: /main.js was inserted, the application drew its chrome and no notice is there.
# A user agent with no version is `not run` (the boot check then decides by its feature tests alone, which this section does not
# model). What it does NOT prove: any real phone, and any WebView other than the image's own (no WebView between the Android 12
# image's 91 and the floor was tried).
#
# What `tracer` does, in order:
#   1. starts the emulator when none runs (and stops it at the end only if it started it), builds the debug APK for
#      arm64-v8a and installs it over any earlier one, with the app's data cleared;
#   2. starts the app's activity, waits for its process and for the window of the app to have the focus, and saves a
#      screenshot to a temporary path (logged, then removed);
#   3. waits until the app has started a shell: a process named `sh` that belongs to the app, which only happens after the
#      page loaded, asked the core for the layout through the Tauri bridge and started a pane;
#   4. taps the middle of the screen to focus the pane and types three lines with the real Android key path (`adb shell input
#      text`, then `adb shell input keyevent 66`, the Enter key):
#          pwd>e2e-pwd           the file must hold the shell's own folder: the folder `home` that the app made inside its
#                                private storage, never the folder with the app's own files
#          echo hello>e2e-echo   the file must say hello
#          readlink /proc/$$/exe>e2e-sh   the file must name a program under /system/bin/ (the system shell)
#   5. reads the three files with `run-as` (the debug build is debuggable, so the app's private files can be read from the
#      shell of adb), prints one line per check, removes the three files, and ends with `e2e $SECTION: ok`.
#
# What it proves: those five layers work together in one real run on one emulator image. What it does NOT prove: any real
# phone, the keyboard of a phone (the soft keyboard is never opened here; `input text` sends key events), any other Android
# version or WebView than the emulator image carries (the script prints the WebView it found), or the system shell of a
# phone maker.
#
# What `service` does (it starts like `tracer`: emulator, debug APK, fresh install, the app's window, the first shell) and then
# proves the foreground service that keeps shells alive in the background, one line per check:
#   1. dumpsys lists HolzwaveService as a foreground service of the type specialUse (printed as types=0x40000000);
#   2. the notification of the app has the title `holzWave is running`, the text `1 shell`, the action `Stop all`, the channel
#      `Running sessions` (low importance, no sound, no badge), and shows `2 shells` after a second pane is opened by a tap;
#   3. the notification permission: the run grants it with `pm grant`; a run with the permission revoked and the ask noted as made
#      shows that the service is still foreground while its notification is not posted and no dialog asks again; and a run from
#      a cleared app (nothing granted, nothing asked) shows the system's dialog at the first start of a session, taps Allow
#      (found by the resource id of the system's button) and sees the notification show;
#   4. the app goes to the background (HOME), 20 s pass, both shells are still alive and the service is still foreground; the
#      app comes back and the pane still answers (a marker file written by a typed command);
#   5. after one shell exits the text says `1 shell`; the action `Stop all` is tapped in the notification shade (found with
#      uiautomator, never assumed: a shade that cannot be parsed makes the check `not run`, never ok), after which no shell of
#      the app lives, the service is gone, the notification is gone and the app is still running with its window; a new shell
#      then starts the service again;
#   6. the system relaunches the window while the app runs (the script changes the font scale, which the manifest does not list in
#      configChanges, and reads the relaunch from the system log; without that line the check is `not run`): the service is still up,
#      `Stop all` ends everything, and a new shell brings the service back. The font scale is put back at every way out.
# What it does NOT prove: the system's permission dialog of another Android version, skin or locale, Android's phantom-process limit (the emulator does
# not apply it as phones do), the skins of phone makers, doze and app standby over hours, a swipe of the app out of the recents
# list, and any real phone.
#
# What `vault` does (it starts like the others: emulator, debug APK, fresh install; it does not wait for a shell) is run the steps
# of the debug-only self-test of the secret store, each by a launch of the debug app with the step named in an intent extra, one
# line per check. The vault is the real one over the real Android Keystore. The script sets a screen lock itself with
# `locksettings set-pin` and removes it again at every way out, and never touches a lock it did not set (a device that already has
# one makes the first step say so and the section stops):
#   a. no screen lock: a plain vault is made by the first save, and after a restart of the process it opens by itself, no prompt;
#   b. a PIN is set, and the vault is switched to protected mode: the system prompt shows (found by the focused window
#      `BiometricPrompt`) and the PIN is typed with `input text` and Enter; the file is ciphertext (magic, no account name);
#   c. after a restart the vault is locked and answers the locked fault; the prompt, the PIN, the secret reads back;
#   d. the page hidden and the vault locked, and the real device clock advancing;
#   e. an AI key saved while unlocked is there after a restart and an unlock;
#   e2. the app switcher picture (see below);
#   f. the PIN is removed, which makes the system delete the key: the vault is lost with key_gone and a reset gives a new one.
# The canary secret that the first step makes is searched for in every file of the app's data folder (and the app's folder on the
# shared storage), the whole log, the process environment and the argument lists of all processes: it must be in none of them.
# The app switcher picture: with the vault protected the script presses Home and, where `adb root` works (this image allows it),
# reads the picture the system keeps for the app's task (a placeholder of about a kilobyte when the system was told to hide it, a
# real image of tens of kilobytes otherwise) and saves a screenshot of the app switcher under target/android-e2e/; the same with
# protected mode off as the control. The mode the host reports must be `system` on Android 13 and later and `unsupported` below.
# What it does NOT prove: StrongBox, a fingerprint or face (the prompt is driven with the PIN), BIOMETRIC_STRONG on any phone,
# a key invalidated by a new fingerprint, vendor Keystore behaviour, the app switcher card of a real phone, any real phone.
#
# What `tls` does (it starts like `vault`: emulator, debug APK, fresh install) is run the steps of the debug-only self-test that
# use the two real network clients of the core, the WebDAV client of the sync and the client of the AI chat, which both take their
# trust decisions from the Android system trust store through the platform certificate verifier. The script starts a throwaway TLS
# server on the Mac with `openssl s_server`: a self-signed certificate made for this run in a private temporary folder, the
# server bound to the loopback address of the Mac and reached from the emulator at its own 127.0.0.1:8443 through `adb reverse`
# (removed at every way out, like the folder). The emulator's name for the Mac, 10.0.2.2, is not used for this: it is a
# local-network address, which an app that targets Android 17 may not reach without a runtime permission this app does not ask
# for. One line per check:
#   a. `tls-untrusted`: both clients request the server and both are refused with an error that names the certificate; the
#      server saw the connection attempts (its log), so the refusal is a verdict on the certificate and not a missing route;
#   b. `tls-public`: both clients request https://example.com/ and both get an HTTP-level answer, so the verifier accepts what the
#      system trusts (the check is skipped, and said to be, when the Mac cannot connect to that site: a skip is never reported as ok);
#      `tls-public-crl`: both clients request https://letsencrypt.org/, whose leaf names a revocation list and no OCSP responder, and
#      both get an HTTP-level answer (skipped, and said to be, when the Mac cannot connect to that site);
#   c. a PIN is set (the script clears it again at every way out) and the first unlock makes a protected vault; the sync is saved
#      through the real path, which is refused as a certificate error and keeps nothing, and the account a successful save would
#      have left is put in place; the app is stopped;
#   d. after the restart the vault is locked: the sync state is `paused`, with no error text, and the server's log has no new
#      connection since the restart;
#   e. the unlock (the system prompt, the PIN) starts one run, which reaches the server's TLS handshake, where the certificate is
#      refused: the state is `error` with a text that names the certificate (not a missing secret, and never `idle`), and the
#      server's log shows the connection attempt;
#   f. the canary secret, used as the sync's password and passphrase, is searched for in the app's files, the log, the process
#      environment and the argument lists of all processes: in none of them.
# What it does NOT prove: any real phone or other Android version than the image run; other trust stores, user-installed
# certificate authorities, proxies and TLS inspection, captive portals, certificate pinning, revocation and mobile networks; a real
# WebDAV server or a real AI provider.
#
# What `handover` does (it starts like `vault`: emulator, debug APK, fresh install; no shell is waited for) is hand single files over
# through the real document dialog of the image, which the script drives with uiautomator: it dumps the screen, finds a node by its
# exact text, content description or resource id (the parser is proved without an emulator by scripts/test-android-scripts.sh), and
# taps its centre. A step of the debug-only self-test opens the dialog; the script waits for the focused window of the documents
# app, taps, and reads the line the step logs. The files are pushed to the shared Download folder first and removed again at every way
# out, on the emulator and on the Mac. One line per check:
#   a. an open: a pushed file of 1 MiB (random bytes made for this run) is chosen in the dialog and the host reports it copied, with
#      the name and the size;
#   b. the copy in the shell's `home/handover` folder has the SHA-256 of the source;
#   c. the copy has mode -rw------- and no staging file is left in the folder;
#   d. a second copy of the same file is numbered (`-2`), has the same checksum, and the first copy is unchanged;
#   e. the dialog dismissed with Back is `cancelled` and the folder is exactly as before;
#   f. a file of 300 MiB (made on the emulator with truncate) is refused as `too_large` with its name, and nothing new is in the folder;
#   g. a file whose name has a space and a letter outside ASCII is copied in with the cleaned name the host chose (printed as seen);
#   h. a copy out: a fixed 4 KiB pattern is written to the shell's folder, the create dialog is answered with its Save button, and the
#      file the script pulls from the Download folder has the pattern's SHA-256 and the size.
# A check that cannot be driven (the file is not in view after three tries, a button is not found) ends `not run` with the reason and
# is never printed as ok. What it does NOT prove: another provider than the system's own (a cloud drive, a USB stick, an SD card,
# another app) which may report no or a wrong size, a revoked document, huge files on a phone, the dialogs of other Android
# versions and skins, and any real phone.
#
# What `clipboard` does (same start as `handover`) is run the debug-only step that writes the fixed test text through the app's
# clipboard path, reads it back, tries a text over the 512 KiB bound (which must be refused while the first text stays), and reports
# whether the clip carries the sensitive mark, which the system knows from Android 13 on: the script requires it from API 33 and
# requires its absence below. The clipboard of the system is then listed with `dumpsys clipboard` for information only (what the
# image shows there is printed, and is not a pass condition). What it does NOT prove: the clipboard strips of third party
# keyboards, the clipboard managers of phone makers, multi-window and foldable focus rules, and any real phone.
#
# What `opener` does (same start as `handover`; it is not part of `all` or `matrix`, because it disables packages of the image) is run the
# two debug-only steps of the link opener, one line per check. The opener is the host's own, over the real plugin, the one the sign-in
# uses:
#   a. `open-link` hands https://example.com/ to the system from a thread of its own and answers `opened` within five seconds, and the
#      activity in front afterwards (read with `dumpsys activity activities`) belongs to another package than the app: a browser started;
#   b. `open-link-refused` calls the plugin's `openLink` directly, past the host's checks on purpose, with an `intent:` address, a
#      `javascript:` address, a `file:` address, one of 2049 characters, one with a blank and an upper-case `INTENT:` address; the plugin
#      must reject every one of them with its fixed word, and the activity in front is still the app's, so no activity was started;
#   c. every activity that resolves a browsable https view (`cmd package query-activities`) has its package disabled for the user
#      with `pm disable-user`, the query then finds none, and `open-link` answers `no_app` (the ActivityNotFoundException path);
#   d. every package the script disabled is enabled again, at every way out, and the run fails when `pm list packages -d` after it
#      differs from the list before it.
# A check that cannot be done (the image has no browser, a package cannot be disabled) ends `not run` with the reason and is never ok.
# What it does NOT prove: a real phone, a browser that a phone maker chose, the chooser or a default browser that a person set, a
# mail app for `mailto`, an address that a browser itself refuses, and any image but the one run.
#
# Environment: HOLZWAVE_EMULATOR_PORT (default 5554) picks the emulator; HOLZWAVE_E2E_SKIP_BUILD=1 reuses the debug APK that
# is already built (for a repeated run).
#
# Exit status: 0 and the last line `e2e $SECTION: ok`; 1 a check failed; 2 a missing tool or a wrong argument. Everything it
# started is stopped and every temporary file removed on every way out.

SECTION=${1:-}
PKG=ch.holzcloud.holzwave.debug
ACTIVITY=ch.holzcloud.holzwave.MainActivity
PORT=${HOLZWAVE_EMULATOR_PORT:-5554}

here=$(cd "$(dirname "$0")" && pwd -P)
cd "$here/.." || exit 2
. scripts/android-env.sh

SERIAL=emulator-$PORT
export ANDROID_SERIAL=$SERIAL
. scripts/android-adb.sh

# The profile of the emulator for `all` and `matrix` (see scripts/android-emulator.sh); the single sections run on the emulator that
# is up, whatever its profile.
PROFILE=${2:-}

case "$SECTION" in
    floor | tracer | service | vault | tls | handover | clipboard | opener | touch | ssh | pagesize | release | all | matrix) ;;
    *)
        echo "usage: sh scripts/android-e2e.sh tracer|service|vault|tls|handover|clipboard|opener|touch|ssh|pagesize|floor|release|all [profile]|matrix" >&2
        exit 2
        ;;
esac
adb_serial_ok || {
    echo "e2e $SECTION: refused: HOLZWAVE_EMULATOR_PORT '$PORT' is not a number" >&2
    exit 2
}
for tool in adb emulator; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "e2e $SECTION: $tool is missing: run . scripts/android-env.sh && sh scripts/android-env-check.sh" >&2
        exit 2
    fi
done

tmp=$(mktemp -d "${TMPDIR:-/tmp}/holzwave-e2e.XXXXXX") || exit 2
started_emulator=
cleanup() {
    # The screen lock that this script set is taken off again while the emulator is still there, and never one it did not set.
    if [ -n "$pin_set" ]; then
        adb -s "$SERIAL" shell locksettings clear --old "$PIN" >/dev/null 2>&1
    fi
    [ -n "$rooted" ] && adb -s "$SERIAL" unroot >/dev/null 2>&1
    # The canary the self-test wrote into the debug app's private folder is removed with the rest of what the run left.
    { [ "$SECTION" = vault ] || [ "$SECTION" = tls ]; } && adb -s "$SERIAL" shell run-as "$PKG" rm -f selftest-canary >/dev/null 2>&1
    # The files the handover section pushed to or made in the shared Download folder of the emulator (they all start with `hw-`), and
    # what it copied into the app's own folders. The Mac side is in $tmp, which is removed below.
    if [ "$SECTION" = handover ]; then
        adbd shell "rm -f /sdcard/Download/hw-* '/sdcard/Download/hw späce.bin' '/sdcard/Download/hw-out-test (1).bin'" >/dev/null 2>&1
        adbd shell run-as "$PKG" sh -c "'rm -f home/handover/hw-* home/handover/hw\ * home/hw-out-test.bin'" >/dev/null 2>&1
    fi
    # The touch section's two changes of the emulator: the screen size and density, and the WebView's command line file.
    if [ "$SECTION" = touch ]; then
        adbd shell wm size reset >/dev/null 2>&1
        adbd shell wm density reset >/dev/null 2>&1
        adbd shell rm -f /data/local/tmp/webview-command-line >/dev/null 2>&1
        [ -n "$devtools_port" ] && adbd forward --remove "tcp:$devtools_port" >/dev/null 2>&1
        adbd shell am force-stop "$PKG" >/dev/null 2>&1
    fi
    # The floor section's forward to the WebView's DevTools socket.
    [ "$SECTION" = floor ] && [ -n "$devtools_port" ] && adbd forward --remove "tcp:$devtools_port" >/dev/null 2>&1
    # The service section's one change of a system setting (the font scale, which makes the system relaunch the window) is put back.
    [ -n "$font_changed" ] && adbd shell settings put system font_scale 1.0 >/dev/null 2>&1
    # The throwaway SSH server of the ssh section, its forward, and the sealed key (and the passphrase file, if a step did not already
    # remove it) in the app's private folder.
    if [ "$SECTION" = ssh ]; then
        [ -n "$ssh_reversed" ] && adbd reverse --remove "tcp:$ssh_reversed" >/dev/null 2>&1
        adbd shell run-as "$PKG" rm -f selftest-ssh-key selftest-ssh-pass >/dev/null 2>&1
    fi
    if [ -n "$ssh_dir" ]; then
        sh scripts/android-ssh-server.sh stop "$ssh_dir" >/dev/null 2>&1
        ssh_dir=
    fi
    # The opener section's disabled packages are enabled again first, every one the script named before it disabled it, while the
    # emulator is still there. A package that is already enabled is not changed by `pm enable`.
    if [ -n "$opener_list" ] && [ -r "$opener_list" ]; then
        while IFS= read -r opener_pkg; do
            [ -n "$opener_pkg" ] && adbd shell pm enable --user 0 "$opener_pkg" >/dev/null 2>&1
        done <"$opener_list"
    fi
    # The throwaway TLS server of the tls section; its certificate and key are in $tmp, which is removed below.
    [ -n "$reversed" ] && adb -s "$SERIAL" reverse --remove tcp:8443 >/dev/null 2>&1
    if [ -n "$server_pid" ]; then
        kill "$server_pid" >/dev/null 2>&1
        wait "$server_pid" 2>/dev/null
    fi
    # The three files and the app's own process are cleaned while the emulator is still there.
    if [ -n "$HOMEREL" ]; then
        adb -s "$SERIAL" shell run-as "$PKG" rm -f "$HOMEREL/e2e-pwd" "$HOMEREL/e2e-echo" "$HOMEREL/e2e-sh" "$HOMEREL/e2e-bg" >/dev/null 2>&1
        adb -s "$SERIAL" shell run-as "$PKG" rmdir "$HOMEREL/e2e-cwd" >/dev/null 2>&1
    fi
    # The release section's signed copy (in $tmp, removed below) and its install.
    [ -n "$release_installed" ] && adb -s "$SERIAL" uninstall ch.holzcloud.holzwave >/dev/null 2>&1
    [ -n "$started_emulator" ] && sh scripts/android-emulator.sh stop >/dev/null 2>&1
    rm -rf "$tmp"
}
HOMEREL=
release_installed=
devtools_port=
font_changed=
stop_all_driven=
pin_set=
rooted=
server_pid=
reversed=
ssh_dir=
ssh_reversed=
opener_list=
PIN=1234
trap cleanup EXIT HUP INT TERM

fails=0
# report <section> <description> <ok|not-run|FAIL> <reason>: the line scripts/android-e2e-summary.sh tabulates, five fields separated by
# tabs. A run that `all` or `matrix` started names a file in HOLZWAVE_E2E_RESULTS and the line goes there; a single section prints it
# to the standard output, after the human line. Tabs and line breaks in the text are spaces, and the reason is cut at 300 characters.
report() {
    f1=$(printf '%s' "$1" | tr '\t\r\n' '   ')
    f2=$(printf '%s' "$2" | tr '\t\r\n' '   ')
    f4=$(printf '%s' "$4" | tr '\t\r\n' '   ' | cut -c1-300)
    rline=$(printf 'result\t%s\t%s\t%s\t%s' "$f1" "$f2" "$3" "$f4")
    if [ -n "${HOLZWAVE_E2E_RESULTS:-}" ]; then
        printf '%s\n' "$rline" >>"$HOLZWAVE_E2E_RESULTS"
    else
        printf '%s\n' "$rline"
    fi
}
check() { # <description> <ok|bad> [detail]
    if [ "$2" = ok ]; then
        echo "e2e $SECTION: ok   $1"
        report "$SECTION" "$1" ok ""
    else
        echo "e2e $SECTION: FAIL $1 ${3:+($3)}" >&2
        report "$SECTION" "$1" FAIL "${3:-}"
        fails=$((fails + 1))
    fi
}
die() { # <message>: a step that cannot continue
    echo "e2e $SECTION: FAIL $1" >&2
    report "$SECTION" "the section could continue" FAIL "$1"
    exit 1
}
# on the device, as the app: run-as runs the command as the app's own user, in its data folder. `adb shell` hands one string to
# the shell of the device, so the whole command is one argument and its own quotes are written for that shell.
as_app() { adbd shell "run-as $PKG $*" | tr -d '\r'; }

# The centre of the first node of a `uiautomator dump` (the file $1) whose text or content description is exactly $2, or, when $2
# starts with `id:`, whose resource id is the rest. Prints `x y` and returns 0; prints nothing and returns 1 when there is no node
# with bounds that match (the caller then says `not run`, never ok). The dump writes one `<node .../>` per element with its
# attributes in double quotes, the five predefined entities and `&#10;` for a line break in a value, and bounds as `[x1,y1][x2,y2]`.
# Entities that stand for a character outside ASCII are not decoded (the dump writes such text as it is, in UTF-8). The first match
# in the file wins. This is the whole parser the dialog driver relies on; it is tested without an emulator.
ui_center() {
    [ -r "$1" ] && [ -n "$2" ] && [ "$2" != "id:" ] || return 1
    awk -v want="$2" '
        function unesc(s) {
            gsub(/&lt;/, "<", s); gsub(/&gt;/, ">", s); gsub(/&quot;/, "\"", s); gsub(/&apos;/, "\047", s)
            gsub(/&#10;/, "\n", s); gsub(/&#13;/, "\r", s); gsub(/&#9;/, "\t", s)
            gsub(/&amp;/, "\\&", s)
            return s
        }
        function attr(node, name,    key, at) {
            key = " " name "=\""
            at = index(node, key)
            if (at == 0) return "\001"
            node = substr(node, at + length(key))
            return unesc(substr(node, 1, index(node, "\"") - 1))
        }
        BEGIN { RS = "<"; byid = (substr(want, 1, 3) == "id:"); if (byid) want = substr(want, 4) }
        {
            b = attr($0, "bounds")
            if (b == "\001") next
            if (byid) hit = (attr($0, "resource-id") == want)
            else hit = (attr($0, "text") == want || attr($0, "content-desc") == want)
            if (!hit) next
            if (!match(b, /^\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]$/)) next
            gsub(/\[|\]/, " ", b); gsub(/,/, " ", b)
            split(b, p, " ")
            printf "%d %d\n", int((p[1] + p[3]) / 2), int((p[2] + p[4]) / 2)
            found = 1
            exit
        }
        END { exit found ? 0 : 1 }
    ' "$1"
}

# UI driving: a dump that cannot be read is tried again, and a dump that still cannot be read is a node that is not found.
ui_dump() { # <file>
    tries=0
    while [ "$tries" -lt 3 ]; do
        adbd shell uiautomator dump /sdcard/hw-ui.xml >/dev/null 2>&1
        adbd exec-out cat /sdcard/hw-ui.xml >"$1" 2>/dev/null
        adbd shell rm -f /sdcard/hw-ui.xml >/dev/null 2>&1
        grep -q '<hierarchy' "$1" 2>/dev/null && return 0
        tries=$((tries + 1))
        sleep 1
    done
    : >"$1"
    return 1
}
ui_tap_text() { # <text, or id:resource-id>: tap the centre of the first node that matches; 1 when there is none
    ui_dump "$tmp/hw-ui.xml" || return 1
    xy=$(ui_center "$tmp/hw-ui.xml" "$1") || return 1
    set -- $xy
    adbd shell input tap "$1" "$2"
}

# ---- all and matrix: the sections one after the other, each on the emulator that is up, and one table of what they said ----------
# `all [profile]` runs floor, tracer, service, vault, tls, handover, clipboard, touch, ssh and pagesize on the emulator that is up (or
# one it starts for the profile and stops at the end). `matrix` runs `all` on the newest image, then floor and vault on the Android 12
# image, then floor, tracer, service and pagesize on the 16 KB page image, one emulator at a time, each stopped before the next
# starts. The Android 12 image's WebView (91) is below the floor of the page's boot check, so there the app shows only its notice:
# `floor` checks that notice, `vault` runs (its self-test is driven by intents and needs no page), and the sections that need the page
# (tracer, service and pagesize, which wait for the shell the page starts) are listed in its table as `not run` with that reason.
# Every section is a process of its own (the same script, one section), writes its result lines to a file, and the table
# of scripts/android-e2e-summary.sh is made from them: a section that ends with a non-zero status and no FAIL line of its own, or
# with no result line at all, is a FAIL here, because nothing that did not report is a pass. HOLZWAVE_E2E_SECTION_CMD names the
# command that runs one section (the stand-in tests put a fake there); HOLZWAVE_E2E_SKIP_BUILD=1 skips the one build at the start.
if [ "$SECTION" = all ] || [ "$SECTION" = matrix ]; then
    SECTION_CMD=${HOLZWAVE_E2E_SECTION_CMD:-sh scripts/android-e2e.sh}
    ALL_SECTIONS='floor tracer service vault tls handover clipboard touch ssh pagesize'
    tab=$(printf '\t')
    case "$PROFILE" in
        "" | api37 | api31 | 16k) ;;
        *)
            echo "e2e $SECTION: unknown profile '$PROFILE' (api37, api31 or 16k)" >&2
            exit 2
            ;;
    esac
    overall=0
    final_lines=
    if [ "${HOLZWAVE_E2E_SKIP_BUILD:-}" != 1 ]; then
        sh scripts/android-build.sh debug >"$tmp/build.log" 2>&1 || {
            tail -n 15 "$tmp/build.log" >&2
            die "the debug build failed"
        }
        echo "e2e $SECTION: the debug APK is built once; every section reuses it"
    fi
    # one_image <profile> <sections> [<sections not run> <reason>]: the emulator of the profile, the sections, the table, the emulator
    # stopped again. The sections not run are written into the table as `not run` with the reason, so the table names them.
    one_image() {
        prof=${1:-api37}
        secs=$2
        skipped_secs=${3:-}
        skipped_why=${4:-}
        results="$tmp/results-$prof"
        : >"$results"
        echo "e2e $SECTION: ==== image $prof: $secs ===="
        if adb devices 2>/dev/null | grep -q "^$SERIAL[[:space:]]*device"; then
            if [ "$SECTION" = matrix ]; then
                echo "e2e matrix: an emulator ($SERIAL) is already running; the matrix needs the images one at a time, so stop it first (sh scripts/android-emulator.sh stop)" >&2
                exit 2
            fi
            echo "e2e $SECTION: using the emulator that already runs ($SERIAL)"
        else
            if ! sh scripts/android-emulator.sh start "$prof"; then
                printf 'result\t%s\t%s\t%s\t%s\n' "$prof" "the emulator of the profile booted" FAIL "the start failed" >>"$results"
                sh scripts/android-e2e-summary.sh <"$results"
                overall=1
                final_lines="$final_lines
e2e $SECTION: $prof: FAIL (the emulator did not boot)"
                return 0
            fi
            started_emulator=1
        fi
        adb_require "e2e $SECTION"
        echo "e2e $SECTION: [$prof] image $(adbd shell getprop ro.build.fingerprint | tr -d '\r')"
        echo "e2e $SECTION: [$prof] Android $(adbd shell getprop ro.build.version.release | tr -d '\r'), API $(adbd shell getprop ro.build.version.sdk | tr -d '\r'), abi $(adbd shell getprop ro.product.cpu.abi | tr -d '\r'), page size $(adbd shell getconf PAGE_SIZE | tr -d '\r')"
        echo "e2e $SECTION: [$prof] webview $(adbd shell dumpsys webviewupdate | tr -d '\r' | grep -E 'Current WebView package|Current WebView provider' | head -n 1 | sed 's/^ *//')"
        for sec in $secs; do
            echo "e2e $SECTION: [$prof] ---- section $sec ----"
            HOLZWAVE_E2E_SKIP_BUILD=1 HOLZWAVE_E2E_RESULTS="$results" $SECTION_CMD "$sec"
            rc=$?
            seen=$(grep -c "^result$tab$sec$tab" "$results")
            bad=$(grep -c "^result$tab$sec$tab.*${tab}FAIL$tab" "$results")
            if [ "$rc" -ne 0 ] && [ "$bad" -eq 0 ]; then
                printf 'result\t%s\t%s\t%s\t%s\n' "$sec" "the section ended well" FAIL "exit status $rc and no failed check of its own" >>"$results"
            elif [ "$rc" -eq 0 ] && [ "$seen" -eq 0 ]; then
                printf 'result\t%s\t%s\t%s\t%s\n' "$sec" "the section reported a result" FAIL "it ended with status 0 and printed no result line" >>"$results"
            fi
        done
        for sec in $skipped_secs; do
            echo "e2e $SECTION: [$prof] ---- section $sec: not run ($skipped_why) ----"
            printf 'result\t%s\t%s\t%s\t%s\n' "$sec" "the section on this image" not-run "$skipped_why" >>"$results"
        done
        echo "e2e $SECTION: [$prof] ---- table ----"
        sh scripts/android-e2e-summary.sh <"$results"
        status=$?
        last=$(sh scripts/android-e2e-summary.sh <"$results" 2>/dev/null | tail -n 1)
        [ "$status" -eq 0 ] || overall=1
        final_lines="$final_lines
e2e $SECTION: $prof: ${last#e2e summary: }"
        if [ -n "$started_emulator" ]; then
            sh scripts/android-emulator.sh stop "$prof" >/dev/null 2>&1
            started_emulator=
        fi
    }
    if [ "$SECTION" = matrix ]; then
        one_image api37 "$ALL_SECTIONS"
        one_image api31 'floor vault' 'tracer service pagesize' 'WebView 91 is below the floor'
        one_image 16k 'floor tracer service pagesize'
        echo "e2e matrix: result per image:$final_lines"
    else
        one_image "${PROFILE:-api37}" "$ALL_SECTIONS"
        echo "e2e all: result:$final_lines"
    fi
    if [ "$overall" -ne 0 ]; then
        echo "e2e $SECTION: FAIL (see the table)" >&2
        exit 1
    fi
    echo "e2e $SECTION: ok"
    exit 0
fi

start_time=$(date +%s)

# 1. the emulator, the build, the install
if adb devices 2>/dev/null | grep -q "^$SERIAL[[:space:]]*device"; then
    echo "e2e $SECTION: using the emulator that already runs ($SERIAL)"
else
    sh scripts/android-emulator.sh start || die "the emulator did not boot"
    started_emulator=1
fi
adb_require "e2e $SECTION"
echo "e2e $SECTION: image $(adbd shell getprop ro.build.fingerprint | tr -d '\r')"
echo "e2e $SECTION: api $(adbd shell getprop ro.build.version.sdk | tr -d '\r'), abi $(adbd shell getprop ro.product.cpu.abi | tr -d '\r')"
abi=$(adbd shell getprop ro.product.cpu.abi | tr -d '\r')
[ "$abi" = arm64-v8a ] || die "the device is $abi, not arm64-v8a: only arm64 emulators are used"

# ---- the release section: the minified release, a signed COPY, on the emulator -------------------------------------------------
# The release APK is unsigned and cannot be installed. To see that the R8-minified build still starts, the section signs a COPY of it in
# its private temporary folder with the Android SDK's public debug key (~/.android/debug.keystore, alias androiddebugkey, password
# android: the key every SDK makes for debug builds, never a distribution key; the section never makes a key and refuses to run
# without that file), installs the copy, and checks, one line each: the original is unsigned and passes the APK check; the app starts
# with no crash; a first shell (`sh -l`, a child of the app) opens; on Android 13 and later the system's notification dialog shows once at
# the first session and Allow is tapped; the foreground service runs with its notification; a command typed with the input command
# (`sleep 3917`) becomes a child of that shell; and at the end the original's SHA-256 is unchanged and it is still unsigned. The app is
# uninstalled and the copy removed on every way out. HOLZWAVE_E2E_SKIP_BUILD=1 reuses the release APK that is already built;
# HOLZWAVE_E2E_RELEASE_APK names another unsigned release APK. What it does NOT prove: the tracer, vault, tls and ssh steps (the
# self-test that drives them is not in a release build), a distribution key, any real phone.
if [ "$SECTION" = release ]; then
    RPKG=ch.holzcloud.holzwave
    notrun=0
    skipped() {
        echo "e2e $SECTION: not run $1 ($2)"
        report "$SECTION" "$1" not-run "$2"
        notrun=$((notrun + 1))
    }
    wait_until() { # <seconds> <command...>
        limit=$1
        shift
        waited=0
        while [ "$waited" -lt "$limit" ]; do
            if "$@"; then return 0; fi
            sleep 1
            waited=$((waited + 1))
        done
        return 1
    }
    sdk=$(adbd shell getprop ro.build.version.sdk | tr -d '\r')
    signer="$ANDROID_HOME/build-tools/$HOLZWAVE_BUILD_TOOLS/apksigner"
    ks="$HOME/.android/debug.keystore"
    [ -x "$signer" ] || die "apksigner of build-tools $HOLZWAVE_BUILD_TOOLS is missing at $signer"
    [ -f "$ks" ] || die "the SDK's debug key is missing at ~/.android/debug.keystore (any debug build makes it); this script never makes a key"
    rapk=${HOLZWAVE_E2E_RELEASE_APK:-}
    if [ -z "$rapk" ]; then
        if [ "${HOLZWAVE_E2E_SKIP_BUILD:-}" = 1 ]; then
            for candidate in app/src-tauri/gen/android/app/build/outputs/apk/universal/release/*.apk; do
                [ -f "$candidate" ] && rapk=$candidate
            done
        else
            rapk=$(sh scripts/android-build.sh release | tail -n 1) || die "the release build failed"
        fi
    fi
    [ -f "$rapk" ] || die "no release APK ('$rapk')"
    case "$rapk" in
        *unsigned*) ;;
        *) die "the release APK '$rapk' is not named unsigned: this section only signs a copy of an unsigned build" ;;
    esac
    echo "e2e release: apk $rapk"
    sum() { shasum -a 256 "$1" | awk '{ print $1 }'; }
    before=$(sum "$rapk")
    if "$signer" verify "$rapk" >/dev/null 2>&1; then
        check "the original release APK is unsigned" bad "the verify of build-tools accepted it"
    else
        check "the original release APK is unsigned (the verify of build-tools refuses it)" ok
    fi
    if sh scripts/android-apk-check.sh "$rapk" release >"$tmp/apk-check.log" 2>&1; then
        check "the original passes the APK check as a release" ok
    else
        check "the original passes the APK check as a release" bad "$(tail -n 3 "$tmp/apk-check.log")"
    fi
    cp "$rapk" "$tmp/release-copy.apk" || die "the copy could not be made"
    "$signer" sign --ks "$ks" --ks-key-alias androiddebugkey --ks-pass pass:android --key-pass pass:android \
        --out "$tmp/release-signed.apk" "$tmp/release-copy.apk" >"$tmp/sign.log" 2>&1 \
        || die "the copy could not be signed with the debug key: $(tail -n 2 "$tmp/sign.log")"
    rm -f "$tmp/release-copy.apk"
    adbd uninstall "$RPKG" >/dev/null 2>&1
    release_installed=1
    adbd install "$tmp/release-signed.apk" >"$tmp/install.log" 2>&1 || die "the signed copy did not install: $(tail -n 2 "$tmp/install.log")"
    check "the copy signed with the SDK's debug key installs" ok

    adbd logcat -c >/dev/null 2>&1
    adbd shell am start -W -n "$RPKG/$ACTIVITY" >"$tmp/start.txt" 2>&1 || die "the activity did not start: $(cat "$tmp/start.txt")"
    rpid() { adbd shell pidof "$RPKG" | tr -d '\r'; }
    dialog_up() { adbd shell dumpsys window | grep mCurrentFocus | grep -q GrantPermissionsActivity; }
    app_front() { adbd shell dumpsys window | grep mCurrentFocus | grep -q "$RPKG/$ACTIVITY"; }
    # the shell: a process whose parent is the app and whose argument list is `sh -l`
    shell_pid() {
        app=$(rpid)
        [ -n "$app" ] || return 1
        adbd shell ps -A -o PID,PPID,ARGS | tr -d '\r' | awk -v app="$app" '$2 == app && $3 ~ /(^|\/)sh$/ && $4 == "-l" { print $1; exit }'
    }
    have_shell() { [ -n "$(shell_pid)" ]; }
    if [ "$sdk" -ge 33 ]; then
        if wait_until 90 dialog_up; then
            check "the first session shows the system's notification dialog" ok
            if ui_tap_text "id:com.android.permissioncontroller:id/permission_allow_button"; then
                check "Allow is tapped in the dialog" ok
            else
                skipped "Allow in the notification dialog" "the button was not found in the uiautomator dump"
            fi
        else
            check "the first session shows the system's notification dialog" bad "no GrantPermissionsActivity in front within 90 s"
        fi
    else
        skipped "the system's notification dialog" "Android 12 (API $sdk) has no runtime notification permission"
    fi
    wait_until 60 app_front && [ -n "$(rpid)" ] && check "the minified app runs with its window in front (pid $(rpid))" ok \
        || check "the minified app runs with its window in front" bad "$(adbd shell dumpsys window | grep mCurrentFocus | tr -d '\r')"
    if wait_until 120 have_shell; then
        spid=$(shell_pid)
        check "a first shell opened: 'sh -l' (pid $spid) is a child of the app" ok
    else
        spid=
        check "a first shell opened: 'sh -l' is a child of the app" bad "$(adbd shell ps -A -o PID,PPID,ARGS | tr -d '\r' | awk -v app="$(rpid)" '$2 == app' | head -n 5)"
    fi
    service_up() { adbd shell dumpsys activity services "$RPKG" | tr -d '\r' | awk '/ServiceRecord\{/ { on = ($0 ~ /HolzwaveService/) } on' | grep -q 'isForeground=true'; }
    wait_until 60 service_up && check "HolzwaveService runs as a foreground service" ok || check "HolzwaveService runs as a foreground service" bad
    note_up() { adbd shell dumpsys notification --noredact | tr -d '\r' | awk -v pkg="pkg=$RPKG " '/NotificationRecord\(/ { on = (index($0, pkg) > 0) } on' | grep -q 'android.title=String (holzWave is running)'; }
    wait_until 20 note_up && check "its notification 'holzWave is running' is posted" ok || check "its notification 'holzWave is running' is posted" bad
    if [ -n "$spid" ]; then
        size=$(adbd shell wm size | tr -d '\r' | sed -n 's/.*: *\([0-9]*\)x\([0-9]*\).*/\1 \2/p' | tail -n 1)
        width=${size% *}
        height=${size#* }
        adbd shell input tap $((width / 2)) $((height / 3))
        sleep 4
        adbd shell "input text 'sleep%s3917'"
        sleep 1
        adbd shell input keyevent 66
        typed() { adbd shell ps -A -o PID,PPID,ARGS | tr -d '\r' | awk -v sh="$spid" '$2 == sh && $3 ~ /sleep$/ && $4 == "3917"' | grep -q .; }
        wait_until 20 typed && check "a typed command ('sleep 3917') runs as a child of that shell" ok \
            || check "a typed command ('sleep 3917') runs as a child of that shell" bad "no such child of $spid"
    else
        skipped "a typed command runs as a child of the shell" "there is no shell to type into"
    fi
    adbd logcat -d 2>/dev/null | grep -q 'FATAL EXCEPTION' && check "the log shows no crash" bad "a FATAL EXCEPTION is in the log" || check "the log shows no crash" ok
    adbd uninstall "$RPKG" >/dev/null 2>&1 && release_installed=
    rm -f "$tmp/release-signed.apk"
    after=$(sum "$rapk")
    [ "$after" = "$before" ] && check "the original's SHA-256 is unchanged ($before)" ok || check "the original's SHA-256 is unchanged" bad "$before before, $after after"
    "$signer" verify "$rapk" >/dev/null 2>&1 && check "the original is still unsigned" bad "the verify of build-tools accepts it now" \
        || check "the original is still unsigned" ok
    end_time=$(date +%s)
    echo "e2e $SECTION: $((end_time - start_time)) s"
    if [ "$fails" -ne 0 ]; then
        echo "e2e $SECTION: $fails check(s) failed" >&2
        exit 1
    fi
    [ "$notrun" -ne 0 ] && echo "e2e $SECTION: ok ($notrun check(s) not run, named above)" || echo "e2e $SECTION: ok"
    exit 0
fi

apk=
if [ "${HOLZWAVE_E2E_SKIP_BUILD:-}" = 1 ]; then
    for candidate in app/src-tauri/gen/android/app/build/outputs/apk/universal/debug/*.apk; do
        [ -f "$candidate" ] && apk=$candidate
    done
else
    apk=$(sh scripts/android-build.sh debug | tail -n 1) || die "the debug build failed"
fi
[ -f "$apk" ] || die "no debug APK ($apk)"
echo "e2e $SECTION: apk $apk"
adbd uninstall "$PKG" >/dev/null 2>&1
sh scripts/android-emulator.sh install "$apk" || die "the install failed"
# The permission of the notification is granted for the run (Android 13 and later), in both sections: without it the app asks
# at the first start of a session, and the system's dialog would take the keys of the tracer. The service section drives the
# dialog itself at its end.
# (Android 12 and 12L have no such permission: nothing to grant.)
if [ "$(adbd shell getprop ro.build.version.sdk | tr -d '\r')" -ge 33 ]; then
    adbd shell pm grant "$PKG" android.permission.POST_NOTIFICATIONS || die "the notification permission could not be granted"
fi

if [ "$SECTION" != vault ] && [ "$SECTION" != tls ] && [ "$SECTION" != handover ] && [ "$SECTION" != clipboard ] && [ "$SECTION" != opener ] && [ "$SECTION" != ssh ] \
    && [ "$SECTION" != floor ]; then
# 2. start the app and wait for its window
# The touch section reads the page through uiautomator. A WebView hands its content to the accessibility tree only when it is asked to,
# which this debug-image-only file does for the next start of the WebView (the file is read because the image is a userdebug build;
# it is removed again when the section ends, whichever way).
if [ "$SECTION" = touch ]; then
    adbd shell "echo '_ --force-renderer-accessibility' > /data/local/tmp/webview-command-line; chmod 644 /data/local/tmp/webview-command-line" \
        || die "the WebView command line file could not be written"
    adbd shell am force-stop "$PKG" >/dev/null 2>&1
fi
adbd logcat -c >/dev/null 2>&1
# The activity manager of an emulator that has just finished another section may answer a start with a broken pipe once (the system
# process was busy); the start is tried again, at most three times, five seconds apart, and the last answer is the error.
start_tries=0
until adbd shell am start -W -n "$PKG/$ACTIVITY" >"$tmp/start.txt" 2>&1 && ! grep -qE 'Failure calling service|Error type|Exception' "$tmp/start.txt"; do
    start_tries=$((start_tries + 1))
    [ "$start_tries" -lt 3 ] || die "the activity did not start: $(cat "$tmp/start.txt")"
    sleep 5
done
waited=0
focused=
while [ "$waited" -lt 90 ]; do
    pid=$(adbd shell pidof "$PKG" | tr -d '\r')
    if [ -n "$pid" ] && adbd shell dumpsys window 2>/dev/null | grep -E 'mCurrentFocus|mFocusedApp' | grep -q "$PKG"; then
        focused=1
        break
    fi
    sleep 2
    waited=$((waited + 2))
done
[ -n "$focused" ] || die "the app has no process or no focused window after 90 s"
check "the app's process $pid exists and its window has the focus" ok
adbd exec-out screencap -p >"$tmp/first.png" 2>/dev/null
echo "e2e $SECTION: first screenshot $(wc -c <"$tmp/first.png" | tr -d ' ') bytes (removed at the end)"
echo "e2e $SECTION: webview $(adbd shell dumpsys webviewupdate | tr -d '\r' | grep -E 'Current WebView package|Current WebView provider' | head -n 1 | sed 's/^ *//')"

# 3. the page loaded and started a pane: a shell process of the app
waited=0
shell_up=
while [ "$waited" -lt 120 ]; do
    if as_app ps -A | grep -qw sh; then
        shell_up=1
        break
    fi
    sleep 2
    waited=$((waited + 2))
done
if [ -z "$shell_up" ]; then
    echo "e2e $SECTION: log of the app follows" >&2
    adbd logcat -d -t 80 2>/dev/null | grep -iE "holzwave|chromium|tauri|RustStdoutStderr|FATAL" | tail -n 40 >&2
    die "no shell of the app after 120 s: the page did not load or no pane started"
fi
check "the page started a pane: the app has a shell process" ok
sleep 3
fi

if [ "$SECTION" = tracer ]; then
    # 4. focus the pane and type
    size=$(adbd shell wm size | tr -d '\r' | sed -n 's/.*: *\([0-9]*\)x\([0-9]*\).*/\1 \2/p' | tail -n 1)
    width=${size% *}
    height=${size#* }
    [ -n "$width" ] && [ -n "$height" ] || die "cannot read the screen size"
    adbd shell input tap $((width / 2)) $((height / 2))
    sleep 4 # the tap focuses the pane's input and opens the soft keyboard; keys sent before it is up are lost
    type_line() { # <text with %s for a space>: type it, then press Enter (keyevent 66)
        adbd shell "input text '$1'"
        sleep 1
        adbd shell input keyevent 66
        sleep 2
    }
    type_line 'pwd>e2e-pwd'
    type_line 'echo%shello>e2e-echo'
    type_line 'readlink%s/proc/$$/exe>e2e-sh'

    # 5. read back
    HOMEREL=$(as_app 'find . -maxdepth 3 -type d -name home' | head -n 1 | sed 's|^\./||')
    if [ -z "$HOMEREL" ]; then
        die "the app made no folder named home inside its private storage"
    fi
    # The shell prints /data/data/<id>/home where run-as resolves /data/user/0/<id>/home: two names for one folder, so the two are
    # compared by device and inode number, not by text.
    expected=$(as_app "sh -c 'cd $HOMEREL && pwd -P'")
    expected_id=$(as_app "stat -c %d:%i $HOMEREL")
    check "the shell's folder $expected is inside the app's private storage" ok

    waited=0
    while [ "$waited" -lt 30 ]; do
        if as_app "ls $HOMEREL" | grep -q e2e-sh; then break; fi
        sleep 2
        waited=$((waited + 2))
    done
    got_pwd=$(as_app "cat $HOMEREL/e2e-pwd" | head -n 1)
    got_echo=$(as_app "cat $HOMEREL/e2e-echo" | head -n 1)
    got_sh=$(as_app "cat $HOMEREL/e2e-sh" | head -n 1)
    got_id=
    case "$got_pwd" in
        /*[\'\"\;\$\&\|\ ]* | "") ;;
        /*) got_id=$(as_app "stat -c %d:%i $got_pwd") ;;
    esac
    [ -n "$got_id" ] && [ "$got_id" = "$expected_id" ] && check "pwd is the shell's own folder $got_pwd" ok \
        || check "pwd is the shell's own folder" bad "wanted $expected, got '$got_pwd'"
    [ "$got_echo" = hello ] && check "a typed echo ran" ok || check "a typed echo ran" bad "wanted hello, got '$got_echo'"
    case "$got_sh" in
        /system/bin/*) check "the program is the system shell $got_sh" ok ;;
        *) check "the program is the system shell" bad "wanted a path under /system/bin/, got '$got_sh'" ;;
    esac

    # 6. the shell's directory as the core reads it on Android (process_cwd: the link /proc/<pid>/cwd, no OSC 7 from the system shell):
    # the shell changes into a new folder, and the session file the core writes (debounced) must name that folder for the pane.
    type_line 'mkdir%se2e-cwd'
    type_line 'cd%se2e-cwd'
    cwd_seen=
    waited=0
    while [ "$waited" -lt 40 ]; do
        session_file=$(as_app 'find . -maxdepth 4 -name session.json' | head -n 1 | sed 's|^\./||')
        if [ -n "$session_file" ] && as_app "cat $session_file" | grep -q '/home/e2e-cwd"'; then
            cwd_seen=1
            break
        fi
        sleep 2
        waited=$((waited + 2))
    done
    if [ -n "$cwd_seen" ]; then
        check "after cd the core reads the shell's new folder from /proc/<pid>/cwd: $session_file names $(as_app "cat $session_file" | grep -o '"[^"]*/home/e2e-cwd"' | head -n 1)" ok
    else
        check "after cd the core reads the shell's new folder from /proc/<pid>/cwd" bad "the session file ('${session_file:-none}') does not name .../home/e2e-cwd after 40 s: $(as_app "cat ${session_file:-/dev/null}" | head -c 300)"
    fi
fi

if [ "$SECTION" = pagesize ]; then
    notrun=0
    # The page size the kernel of this image reports, and the library the app loaded in its own process: a measured line, not a claim.
    page=$(adbd shell getconf PAGE_SIZE | tr -d '\r')
    avd_name=$(adbd emu avd name 2>/dev/null | tr -d '\r' | head -n 1)
    case "$avd_name" in
        *-16k) want_page=16384 ;;
        *) want_page=4096 ;;
    esac
    echo "e2e pagesize: the device reports a page size of $page bytes (virtual device '${avd_name:-unknown}', so $want_page is expected)"
    [ "$page" = "$want_page" ] && check "the page size is $want_page, as the image's profile says" ok || check "the page size is $want_page" bad "getconf PAGE_SIZE said '$page'"
    pid=$(adbd shell pidof "$PKG" | tr -d '\r')
    maps=$(as_app "cat /proc/$pid/maps" 2>/dev/null)
    # The library is stored uncompressed in the APK and mapped from it (extractNativeLibs is false, which is what lets a 16 KB device load
    # it), so its mappings carry the name of the APK, not of the library: the executable ones of the APK are the library's code.
    apk_maps=$(echo "$maps" | grep '/base\.apk$')
    exec_maps=$(echo "$apk_maps" | grep ' r-xp ')
    if [ -n "$exec_maps" ]; then
        check "the app's process executes code mapped straight from the APK (libholzwave_app_lib.so, the engine linked into it): $(echo "$exec_maps" | wc -l | tr -d ' ') executable mappings" ok
        # Every mapping of the APK starts on a page of the device, at a file offset that is a multiple of the page size.
        bad_map=0
        for entry in $(echo "$apk_maps" | awk '{ split($1, a, "-"); print a[1] ":" $3 }'); do
            start=${entry%:*}
            offset=${entry#*:}
            [ $(($(printf '%d' "0x$start") % page)) -eq 0 ] && [ $(($(printf '%d' "0x$offset") % page)) -eq 0 ] || bad_map=$((bad_map + 1))
        done
        [ "$bad_map" -eq 0 ] && check "every mapping of the APK starts on a $page byte page and at a file offset that is a multiple of it" ok \
            || check "every mapping of the APK starts on a $page byte page and at a multiple of it in the file" bad "$bad_map mappings do not"
    else
        check "the app's process executes code mapped from the APK (the library)" bad "no executable mapping of base.apk in /proc/$pid/maps (read with run-as)"
    fi
fi

if [ "$SECTION" = floor ]; then
    notrun=0
    # The floor the page's boot script holds. The APK carries the built copy of this file; the unit tests hold the two to one number.
    floor=$(sed -n 's/^ *var FLOOR = \([0-9][0-9]*\);.*/\1/p' app/src/floor.ts | head -n 1)
    [ -n "$floor" ] || die "app/src/floor.ts declares no FLOOR"
    command -v node >/dev/null 2>&1 || die "node is missing on the Mac: the page is read through the WebView's DevTools socket with it"
    echo "e2e floor: the boot check holds Android System WebView $floor or later"
    echo "e2e floor: webview $(adbd shell dumpsys webviewupdate | tr -d '\r' | grep -E 'Current WebView package|Current WebView provider' | head -n 1 | sed 's/^ *//')"
    # The app and its window; no shell is waited for, because below the floor the application never starts one. The start is tried
    # again after a broken pipe, as in the other sections.
    start_tries=0
    until adbd shell am start -W -n "$PKG/$ACTIVITY" >"$tmp/start.txt" 2>&1 && ! grep -qE 'Failure calling service|Error type|Exception' "$tmp/start.txt"; do
        start_tries=$((start_tries + 1))
        [ "$start_tries" -lt 3 ] || die "the activity did not start: $(cat "$tmp/start.txt")"
        sleep 5
    done
    waited=0
    focused=
    while [ "$waited" -lt 90 ]; do
        pid=$(adbd shell pidof "$PKG" | tr -d '\r')
        if [ -n "$pid" ] && adbd shell dumpsys window 2>/dev/null | grep -E 'mCurrentFocus|mFocusedApp' | grep -q "$PKG"; then
            focused=1
            break
        fi
        sleep 2
        waited=$((waited + 2))
    done
    [ -n "$focused" ] || die "the app has no process or no focused window after 90 s"
    check "the app's process $pid exists and its window has the focus" ok
    # The WebView's DevTools socket appears when the WebView is made; the forward is made in this shell, so the clean-up knows its port.
    waited=0
    sock=
    while [ "$waited" -lt 30 ]; do
        sock=$(adbd shell cat /proc/net/unix | tr -d '\r' | grep -o "webview_devtools_remote_$pid" | head -n 1)
        [ -n "$sock" ] && break
        sleep 1
        waited=$((waited + 1))
    done
    [ -n "$sock" ] || die "no DevTools socket of the app's WebView (pid $pid) after 30 s"
    devtools_port=$(adbd forward tcp:0 "localabstract:$sock" | tr -d '\r')
    case "$devtools_port" in "" | *[!0-9]*) devtools_port=; die "adb forward gave no port for the WebView's DevTools socket" ;; esac
    # The page, read until it has decided: the notice is drawn or the application drew its chrome (60 s at most). The expression is
    # written for the oldest WebView it meets (no optional chaining). Eight lines: the state, the version the user agent names (0 for
    # none), the label, the two lines of the notice, how many /main.js scripts were inserted, whether the application's root is
    # there, and whether the application drew its chrome (the phone's top strip or the window bar's content).
    cat >"$tmp/floor.mjs" <<'JS'
const port = process.argv[2];
const expr = `(function () {
  var text = function (s) { var e = document.querySelector(s); return e ? e.textContent : ""; };
  var lines = Array.prototype.map.call(document.querySelectorAll(".floor-line"), function (e) { return e.textContent; });
  var bar = document.getElementById("bar");
  var m = /\\bChrome\\/(\\d+)\\./.exec(navigator.userAgent);
  return JSON.stringify({ version: m ? Number(m[1]) : 0, label: text(".floor-label"), lines: lines,
    main: document.querySelectorAll('script[src="/main.js"]').length, app: document.getElementById("app") ? 1 : 0,
    chrome: (document.getElementById("phone-top") || (bar && bar.children.length > 0)) ? 1 : 0 });
})()`;
const deadline = Date.now() + 60000;
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
function evaluate(url) {
  return new Promise((resolve) => {
    const ws = new WebSocket(url);
    const timer = setTimeout(() => { try { ws.close(); } catch {} resolve(null); }, 10000);
    ws.onopen = () => ws.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression: expr, returnByValue: true } }));
    ws.onerror = () => { clearTimeout(timer); resolve(null); };
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id !== 1) return;
      clearTimeout(timer);
      ws.close();
      const v = d.result && d.result.result && d.result.result.value;
      resolve(v ? JSON.parse(v) : null);
    };
  });
}
let last = null;
while (Date.now() < deadline) {
  try {
    const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    const page = list.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
    if (page) last = await evaluate(page.webSocketDebuggerUrl);
  } catch {}
  if (last && (last.label || last.chrome)) break;
  await pause(1000);
}
if (!last) { console.log("none"); process.exit(1); }
const state = last.label ? "notice" : last.chrome ? "app" : "none";
const one = (s) => String(s || "").replace(/\s+/g, " ").trim();
console.log([state, last.version, one(last.label), one(last.lines[0]), one(last.lines[1]), last.main, last.app, last.chrome].join("\n"));
JS
    node "$tmp/floor.mjs" "$devtools_port" >"$tmp/floor.txt" 2>"$tmp/floor.err"
    line_of() { sed -n "${1}p" "$tmp/floor.txt"; }
    state=$(line_of 1)
    version=$(line_of 2)
    label=$(line_of 3)
    need=$(line_of 4)
    update=$(line_of 5)
    mains=$(line_of 6)
    root=$(line_of 7)
    chrome=$(line_of 8)
    echo "e2e floor: the page says: state '$state', WebView $version, label '$label', main.js scripts $mains, root $root, chrome $chrome"
    case "$version" in "" | *[!0-9]*) version= ;; esac
    if [ -z "$version" ] || [ "$state" = none ] || [ -z "$state" ]; then
        die "the page could not be read through the DevTools socket within 60 s: $(head -c 300 "$tmp/floor.err") $(head -c 200 "$tmp/floor.txt")"
    elif [ "$version" -eq 0 ]; then
        echo "e2e floor: not run floor (the WebView names no version in its user agent; the boot check then decides by its feature tests alone)"
        report "$SECTION" "floor" not-run "the WebView names no version in its user agent; the boot check then decides by its feature tests alone"
        notrun=$((notrun + 1))
    elif [ "$version" -lt "$floor" ]; then
        echo "e2e floor: WebView $version is below the floor $floor: the notice is expected and nothing of the application"
        case "$label" in
            *"Web view too old"*) check "floor-notice: the page shows the label 'Web view too old' (WebView $version, below the floor $floor)" ok ;;
            *) check "floor-notice: the page shows the label 'Web view too old'" bad "state '$state', label '$label'" ;;
        esac
        want_need="holzWave needs Android System WebView $floor or later. This phone has version $version."
        [ "$need" = "$want_need" ] && check "floor-versions: the notice names the floor and the WebView's version: '$need'" ok \
            || check "floor-versions: the notice names the floor and the WebView's version" bad "wanted '$want_need', got '$need'"
        want_update="Update Android System WebView in the Play Store, then open holzWave again."
        [ "$update" = "$want_update" ] && check "floor-update: the notice says how to update the WebView" ok \
            || check "floor-update: the notice says how to update the WebView" bad "got '$update'"
        [ "$mains" = 0 ] && [ "$root" = 0 ] && [ "$chrome" = 0 ] \
            && check "floor-no-app: the application script /main.js was not loaded, its root is gone and it drew nothing" ok \
            || check "floor-no-app: the application script /main.js was not loaded" bad "main.js scripts $mains, root $root, chrome $chrome"
        sleep 5
        if as_app ps -A | grep -qw sh; then
            check "floor-no-shell: no shell of the app runs below the floor" bad "the app has a shell process"
        else
            check "floor-no-shell: no shell of the app runs below the floor" ok
        fi
    else
        echo "e2e floor: WebView $version is at or above the floor $floor: the application is expected and no notice"
        [ "$state" = app ] && [ "$mains" = 1 ] && [ "$root" = 1 ] && [ -z "$label" ] \
            && check "floor-app: the application runs (WebView $version, at or above the floor $floor): /main.js loaded, the chrome drawn, no notice" ok \
            || check "floor-app: the application runs at or above the floor" bad "state '$state', main.js scripts $mains, root $root, label '$label'"
    fi
    adbd forward --remove "tcp:$devtools_port" >/dev/null 2>&1 && devtools_port=
fi

if [ "$SECTION" = touch ]; then
    notrun=0
    skipped() { # <description> <reason>
        echo "e2e $SECTION: not run $1 ($2)"
        report "$SECTION" "$1" not-run "$2"
        notrun=$((notrun + 1))
    }
    UI=$tmp/touch-ui.xml
    phys=$(adbd shell wm size | tr -d '\r' | sed -n 's/Physical size: *\([0-9]*\)x\([0-9]*\).*/\1 \2/p' | head -n 1)
    width=${phys% *}
    height=${phys#* }
    [ -n "$width" ] && [ -n "$height" ] || die "cannot read the physical screen size"
    dens=$(adbd shell wm density | tr -d '\r' | sed -n 's/Physical density: *\([0-9]*\).*/\1/p' | head -n 1)
    wait_until() { # <seconds> <command...>
        limit=$1
        shift
        waited=0
        while [ "$waited" -lt "$limit" ]; do
            if "$@"; then return 0; fi
            sleep 1
            waited=$((waited + 1))
        done
        return 1
    }
    has_focus() { adbd shell dumpsys window | grep mCurrentFocus | grep -q "$PKG/$ACTIVITY"; }
    have() { ui_dump "$UI" && ui_center "$UI" "$1" >/dev/null; } # a fresh dump, then: is there a node by that name
    here() { ui_center "$UI" "$1" >/dev/null; }                    # the dump already taken
    shell_pid_up() { as_app ps -A | grep -qw sh; }
    # The app from its start: the page, its first shell, and the page's own nodes in the dump (a dump that holds no web content at all is
    # the one reason the node checks end as not run).
    fresh() {
        adbd shell am force-stop "$PKG"
        sleep 1
        adbd shell am start -W -n "$PKG/$ACTIVITY" >/dev/null 2>&1 || return 1
        wait_until 60 has_focus || return 1
        wait_until 90 shell_pid_up || return 1
        sleep 4
        return 0
    }
    page_in_dump=
    tap_pane() { # focus the terminal input: a tap in the middle of the pane (the pane's own bounds when the dump has them)
        ui_dump "$UI"
        # The notice of a device with no screen lock lies over the top of the pane until it is dismissed: it is dismissed first, so
        # that a press on the pane is a press on the pane.
        if xy=$(ui_center "$UI" "Dismiss"); then
            set -- $xy
            adbd shell input tap "$1" "$2"
            sleep 2
            ui_dump "$UI"
        fi
        if xy=$(ui_center "$UI" "id:term"); then set -- $xy; else set -- $((width / 2)) $((height / 3)); fi
        adbd shell input tap "$1" "$2"
        sleep 3
    }
    type_line() { # <text with %s for a space>: typed with the keys of the real input path, then Enter
        adbd shell "input text '$1'"
        sleep 1
        adbd shell input keyevent 66
        sleep 2
    }
    bounds_of() { # <dump> <resource id>: x1 y1 x2 y2 of the first node with that resource id
        awk -v want="$2" 'BEGIN { RS = "<" } index($0, "resource-id=\"" want "\"") { match($0, /bounds="\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]"/); b = substr($0, RSTART, RLENGTH); gsub(/[^0-9,]/, " ", b); gsub(/,/, " ", b); print b; exit }' "$1"
    }
    home_has() { as_app "ls home" | grep -qx "$1"; }
    file_in_home() { # <name> <seconds>
        wait_until "$2" home_has "$1"
    }
    nodes_note="the dump of this image shows no web content (the WebView does not expose its page), so no coordinates are guessed"

    echo "e2e touch: image API $(adbd shell getprop ro.build.version.sdk | tr -d "\r"); the WebView is asked to expose its page to uiautomator (a debug-image-only command line file), the soft keyboard is allowed to show"
    fresh || die "the app did not start with its first shell"
    tap_pane
    ui_dump "$UI" || die "uiautomator could not dump the screen"
    if here "id:app" && here "id:stage"; then page_in_dump=1; fi

    # (0) the system bars, measured by SystemInsets.kt and read in the page itself through the WebView's DevTools socket (the debug build
    # is debuggable; the old WebView of the Android 12 image shows nothing to uiautomator, so the dump cannot be used here). The page's
    # --hw-sys-top and --hw-sys-bottom times the device pixel ratio must be the heights of the status bar and the navigation bar that
    # dumpsys window reports (within one CSS pixel: the Kotlin side rounds), and the content of the app's top bar must start below the
    # status bar and the content of its bottom bar end above the navigation bar. A missing measurement, device pixels taken as CSS
    # pixels, or a bar laid out under a system bar fails here. The bound to 0..512 cannot be reached with real bars and is not driven.
    # The forward is made in this shell (not in a subshell), so that the clean-up knows its port.
    insets_forward() {
        apid=$(adbd shell pidof "$PKG" | tr -d '\r')
        sock=$(adbd shell cat /proc/net/unix | tr -d '\r' | grep -o "webview_devtools_remote_$apid" | head -n 1)
        [ -n "$sock" ] || { probe_why="no DevTools socket of the app's WebView (pid $apid)"; return 1; }
        command -v node >/dev/null 2>&1 || { probe_why="node is missing on the Mac"; return 1; }
        devtools_port=$(adbd forward tcp:0 "localabstract:$sock" | tr -d '\r')
        case "$devtools_port" in "" | *[!0-9]*) devtools_port=; probe_why="adb forward gave no port"; return 1 ;; esac
    }
    insets_probe() {
        cat >"$tmp/insets.mjs" <<'JS'
const port = process.argv[2];
const expr = `(() => { const r = document.documentElement, cs = getComputedStyle(r);
  const g = id => { const e = document.getElementById(id); if (!e) return null; const b = e.getBoundingClientRect(), st = getComputedStyle(e);
    return { top: b.top, bottom: b.bottom, pt: parseFloat(st.paddingTop), pb: parseFloat(st.paddingBottom) }; };
  return JSON.stringify({ dpr: devicePixelRatio, top: parseFloat(cs.getPropertyValue('--hw-sys-top')), bottom: parseFloat(cs.getPropertyValue('--hw-sys-bottom')),
    bar: g('phone-top'), nav: g('phone-nav') }); })()`;
const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const page = list.find(t => t.type === 'page' && t.webSocketDebuggerUrl);
if (!page) { console.log('no page target'); process.exit(1); }
const ws = new WebSocket(page.webSocketDebuggerUrl);
const timer = setTimeout(() => { console.log('timeout'); process.exit(1); }, 10000);
ws.onopen = () => ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression: expr, returnByValue: true } }));
ws.onmessage = m => { const d = JSON.parse(m.data); if (d.id !== 1) return; clearTimeout(timer);
  const v = d.result && d.result.result && d.result.result.value; if (!v) { console.log('no value'); process.exit(1); }
  const o = JSON.parse(v);
  if (!o.bar || !o.nav) { console.log('the page has no phone-top or phone-nav'); process.exit(1); }
  console.log([o.dpr, o.top, o.bottom, o.bar.top + o.bar.pt, o.nav.bottom - o.nav.pb].join(' ')); ws.close(); process.exit(0); };
JS
        node "$tmp/insets.mjs" "$devtools_port"
    }
    adbd shell dumpsys window | tr -d '\r' >"$tmp/insets.txt"
    sys_frame() { # <statusBars|navigationBars>: y1 y2 of the first visible source of that type
        sed -En "s/.*InsetsSource( id=[0-9a-fx]*)? type=($1) frame=\[[0-9]+,([0-9]+)\]\[[0-9]+,([0-9]+)\].*visible=true.*/\3 \4/p" "$tmp/insets.txt" | head -n 1
    }
    # Android 12 writes the types as ITYPE_STATUS_BAR and ITYPE_NAVIGATION_BAR, later versions as statusBars and navigationBars.
    sb=$(sys_frame 'statusBars|ITYPE_STATUS_BAR')
    nb=$(sys_frame 'navigationBars|ITYPE_NAVIGATION_BAR')
    probe_why=
    if ! insets_forward; then
        skipped "insets" "the page could not be read: $probe_why"
    elif ! probe=$(insets_probe); then
        skipped "insets" "the page could not be read: $probe"
    elif [ -z "$sb" ] || [ -z "$nb" ]; then
        skipped "insets" "dumpsys window shows no visible status bar ('$sb') or navigation bar ('$nb')"
    else
        set -- $sb
        sb_h=$2
        set -- $nb
        nb_top=$1
        nb_h=$(($2 - $1))
        # all in device pixels, from CSS pixels times the ratio, rounded
        set -- $probe
        ins=$(awk -v dpr="$1" -v t="$2" -v b="$3" -v bt="$4" -v nv="$5" 'BEGIN { printf "%d %d %d %d %d", t * dpr + .5, b * dpr + .5, bt * dpr + .5, nv * dpr + .5, dpr + .999 }')
        set -- $ins
        css_top=$1; css_bottom=$2; content_top=$3; content_bottom=$4; one=$5
        echo "e2e touch: insets: status bar 0..$sb_h, navigation bar $nb_top..$((nb_top + nb_h)) (dumpsys); page: ratio $(echo "$probe" | cut -d' ' -f1), --hw-sys-top $css_top px, --hw-sys-bottom $css_bottom px, top bar content from y=$content_top, bottom bar content to y=$content_bottom (device px)"
        d1=$((css_top - sb_h)); d2=$((css_bottom - nb_h))
        if [ "${d1#-}" -le "$one" ] && [ "${d2#-}" -le "$one" ]; then
            check "insets-measured: the page got the status bar ($sb_h px) and the navigation bar ($nb_h px) from SystemInsets.kt in CSS pixels (--hw-sys-top x ratio = $css_top, --hw-sys-bottom x ratio = $css_bottom)" ok
        else
            check "insets-measured: --hw-sys-top and --hw-sys-bottom times the ratio are the system bars' heights" bad "page $css_top and $css_bottom px, system bars $sb_h and $nb_h px"
        fi
        if [ "$content_top" -ge $((sb_h - one)) ] && [ "$content_bottom" -le $((nb_top + one)) ]; then
            check "insets-clear: the top bar's content starts at y=$content_top below the status bar (ends $sb_h) and the bottom bar's content ends at y=$content_bottom above the navigation bar (starts $nb_top)" ok
        else
            check "insets-clear: the app's bars are clear of the system bars" bad "top content from $content_top (status bar ends $sb_h), bottom content to $content_bottom (navigation bar starts $nb_top)"
        fi
    fi
    [ -n "$devtools_port" ] && adbd forward --remove "tcp:$devtools_port" >/dev/null 2>&1 && devtools_port=
    if [ -z "$page_in_dump" ]; then
        for c in layout-phone layout-tablet keyrow-above-ime sticky-ctrl scroll select-copy-paste hardware-keyboard; do
            skipped "$c" "$nodes_note"
        done
    else
        # (a) the phone layout at the screen's own size
        missing=
        for name in Escape Tab Control Alt "Arrow up" "Arrow down" "id:keyrow" "id:phone-nav" "id:phone-top"; do
            here "$name" || missing="$missing [$name]"
        done
        tablet_here=
        for name in "id:bar" "New workspace" "Close workspace"; do
            here "$name" && tablet_here="$tablet_here [$name]"
        done
        [ -z "$missing" ] && [ -z "$tablet_here" ] \
            && check "layout-phone: at ${width}x${height} (density $dens) the key row and the phone's bars are there and none of the tablet's chrome" ok \
            || check "layout-phone: the key row and the phone's bars are there, the tablet's chrome is not" bad "missing:$missing; tablet nodes present:$tablet_here"

        # (b) the tablet layout: only the size and the density change
        adbd shell wm size 1800x2560
        adbd shell wm density 240
        sleep 4
        fresh || die "the app did not start at the tablet size"
        tap_pane
        ui_dump "$UI"
        tab_missing=
        for name in "id:bar" "New workspace" "Close workspace" "id:status" Control; do
            here "$name" || tab_missing="$tab_missing [$name]"
        done
        phone_here=
        for name in "id:phone-nav" "id:phone-top"; do
            here "$name" && phone_here="$phone_here [$name]"
        done
        [ -z "$tab_missing" ] && [ -z "$phone_here" ] \
            && check "layout-tablet: at 1800x2560 and density 240 (1200 by 1707 dp) the tablet's bar and status line are there and the phone's bars are not" ok \
            || check "layout-tablet: the tablet's chrome is there and the phone's is not" bad "missing:$tab_missing; phone nodes present:$phone_here"
        adbd shell wm size reset
        adbd shell wm density reset
        sleep 4
        fresh || die "the app did not start after the size was reset"
        tap_pane
        ui_dump "$UI"
        if here "id:phone-nav" && ! here "id:bar"; then
            check "layout-class: after the size and density are reset the phone layout is back (the class follows the size and nothing else)" ok
        else
            check "layout-class: after the size and density are reset the phone layout is back" bad "phone-nav or the tablet's bar is wrong in the dump"
        fi

        # (c) the key row above the soft keyboard
        shown() { adbd shell dumpsys input_method | grep -q 'mInputShown=true'; }
        wait_until 10 shown || { adbd shell input tap $((width / 2)) $((height / 3)); sleep 3; }
        if shown; then
            ime_top=$(adbd shell dumpsys window | tr -d '\r' | sed -n 's/.*InsetsSource id=[0-9a-fx]* type=ime frame=\[[0-9]*,\([0-9]*\)\]\[[0-9]*,[0-9]*\] visibleFrame.*visible=true.*/\1/p' | head -n 1)
            ui_dump "$UI"
            row_xy=$(ui_center "$UI" "id:keyrow") && row_bottom=$(awk 'BEGIN { RS = "<" } /resource-id="keyrow"/ { match($0, /bounds="\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]"/); b = substr($0, RSTART, RLENGTH); gsub(/[^0-9,]/, " ", b); gsub(/,/, " ", b); split(b, p, " "); print p[4]; exit }' "$UI")
            if [ -z "$ime_top" ] || [ -z "$row_bottom" ]; then
                skipped "keyrow-above-ime" "the keyboard's top edge ('$ime_top') or the key row's bottom ('$row_bottom') could not be read from dumpsys window and the dump"
            elif [ "$row_bottom" -le "$ime_top" ]; then
                check "keyrow-above-ime: the key row ends at y=$row_bottom, at or above the soft keyboard's top edge at y=$ime_top" ok
            else
                check "keyrow-above-ime: the key row is above the soft keyboard" bad "the row ends at y=$row_bottom, the keyboard starts at y=$ime_top"
            fi
        else
            skipped "keyrow-above-ime" "the soft keyboard did not show on this image (dumpsys input_method has no mInputShown=true)"
        fi

        # (d) sticky ctrl interrupts a running command and clears again
        as_app "rm -f home/e2e-ctrl home/e2e-after home/e2e-scroll home/e2e-paste" >/dev/null 2>&1
        tap_pane
        type_line 'sleep%s60'
        ui_dump "$UI"
        if ui_tap_text "Control"; then
            sleep 1
            ui_dump "$UI"
            here "Control, armed" || here "Control, locked" \
                && check "sticky-ctrl: a tap on Control arms it (the node's name says so)" ok \
                || skipped "sticky-ctrl-armed" "the node did not take the name 'Control, armed' after the tap"
            adbd shell input text c
            sleep 2
            type_line 'echo%sdone>e2e-ctrl'
            if file_in_home e2e-ctrl 10; then
                check "sticky-ctrl: sleep 60 was interrupted by ctrl+c from the sticky key (the next line ran within 10 s, not after 60 s)" ok
            else
                check "sticky-ctrl: sleep 60 was interrupted by ctrl+c from the sticky key" bad "e2e-ctrl was not written within 10 s"
            fi
            type_line 'echo%sx>e2e-after'
            file_in_home e2e-after 10 && check "sticky-ctrl: after the press the sticky state is clear (a following line ran as typed)" ok \
                || check "sticky-ctrl: after the press the sticky state is clear" bad "e2e-after was not written"
        else
            adbd shell input keyevent KEYCODE_ENTER
            skipped "sticky-ctrl" "the node named Control was not found in the dump while sleep 60 ran"
        fi

        # (e) one finger drags: the screen changes, and typing brings the live row back
        tap_pane
        type_line 'seq%s1%s400'
        sleep 2
        ui_dump "$UI"
        if xy=$(ui_center "$UI" "id:term"); then
            set -- $xy
            cx=$1
            cy=$2
            adbd exec-out screencap -p >"$tmp/s1.png"
            sleep 1
            adbd exec-out screencap -p >"$tmp/s1b.png"
            if ! cmp -s "$tmp/s1.png" "$tmp/s1b.png"; then
                skipped "scroll" "the screen changes by itself between two screenshots with no touch, so a difference after a drag would prove nothing"
            else
                adbd shell input swipe "$cx" $((cy - height / 6)) "$cx" $((cy + height / 6)) 400
                sleep 2
                adbd exec-out screencap -p >"$tmp/s2.png"
                if cmp -s "$tmp/s1.png" "$tmp/s2.png"; then
                    check "scroll: a one-finger drag down over the pane changed what the screen shows" bad "the screenshots before and after are identical"
                else
                    check "scroll: a one-finger drag down over the pane changed what the screen shows (the screenshots differ; this proves the picture changed, not which rows are shown)" ok
                fi
                type_line 'echo%sbottom>e2e-scroll'
                file_in_home e2e-scroll 10 && check "scroll: typing after the drag still reached the shell (the view went back to the live row)" ok \
                    || check "scroll: typing after the drag still reached the shell" bad "e2e-scroll was not written"
            fi
        else
            skipped "scroll" "the pane's node (term) was not found in the dump"
        fi

        # (f) long press selects a word, the menu's Copy then Paste lands it in the shell
        tap_pane
        type_line 'seq%s1%s400'
        sleep 1
        adbd shell "input text 'echo%s'"
        sleep 1
        ui_dump "$UI"
        if xy=$(ui_center "$UI" "id:term"); then
            set -- $xy
            set -- $(bounds_of "$UI" term)
            lx=$(($1 + 24))
            ly1=$(($2 + ($4 - $2) * 40 / 100))
            ly2=$(($2 + ($4 - $2) * 65 / 100))
            adbd shell input swipe "$lx" "$ly1" "$lx" "$ly1" 700
            sleep 2
            ui_dump "$UI"
            if here "Copy" && here "Paste"; then
                min_px=$(((44 * ${dens:-420} + 79) / 160))
                small=
                for name in Copy Paste; do
                    b=$(awk -v want="$name" 'BEGIN { RS = "<" } index($0, "text=\"" want "\"") { match($0, /bounds="\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]"/); b = substr($0, RSTART, RLENGTH); gsub(/[^0-9,]/, " ", b); gsub(/,/, " ", b); split(b, p, " "); print p[3] - p[1], p[4] - p[2]; exit }' "$UI")
                    set -- $b
                    if [ "${1:-0}" -lt "$min_px" ] || [ "${2:-0}" -lt "$min_px" ]; then small="$small [$name ${1:-0}x${2:-0} px]"; fi
                done
                [ -z "$small" ] && check "select-copy-paste: the long press opened the menu with Copy and Paste, each at least 44 dp ($min_px px at density ${dens:-420}) in both directions" ok \
                    || check "select-copy-paste: the menu's buttons are at least 44 dp" bad "too small:$small (minimum $min_px px)"
                ui_tap_text "Copy"
                sleep 2
                adbd shell input swipe "$lx" "$ly2" "$lx" "$ly2" 700
                sleep 2
                if ui_tap_text "Paste"; then
                    sleep 2
                    adbd shell "input text '>e2e-paste'"
                    sleep 1
                    adbd shell input keyevent 66
                    if file_in_home e2e-paste 10; then
                        word=$(as_app "cat home/e2e-paste" | head -n 1)
                        case "$word" in
                            *[!0-9]* | "") check "select-copy-paste: Copy then Paste landed a word of the screen in the shell" bad "the file holds '$word' (wanted a number from the seq output)" ;;
                            *)
                                if [ "$word" -ge 1 ] && [ "$word" -le 400 ]; then
                                    check "select-copy-paste: a word was selected by a long press, copied with the menu, pasted with the menu, and it reached the shell ($word is a number of the seq output)" ok
                                else
                                    check "select-copy-paste: the pasted word is a number of the seq output" bad "got $word"
                                fi
                                ;;
                        esac
                    else
                        check "select-copy-paste: the pasted line reached the shell" bad "e2e-paste was not written"
                    fi
                else
                    skipped "select-copy-paste" "after Copy the second long press did not show the menu's Paste node"
                fi
            else
                skipped "select-copy-paste" "the long press did not show nodes named Copy and Paste in the dump"
                adbd shell input keyevent KEYCODE_ENTER
            fi
        else
            skipped "select-copy-paste" "the pane's node (term) was not found in the dump"
        fi

        # (g) the hardware keyboard rule: a key an on-screen keyboard has not hides the row; an input method's key brings it back
        tap_pane
        ui_dump "$UI"
        if here "id:keyrow"; then
            adbd shell input keyevent KEYCODE_ESCAPE
            sleep 2
            ui_dump "$UI"
            if here "id:keyrow"; then
                skipped "hardware-keyboard" "the key events of the emulator's input command (Escape, an arrow, Tab, F1, Page Up) did not make the page treat the keys as a hardware keyboard: the row stayed, so the rule could not be triggered here; the page's unit tests hold the rule and a hardware keyboard is untested on a real device"
            else
                check "hardware-keyboard: an Escape key event hides the key row (the keys come from a hardware keyboard)" ok
                adbd shell input text x
                sleep 2
                ui_dump "$UI"
                if here "id:keyrow"; then
                    check "hardware-keyboard: a key of the input method brings the key row back" ok
                else
                    skipped "hardware-keyboard-return" "the emulator's input command sent no input-method key event, so the return half of the rule could not be triggered here"
                fi
                adbd shell input keyevent KEYCODE_DEL
            fi
        else
            skipped "hardware-keyboard" "the key row was not in the dump before the key event"
        fi
    fi
    skipped "pinch" "the emulator's input command has no two-finger gesture; the touch tests' synthetic pinch stands in; a real pinch is untested on a real device"
    skipped "ime-composition" "adb shell input text sends key events, not a soft keyboard's composition; Gboard composition is untested on a real device"
fi

if [ "$SECTION" = service ]; then
    pid=$(adbd shell pidof "$PKG" | tr -d '\r')
    notrun=0
    skipped() { # <description> <reason>: a check that was not done is said so, and never counts as ok
        echo "e2e $SECTION: not run $1 ($2)"
        report "$SECTION" "$1" not-run "$2"
        notrun=$((notrun + 1))
    }
    wait_until() { # <seconds> <command...>: run the command every second until it succeeds
        limit=$1
        shift
        waited=0
        while [ "$waited" -lt "$limit" ]; do
            if "$@"; then return 0; fi
            sleep 1
            waited=$((waited + 1))
        done
        return 1
    }
    # The block of dumpsys that belongs to the service: from its ServiceRecord line to the next one.
    service_block() {
        adbd shell dumpsys activity services "$PKG" | tr -d '\r' | awk '/ServiceRecord\{/ { on = ($0 ~ /HolzwaveService/) } on { print }'
    }
    service_line() { service_block | grep -m 1 'isForeground=true'; }
    service_up() { service_line >/dev/null; }
    service_gone() { [ -z "$(service_block)" ]; }
    # The block of dumpsys notification that belongs to the app's notification: from its NotificationRecord line to the next one.
    notification_block() {
        adbd shell dumpsys notification --noredact | tr -d '\r' | awk -v pkg="pkg=$PKG " '/NotificationRecord\(/ { on = (index($0, pkg) > 0) } on { print }'
    }
    notification_text() { notification_block | sed -n 's/.*android\.text=String (\(.*\))$/\1/p' | head -n 1; }
    notification_gone() { [ -z "$(notification_block)" ]; }
    text_is() { [ "$(notification_text)" = "$1" ]; }
    # The shells of the app: processes named sh or mksh whose parent is the app's process.
    shells_alive() {
        adbd shell ps -A -o PID,PPID,NAME | tr -d '\r' | awk -v app="$pid" '$2 == app && ($3 == "sh" || $3 == "mksh") { n++ } END { print n + 0 }'
    }
    no_shells() { [ "$(shells_alive)" -eq 0 ]; }
    two_shells() { [ "$(shells_alive)" -ge 2 ]; }
    has_focus() { adbd shell dumpsys window | grep mCurrentFocus | grep -q "$PKG/$ACTIVITY"; }
    # Tap the first node of the screen whose attributes match an awk pattern (read from a uiautomator dump). 1 when there is none or
    # the dump cannot be read: the caller then says `not run`, never ok.
    tap_node() { # <awk pattern for the node's attributes>
        adbd shell uiautomator dump /sdcard/holzwave-ui.xml >/dev/null 2>&1
        adbd exec-out cat /sdcard/holzwave-ui.xml >"$tmp/ui.xml" 2>/dev/null
        adbd shell rm -f /sdcard/holzwave-ui.xml >/dev/null 2>&1
        node=$(awk -v pat="$1" 'BEGIN { RS = "<" } $0 ~ pat { print }' "$tmp/ui.xml" \
            | sed -n 's/.*bounds="\[\([0-9]*\),\([0-9]*\)\]\[\([0-9]*\),\([0-9]*\)\]".*/\1 \2 \3 \4/p' | head -n 1)
        [ -n "$node" ] || return 1
        set -- $node
        adbd shell input tap $((($1 + $3) / 2)) $((($2 + $4) / 2))
    }
    hide_keyboard() { # the soft keyboard moves the bottom bar up: close it before a tap on the bar
        if adbd shell dumpsys input_method | grep -q 'mInputShown=true'; then
            adbd shell input keyevent 4
            sleep 2
        fi
    }
    bar_tap() {
        hide_keyboard # <plus>: tap the "+" of the bottom bar of the phone layout, at the place the layout gives it
        adbd shell input tap $((width * 78 / 100)) $((height * 924 / 1000))
    }
    type_marker() { # type a command that writes a marker file into the shell's folder, after a tap that focuses the pane
        adbd shell input tap $((width / 2)) $((height / 3))
        sleep 4
        adbd shell "input text '$1'"
        sleep 1
        adbd shell input keyevent 66
        sleep 2
    }
    size=$(adbd shell wm size | tr -d '\r' | sed -n 's/.*: *\([0-9]*\)x\([0-9]*\).*/\1 \2/p' | tail -n 1)
    width=${size% *}
    height=${size#* }
    [ -n "$width" ] && [ -n "$height" ] || die "cannot read the screen size"
    sdk=$(adbd shell getprop ro.build.version.sdk | tr -d '\r')
    # The "+" of the bottom bar. The page clears the system's navigation bar by the height that the app's shell measured, whatever the
    # WebView reports, so the bar is above the three buttons or the gesture line on every image (the Android 12 image has the three
    # buttons and an old WebView) and the "+" is at the same place: 92.4 % of the height of these screens.
    bar_y=924
    shells_at_least() { [ "$(shells_alive)" -ge "$1" ]; }
    open_pane() { # <how many shells there must be afterwards>
        hide_keyboard
        adbd shell input tap $((width * 78 / 100)) $((height * bar_y / 1000))
        wait_until 15 shells_at_least "$1"
    }

    # 1. the foreground service and its type
    wait_until 60 service_up || die "no foreground service of the app after 60 s"
    line=$(service_line)
    if [ "$sdk" -ge 34 ]; then
        case "$line" in
            *types=0x40000000*) check "HolzwaveService is a foreground service of the type specialUse (dumpsys prints types=0x40000000)" ok ;;
            *) check "HolzwaveService is a foreground service of the type specialUse" bad "wanted types=0x40000000 in: $line" ;;
        esac
    else
        case "$line" in *isForeground=true*) fg_ok=1 ;; *) fg_ok= ;; esac
        [ -n "$fg_ok" ] && check "HolzwaveService is a foreground service (Android $(adbd shell getprop ro.build.version.release | tr -d '\r'): the service type specialUse is read from Android 14)" ok \
            || check "HolzwaveService is a foreground service" bad "$line"
        skipped "the foreground service type specialUse" "foreground service types are enforced from Android 14 (API 34); this image is API $sdk, so there is no type to read"
    fi

    # 2. the notification
    wait_until 20 text_is '1 shell' && check "the notification says 1 shell" ok \
        || check "the notification says 1 shell" bad "its text is '$(notification_text)'"
    # The block goes to a file and is searched there: `grep -q` stops at the first match, and a pipe from `echo` would report a broken pipe.
    notification_block >"$tmp/notification.txt"
    grep -q 'android.title=String (holzWave is running)' "$tmp/notification.txt" \
        && check "the title is holzWave is running" ok || check "the title is holzWave is running" bad
    grep -q '\[0\] "Stop all"' "$tmp/notification.txt" \
        && check "the action is Stop all" ok || check "the action is Stop all" bad
    channel=$(grep -m 1 'effectiveNotificationChannel=' "$tmp/notification.txt")
    case "$channel" in
        *"mName=Running sessions"*"mImportance=2"*"mSound=null"*"mShowBadge=false"*) check "the channel is Running sessions: low importance, no sound, no badge" ok ;;
        *) check "the channel is Running sessions: low importance, no sound, no badge" bad "$channel" ;;
    esac
    head -n 1 "$tmp/notification.txt" | grep -q 'sound=null' \
        && check "the notification has no sound" ok || check "the notification has no sound" bad
    head -n 1 "$tmp/notification.txt" | grep -q 'vis=PRIVATE' \
        && check "the notification is private on the lock screen" ok || check "the notification is private on the lock screen" bad

    # 6. counts: a second pane
    open_pane 2
    wait_until 30 text_is '2 shells' && check "after a second pane is opened the text says 2 shells" ok \
        || check "after a second pane is opened the text says 2 shells" bad "its text is '$(notification_text)'"

    # 4. background
    HOMEREL=$(as_app 'find . -maxdepth 3 -type d -name home' | head -n 1 | sed 's|^\./||')
    [ -n "$HOMEREL" ] || die "the app made no folder named home inside its private storage"
    adbd shell input keyevent KEYCODE_HOME
    sleep 20
    alive=$(shells_alive)
    [ "$alive" -ge 2 ] && check "after 20 s in the background both shells are alive ($alive)" ok \
        || check "after 20 s in the background both shells are alive" bad "$alive shell(s) of the app"
    service_up && check "after 20 s in the background the service is still foreground" ok \
        || check "after 20 s in the background the service is still foreground" bad
    adbd shell am start -n "$PKG/$ACTIVITY" >/dev/null 2>&1
    wait_until 20 has_focus || die "the app has no focus after it was brought back"
    type_marker 'echo%sbg>e2e-bg'
    waited=0
    while [ "$waited" -lt 20 ]; do
        as_app "ls $HOMEREL" | grep -q e2e-bg && break
        sleep 2
        waited=$((waited + 2))
    done
    [ "$(as_app "cat $HOMEREL/e2e-bg" | head -n 1)" = bg ] && check "back in the front the pane still answers" ok \
        || check "back in the front the pane still answers" bad "the marker was not written"

    # 6. counts: one shell exits
    type_marker 'exit'
    wait_until 30 text_is '1 shell' && check "after one shell exits the text says 1 shell" ok \
        || check "after one shell exits the text says 1 shell" bad "its text is '$(notification_text)'"

    # 5. Stop all, tapped in the shade
    adbd shell cmd statusbar expand-notifications
    sleep 2
    # The node of the action: its description is `Stop all` (the system draws its text in capitals).
    if ! tap_node 'content-desc="Stop all"|text="STOP ALL"'; then
        adbd shell cmd statusbar collapse
        skipped "Stop all" "the notification shade could not be read with uiautomator on this image"
    else
        stop_all_driven=1
        wait_until 30 no_shells && check "after Stop all no shell of the app lives" ok \
            || check "after Stop all no shell of the app lives" bad "$(shells_alive) shell(s) left"
        wait_until 15 service_gone && check "after Stop all the service is gone" ok \
            || check "after Stop all the service is gone" bad
        wait_until 15 notification_gone && check "after Stop all the notification is gone" ok \
            || check "after Stop all the notification is gone" bad
        adbd shell cmd statusbar collapse
        sleep 2
        [ -n "$(adbd shell pidof "$PKG" | tr -d '\r')" ] && has_focus \
            && check "after Stop all the app is still running with its window" ok \
            || check "after Stop all the app is still running with its window" bad
        # With nothing running the service stays stopped, and a new shell starts it again.
        sleep 6
        service_gone && check "with no session the service stays stopped" ok || check "with no session the service stays stopped" bad
        open_pane 1
        wait_until 30 service_up && wait_until 20 text_is '1 shell' \
            && check "a new shell after Stop all starts the service again" ok \
            || { mkdir -p target/android-e2e; adbd exec-out screencap -p >target/android-e2e/service-after-stop-all.png 2>/dev/null
                 check "a new shell after Stop all starts the service again" bad "its text is '$(notification_text)', $(shells_alive) shell(s) of the app, window in front: $(adbd shell dumpsys window | grep mCurrentFocus | head -n 1 | tr -d '\r'); service: $(service_block | head -n 3 | cut -c1-160 | tr '\n' '|'); log: $(adbd logcat -d 2>/dev/null | grep -E 'serviceUpdate|HolzwaveService|ForegroundService|RustStdoutStderr' | tail -n 8 | cut -c1-200 | tr '\n' '|'); screenshot: target/android-e2e/service-after-stop-all.png"; }
    fi

    # 7. the window relaunched by the system. The plugin is made once per process, with the first activity; the system makes a new
    # activity when a setting changes that the manifest does not list in configChanges (the font scale is one; so is the navigation mode).
    # A shell started after Stop all must still bring the service back then, which needs the plugin to ask the activity in use, not the
    # destroyed one. The relaunch is confirmed in the system log (the window manager says so); without that line the check is `not run`.
    if [ -n "$stop_all_driven" ]; then
        font_changed=1
        adbd logcat -c >/dev/null 2>&1
        adbd shell settings put system font_scale 1.3
        relaunched() { adbd logcat -d 2>/dev/null | grep -qi 'relaunch'; }
        if ! wait_until 30 relaunched; then
            adbd shell settings put system font_scale 1.0
            font_changed=
            skipped "a shell started after Stop all in a window the system relaunched brings the service back" "the system log did not show a relaunch of the window after the font scale changed"
        else
            wait_until 60 has_focus || die "the app has no focus after the system relaunched its window"
            sleep 8 # the new page loads and asks the core for the layout
            service_up && check "a shell is up and the service still runs in the relaunched window" ok \
                || check "a shell is up and the service still runs in the relaunched window" bad "$(shells_alive) shell(s)"
            adbd shell cmd statusbar expand-notifications
            sleep 2
            if ! tap_node 'content-desc="Stop all"|text="STOP ALL"'; then
                adbd shell cmd statusbar collapse
                skipped "a shell started after Stop all in a window the system relaunched brings the service back" "the notification shade could not be read with uiautomator on this image"
            else
                wait_until 30 no_shells && wait_until 15 service_gone \
                    && check "in the relaunched window Stop all ends the shells and the service" ok \
                    || check "in the relaunched window Stop all ends the shells and the service" bad "$(shells_alive) shell(s)"
                adbd shell cmd statusbar collapse
                sleep 3
                open_pane 1
                wait_until 30 service_up && wait_until 20 text_is '1 shell' \
                    && check "in the relaunched window a shell started after Stop all brings the service back" ok \
                    || { mkdir -p target/android-e2e; adbd exec-out screencap -p >target/android-e2e/service-after-relaunch.png 2>/dev/null
                         check "in the relaunched window a shell started after Stop all brings the service back" bad "its text is '$(notification_text)', $(shells_alive) shell(s) of the app; service: $(service_block | head -n 3 | cut -c1-160 | tr '\n' '|'); screenshot: target/android-e2e/service-after-relaunch.png"; }
            fi
            adbd shell settings put system font_scale 1.0
            font_changed=
            sleep 6 # putting the scale back relaunches the window once more
        fi
    fi

    # 3. the notification permission (Android 13 and later: before that there is no such permission to revoke or to ask for)
    if [ "$sdk" -lt 33 ]; then
        skipped "the notification permission revoked: the notification is not posted and nothing asks again" "Android 12 (API $sdk) has no runtime notification permission (it starts with Android 13, API 33)"
        skipped "the system's dialog for the notification permission at the first start of a session, and Allow" "Android 12 (API $sdk) has no such dialog (it starts with Android 13, API 33)"
    else
        # the permission revoked: the service still runs, its notification is not posted, and nothing asks again
        adbd shell pm revoke "$PKG" android.permission.POST_NOTIFICATIONS
        sleep 3
        # The app asks once: a debug build lets the script write the note that the ask was made, which is what a person who answered
        # the dialog once leaves behind. (The dialog itself is driven at the end.)
        as_app "sh -c 'mkdir -p shared_prefs && echo \"<map><boolean name=\\\"notifications_asked\\\" value=\\\"true\\\" /></map>\" > shared_prefs/holzwave_service.xml'"
        adbd shell am start -n "$PKG/$ACTIVITY" >/dev/null 2>&1
        wait_until 60 has_focus || die "the app has no focus after the revoked start"
        pid=$(adbd shell pidof "$PKG" | tr -d '\r')
        wait_until 60 service_up && check "with the permission revoked the service is still foreground" ok \
            || check "with the permission revoked the service is still foreground" bad
        sleep 3
        notification_gone && check "with the permission revoked the notification is not posted" ok \
            || check "with the permission revoked the notification is not posted" bad "$(notification_text)"
        has_focus && check "with the permission revoked no dialog asks again" ok \
            || check "with the permission revoked no dialog asks again" bad "$(adbd shell dumpsys window | grep mCurrentFocus)"
        # The dialog: a fresh install state (no grant, nothing asked) asks once at the first start of a session, and Allow lets the
        # notification show. The node is found by the resource id of the system's button, so the locale does not matter.
        adbd shell pm clear "$PKG" >/dev/null 2>&1
        adbd shell am start -n "$PKG/$ACTIVITY" >/dev/null 2>&1
        dialog_up() { adbd shell dumpsys window | grep mCurrentFocus | grep -q GrantPermissionsActivity; }
        if wait_until 90 dialog_up; then
            check "the first start of a session asks for the notification permission" ok
            if tap_node 'permission_allow_button'; then
                wait_until 60 service_up && wait_until 20 text_is '1 shell' \
                    && check "after Allow the service runs and its notification shows" ok \
                    || check "after Allow the service runs and its notification shows" bad "its text is '$(notification_text)'"
            else
                skipped "tapping Allow in the system's dialog" "the dialog could not be read with uiautomator on this image"
            fi
        else
            check "the first start of a session asks for the notification permission" bad "no permission dialog within 90 s"
        fi
    fi
    adbd shell pm clear "$PKG" >/dev/null 2>&1
fi


if [ "$SECTION" = vault ] || [ "$SECTION" = tls ] || [ "$SECTION" = handover ] || [ "$SECTION" = clipboard ] || [ "$SECTION" = opener ] || [ "$SECTION" = ssh ]; then
    notrun=0
    skipped() { # <description> <reason>: a check that was not done is said so, and never counts as ok
        echo "e2e $SECTION: not run $1 ($2)"
        report "$SECTION" "$1" not-run "$2"
        notrun=$((notrun + 1))
    }
    sdk=$(adbd shell getprop ro.build.version.sdk | tr -d '\r')
    outdir=target/android-e2e
    mkdir -p "$outdir"
    entered=
    seen_prompt=

    prompt_up() { adbd shell dumpsys window | grep mCurrentFocus | grep -q BiometricPrompt; }
    # The prompt of the system for the screen lock: the PIN goes in with the keys of the real input path, then Enter. (`input
    # text` reached the prompt on the image of the proof; the keycode route is the fallback if it ever does not.)
    enter_pin() {
        sleep 1
        adbd shell input text "$PIN"
        sleep 1
        adbd shell input keyevent 66
    }
    stop_app() {
        adbd shell am force-stop "$PKG"
        waited=0
        while [ "$waited" -lt 10 ] && [ -n "$(adbd shell pidof "$PKG" | tr -d '\r')" ]; do
            sleep 1
            waited=$((waited + 1))
        done
    }
    step_line() { adbd logcat -d 2>/dev/null | grep "holzwave-selftest $1:" | tail -n 1 | sed 's/.*RustStdoutStderr: *//'; }
    # run_step <step> <prompt|none> [seconds]: launch the debug app with the step in the intent, answer the system prompt when the
    # step is to show one (and say so when it does not show), and wait for the line the step logs. Sets $line.
    run_step() {
        step=$1
        want=$2
        limit=${3:-150}
        entered=
        seen_prompt=
        adbd logcat -c >/dev/null 2>&1
        # STEP_ARGS holds the public values of a step (comma separated, only letters, digits and - _ . / + = , :), which need no quoting.
        if [ -n "${STEP_ARGS:-}" ]; then
            adbd shell am start -W -n "$PKG/$ACTIVITY" --es holzwave_selftest "$step" --es holzwave_selftest_args "$STEP_ARGS" >/dev/null 2>&1 || die "the activity did not start for $step"
        else
            adbd shell am start -W -n "$PKG/$ACTIVITY" --es holzwave_selftest "$step" >/dev/null 2>&1 || die "the activity did not start for $step"
        fi
        waited=0
        line=
        while [ "$waited" -lt "$limit" ]; do
            line=$(step_line "$step")
            [ -n "$line" ] && break
            if prompt_up; then
                seen_prompt=1
                if [ "$want" = prompt ] && [ -z "$entered" ]; then
                    enter_pin
                    entered=1
                fi
            fi
            sleep 1
            waited=$((waited + 1))
        done
        # The step may have logged while the prompt closed: look once more at the prompt's trace for the "none" case.
        if [ -z "$line" ]; then
            line="holzwave-selftest $step: FAIL no line in the log after $limit s"
        fi
    }
    expect_ok() { # <step> <prompt|none> <description> [seconds]
        run_step "$1" "$2" "${4:-150}"
        case "$line" in
            *"$1: ok"*) ;;
            *)
                check "$3" bad "$line"
                return 1
                ;;
        esac
        if [ "$2" = prompt ] && [ -z "$entered" ]; then
            check "$3" bad "the step ended without the system prompt: $line"
            return 1
        fi
        if [ "$2" = none ] && [ -n "$seen_prompt" ]; then
            check "$3" bad "a system prompt showed where none was wanted: $line"
            return 1
        fi
        check "$3 [${line#*"$1: ok "}]" ok
        return 0
    }
    stop_here() { # a step that cannot continue the section ends it
        die "$1"
    }

    if [ "$SECTION" = vault ]; then
    echo "e2e vault: image API $sdk; the prompt is driven with the PIN $PIN (set by this script), the keys of the real input path"

    # a. no screen lock: plain
    expect_ok vault-info none "the Keystore answers: the state of the new app" || stop_here "the self-test did not start"
    echo "e2e vault: device facts: ${line#*vault-info: ok }"
    expect_ok vault-plain-write none "no screen lock: the first save makes a plain vault and reads back" \
        || stop_here "step a failed (a device that already has a screen lock is never changed by this script)"
    stop_app
    expect_ok vault-plain-read none "after a restart the plain vault opens by itself, with no prompt" || stop_here "step a2 failed"

    # b. a PIN, protected mode
    adbd shell locksettings set-pin "$PIN" >/dev/null || stop_here "locksettings set-pin did not work on this image"
    pin_set=1
    sleep 5
    expect_ok vault-protect prompt "a screen lock exists: switching to protected mode shows the system prompt, the PIN opens it" \
        || stop_here "step b failed"
    HOMEREL=$(as_app 'find . -maxdepth 3 -type d -name home' | head -n 1 | sed 's|^\./||')
    [ -n "$HOMEREL" ] && rel_parent=$(dirname "$HOMEREL") || rel_parent=.
    magic=$(as_app "head -c 3 $rel_parent/vault.bin")
    [ "$magic" = HWV ] && check "the vault file exists and starts with the vault magic" ok || check "the vault file exists and starts with the vault magic" bad "got '$magic'"
    hits=$(as_app "grep -c ssh:selftest $rel_parent/vault.bin" | head -n 1)
    [ "${hits:-1}" = 0 ] && check "the vault file does not hold the account name in plaintext" ok || check "the vault file does not hold the account name in plaintext" bad "grep counted '$hits'"

    # c. restart: locked
    stop_app
    expect_ok vault-locked-read prompt "after a restart the vault is locked and answers the locked fault; the prompt and the PIN unlock it and the secret reads back" \
        || stop_here "step c failed"

    # the canary scan
    canary=$(as_app "cat $rel_parent/selftest-canary" | head -n 1)
    case "$canary" in
        HW-CANARY-????????????????????????????????) ;;
        *) stop_here "the canary file was not written ('$canary')" ;;
    esac
    app_pid=$(adbd shell pidof "$PKG" | tr -d '\r')
    echo "e2e vault: canary scan of: the app's data folder (every file but the canary's own), its folder on the shared storage, the whole log, /proc/$app_pid/environ, the argument lists of every process"
    # The log is searched first: adbd logs the command line of every `adb shell` it runs, so a scan whose command line holds the
    # canary would put the canary into the log itself, and a search of the log after it would find the script's own trace.
    in_log=$(adbd logcat -d 2>/dev/null | grep -c -F "$canary")
    [ "$in_log" = 0 ] && check "the canary is not in the log" ok \
        || check "the canary is not in the log" bad "$in_log lines: $(adbd logcat -d 2>/dev/null | grep -F "$canary" | head -n 2 | sed "s/$canary/<canary>/g" | cut -c1-240)"
    in_files=$(as_app "grep -rlaF $canary . --exclude=selftest-canary 2>/dev/null" | head -n 3)
    [ -z "$in_files" ] && check "the canary is in no file of the app's data folder" ok || check "the canary is in no file of the app's data folder" bad "found in: $in_files"
    control=$(as_app "grep -rlaF $canary . 2>/dev/null" | head -n 3)
    [ "$control" = "./selftest-canary" ] || [ "$control" = "selftest-canary" ] \
        && check "the scan can find the canary: it finds exactly the canary's own file when that is not excluded" ok \
        || check "the scan can find the canary: it finds exactly the canary's own file when that is not excluded" bad "found: $control"
    shared=$(adbd shell "grep -rlaF $canary /sdcard/Android/data/$PKG 2>/dev/null" | tr -d '\r' | head -n 3)
    [ -z "$shared" ] && check "the canary is in no file of the app's folder on the shared storage" ok || check "the canary is in no file of the app's folder on the shared storage" bad "found in: $shared"
    in_env=$(as_app "cat /proc/$app_pid/environ" | grep -a -c -F "$canary")
    [ "$in_env" = 0 ] && check "the canary is not in the environment of the app's process" ok || check "the canary is not in the environment of the app's process" bad "$in_env matches"
    in_args=$(adbd shell ps -A -o PID,ARGS 2>/dev/null | tr -d '\r' | grep -c -F "$canary")
    [ "$in_args" = 0 ] && check "the canary is in no process's argument list" ok || check "the canary is in no process's argument list" bad "$in_args matches"

    # d. hidden and locked, the real clock
    expect_ok vault-background none "hidden, then locked: the next read is the locked fault, and the device clock advances" || true

    # e. the AI key
    expect_ok vault-ai-key prompt "an AI key saved while unlocked is present (no provider is called)" || true
    stop_app
    expect_ok vault-ai-key-after-restart prompt "after a restart the key is held back while locked and present after the unlock" || true

    # e2. the app switcher picture
    snapshot_task() { adbd shell dumpsys activity recents | tr -d '\r' | sed -n "s/.*Recent #[0-9]*: Task{[^ ]* #\\([0-9][0-9]*\\) .*A=[0-9]*:$PKG.*/\\1/p" | head -n 1; }
    snapshot_size() { # <task id>: the size of the picture the system keeps for the task, 0 when there is none
        sz=$(adbd shell "f=\$(find /data/system_ce/0/snapshots -name '$1.jpg' 2>/dev/null | head -n 1); [ -n \"\$f\" ] && stat -c %s \"\$f\" || echo 0" | tr -d '\r')
        echo "${sz:-0}"
    }
    back_to_app() {
        adbd shell am start -n "$PKG/$ACTIVITY" >/dev/null 2>&1
        wait_focus=0
        while [ "$wait_focus" -lt 20 ]; do
            adbd shell dumpsys window | grep mCurrentFocus | grep -q "$PKG/$ACTIVITY" && return 0
            sleep 1
            wait_focus=$((wait_focus + 1))
        done
        return 1
    }
    switcher_shot() { # <name>: Home, then the app switcher, saved as a picture
        adbd shell input keyevent KEYCODE_HOME
        sleep 3
        snap_after_home=$(snapshot_size "$task")
        adbd shell input keyevent KEYCODE_APP_SWITCH
        sleep 2
        adbd exec-out screencap -p >"$outdir/recents-$1.png" 2>/dev/null
        echo "e2e vault: app switcher screenshot $outdir/recents-$1.png ($(wc -c <"$outdir/recents-$1.png" | tr -d ' ') bytes)"
    }
    mode_matches() { # <detail> <protected|plain>
        case "$1" in
            *"mode=system"*) [ "$sdk" -ge 33 ] ;;
            *"mode=unsupported"*) [ "$sdk" -lt 33 ] ;;
            *) false ;;
        esac
    }
    expect_ok vault-recents-protected none "the protected vault: the host told the plugin to hide the app switcher picture" || true
    if mode_matches "$line"; then
        check "the mode the host reports matches API $sdk (system from 33, unsupported below)" ok
    else
        check "the mode the host reports matches API $sdk (system from 33, unsupported below)" bad "$line"
    fi
    case "$line" in
        *"applied=true mode=system"*) [ "$sdk" -ge 33 ] && check "protected: the plugin reports applied=true" ok ;;
        *"applied=false mode=unsupported"*) [ "$sdk" -lt 33 ] && check "Android 12 and 12L: applied=false, mode=unsupported (no protection exists)" ok ;;
        *) check "protected: the plugin's applied value" bad "$line" ;;
    esac
    task=$(snapshot_task)
    if adbd root >/dev/null 2>&1; then
        sleep 3
        adbd wait-for-device
        rooted=1
    fi
    can_see=
    if [ -n "$rooted" ] && [ -n "$task" ] && [ "$(adbd shell id -u | tr -d '\r')" = 0 ]; then can_see=1; fi
    switcher_shot protected
    protected_size=$snap_after_home
    back_to_app || skipped "the app switcher control run" "the app did not come back to the front"
    expect_ok vault-recents-plain none "protection off: the host told the plugin to show the app switcher picture" || true
    switcher_shot plain
    plain_size=$snap_after_home
    if [ -z "$can_see" ]; then
        skipped "the system's snapshot of the app's task" "no root on this image or no task found (the screenshots are saved; the executor looks at them)"
    elif [ "$sdk" -ge 33 ]; then
        echo "e2e vault: the system's picture of the app's task: ${protected_size} bytes protected, ${plain_size} bytes with protection off"
        if [ "$plain_size" -le 20000 ]; then
            skipped "the system's snapshot comparison" "the control picture is only $plain_size bytes: the check cannot conclude"
        elif [ "$protected_size" -lt 8192 ]; then
            check "protected: the system kept no picture of the app (${protected_size} bytes), while it kept one with protection off (${plain_size} bytes)" ok
        else
            check "protected: the system kept no picture of the app" bad "$protected_size bytes, control $plain_size bytes"
        fi
    else
        echo "e2e vault: observation on API $sdk (no protection exists): the system's picture is ${protected_size} bytes protected and ${plain_size} bytes with protection off"
    fi
    back_to_app || true
    expect_ok vault-protect prompt "protected mode is switched on again (prompt and PIN)" || true

    # f. the PIN is removed: the system deletes the key
    stop_app
    adbd shell locksettings clear --old "$PIN" >/dev/null || stop_here "locksettings clear did not work"
    pin_set=
    sleep 5
    expect_ok vault-lost none "the screen lock removed: the vault is lost with key_gone, and a reset gives a new one" || true
    stop_app
    elif [ "$SECTION" = ssh ]; then
    # ---- the ssh section ------------------------------------------------------------------------------------------------------
    echo "e2e ssh: image API $sdk; a saved SSH connection of the app to a throwaway OpenSSH server on this Mac's loopback, reached through adb reverse"
    echo "e2e ssh: the PIN $PIN is set by this script (and cleared again) so that the vault is protected and can be locked"
    ssh_info=$(sh scripts/android-ssh-server.sh start) || die "the throwaway server did not start (ssh-keygen and /usr/sbin/sshd are needed)"
    ssh_field() { printf '%s\n' "$ssh_info" | sed -n "s/^$1=//p" | head -n 1; }
    ssh_dir=$(ssh_field dir)
    [ -n "$ssh_dir" ] || die "the throwaway server printed no folder"
    ssh_port=$(ssh_field port)
    ssh_user=$(ssh_field user)
    ssh_key_type=$(ssh_field host_key_type)
    ssh_key_blob=$(ssh_field host_key_blob)
    ssh_proof=$(ssh_field proof)
    ssh_log=$(ssh_field log)
    ssh_fp=$(ssh_field fingerprint)
    echo "e2e ssh: the server listens on 127.0.0.1:$ssh_port of the Mac as $ssh_user (host key $ssh_fp); one throwaway Ed25519 key opens it"
    adbd reverse "tcp:$ssh_port" "tcp:$ssh_port" >/dev/null || die "adb reverse did not work"
    ssh_reversed=$ssh_port
    logins() { n=$(grep -c '^Accepted publickey for ' "$ssh_log" 2>/dev/null); echo "${n:-0}"; }
    marker="HWPROOF$(date +%s)"
    # A proof file of the Mac side appears within 20 seconds and holds the marker.
    proof_file() { # <name>
        waited=0
        while [ "$waited" -lt 20 ]; do
            [ "$(cat "$ssh_proof/$1" 2>/dev/null)" = "$marker" ] && return 0
            sleep 1
            waited=$((waited + 1))
        done
        return 1
    }
    send_proof() { # <name>: type the command into the open pane
        STEP_ARGS="$ssh_proof,$1,$marker"
        expect_ok ssh-send none "a command typed into the pane is sent over the session" || { STEP_ARGS=; return 1; }
        STEP_ARGS=
        return 0
    }

    expect_ok vault-info none "the self-test answers: the state of the new app" || stop_here "the self-test did not start"
    case "$line" in
        *"screen_lock=true"*) stop_here "the device already has a screen lock; this script never changes a lock it did not set" ;;
    esac
    adbd shell locksettings set-pin "$PIN" >/dev/null || stop_here "locksettings set-pin did not work on this image"
    pin_set=1
    sleep 5
    expect_ok vault-create prompt "a screen lock exists: the first unlock makes a protected vault (system prompt, the PIN)" || stop_here "the vault could not be made"

    # The sealed key and its passphrase go into the app's private folder on standard input: never an argument, never a log line.
    adbd shell "run-as $PKG sh -c 'cat > selftest-ssh-key'" <"$ssh_dir/client_key" || stop_here "the key file could not be written into the app's folder"
    adbd shell "run-as $PKG sh -c 'cat > selftest-ssh-pass'" <"$ssh_dir/client_pass" || stop_here "the passphrase file could not be written into the app's folder"
    STEP_ARGS="$ssh_port,$ssh_user,$ssh_key_type,$ssh_key_blob"
    expect_ok ssh-prepare none "a saved connection: the key file, its passphrase in the vault, exactly the server's host key trusted" || stop_here "the connection could not be saved"
    STEP_ARGS=
    kept=$(as_app "ls selftest-ssh-pass 2>&1" | head -n 1)
    case "$kept" in
        *"No such file"*) check "the passphrase file is removed by the step once the passphrase is in the vault" ok ;;
        *) check "the passphrase file is removed by the step" bad "ls said '$kept'" ;;
    esac
    # The passphrase must be nowhere in plain: the vault file is ciphertext, the log and the argument lists do not hold it.
    ssh_pass=$(cat "$ssh_dir/client_pass")
    in_log=$(adbd logcat -d 2>/dev/null | grep -c -F "$ssh_pass")
    [ "$in_log" = 0 ] && check "the passphrase of the key is not in the log" ok || check "the passphrase of the key is not in the log" bad "$in_log lines"

    # a. the first connection, a command typed into the pane
    expect_ok ssh-connect none "the saved connection opens as a pane and reaches the state connected (key login, host key from the known hosts)" 90 || stop_here "the SSH pane did not connect"
    first_logins=$(logins)
    [ "$first_logins" -ge 1 ] && check "the server logged a key login ($first_logins)" ok || check "the server logged a key login" bad "none in its log"
    sleep 4 # the login shell prints its prompt; keys typed before it is ready may be lost to its start-up files
    if send_proof one; then
        proof_file one && check "the command typed into the pane left its file on the Mac side (the pane runs a shell of the server)" ok \
            || check "the command typed into the pane left its file on the Mac side" bad "no file 'one' with the marker within 20 s"
    fi

    # b. the vault is locked: the open session carries on
    expect_ok ssh-lock none "the vault is locked and the open pane is still connected" || stop_here "the vault could not be locked"
    if send_proof two; then
        proof_file two && check "a live SSH session continues while the vault is locked: a command typed after the lock left its file" ok \
            || check "a live SSH session continues while the vault is locked" bad "no file 'two' with the marker within 20 s"
    fi

    # c. a new connect says locked, and the server sees no new login
    before_locked=$(logins)
    expect_ok ssh-connect-locked none "while the vault is locked a new connect is refused with the locked answer (not a network or key error)" || true
    sleep 4
    after_locked=$(logins)
    [ "$after_locked" = "$before_locked" ] && check "the server logged no new login while the vault was locked ($before_locked before, $after_locked after)" ok \
        || check "the server logged no new login while the vault was locked" bad "$before_locked before, $after_locked after"

    # d. the unlock: a new connect works again
    expect_ok ssh-unlock prompt "the unlock (system prompt, the PIN) opens the vault again" || stop_here "the vault could not be unlocked"
    expect_ok ssh-connect none "after the unlock the saved connection opens again as a second pane" 90 || stop_here "the second SSH pane did not connect"
    third_logins=$(logins)
    # The panes of one saved connection share the login that is open (the core keeps one session per connection), so the second pane
    # needs no second login; what the unlock is for is the connect itself, which reads the passphrase's account from the vault first.
    # The count is printed and must not have gone down; a new login is not required.
    [ "$third_logins" -ge "$before_locked" ] && check "after the unlock the second pane shares the open login (server logins: $before_locked before, $third_logins after)" ok \
        || check "the server's login count did not go down" bad "$before_locked before, $third_logins after"
    sleep 4
    if send_proof three; then
        proof_file three && check "a command typed into the new pane left its file on the Mac side" ok \
            || check "a command typed into the new pane left its file on the Mac side" bad "no file 'three' with the marker within 20 s"
    fi
    # No key or passphrase in the argument lists of the device, and the known hosts file holds exactly the server's key.
    in_args=$(adbd shell ps -A -o PID,ARGS 2>/dev/null | tr -d '\r' | grep -c -F "$ssh_pass")
    [ "$in_args" = 0 ] && check "the passphrase is in no process's argument list" ok || check "the passphrase is in no process's argument list" bad "$in_args matches"
    known=$(as_app "cat known_hosts" | grep -c -F "[127.0.0.1]:$ssh_port $ssh_key_type $ssh_key_blob")
    [ "$known" = 1 ] && check "the app's known hosts file holds the server's key for that address and port, once" ok \
        || check "the app's known hosts file holds the server's key once" bad "$known matching lines"
    # ---- e. a private address and the permission of Android 17 ------------------------------------------------------------------
    # The emulator's name for the Mac, 10.0.2.2, is a private address, reached here with no `adb reverse`. An app that targets Android 17
    # needs the runtime permission ACCESS_LOCAL_NETWORK for it (without it the connection times out); the app asks when the first such
    # connection is made, with the system's own dialog, which this section answers. Below Android 17 the permission does not exist.
    if [ "$sdk" -lt 37 ]; then
        skipped "the local network permission: nothing asked at the start, the refusal as a sentence, Allow, a refused connect and the way back" "the permission exists from Android 17 (API 37); this image is API $sdk"
    else
        ln_granted() { adbd shell dumpsys package "$PKG" | tr -d '\r' | grep -m 1 'android.permission.ACCESS_LOCAL_NETWORK: granted=' | sed 's/.*granted=\([a-z]*\).*/\1/'; }
        dialog_up() { adbd shell dumpsys window | grep mCurrentFocus | grep -q GrantPermissionsActivity; }
        # run_step_dialog <step> <allow|deny|none> [seconds]: like run_step, and the system's permission dialog is answered with that button
        # when it shows. Sets $line and $shown (1 when a permission dialog was in front at any time).
        run_step_dialog() {
            step=$1
            button=$2
            limit=${3:-90}
            shown=
            tapped=
            adbd logcat -c >/dev/null 2>&1
            if [ -n "${STEP_ARGS:-}" ]; then
                adbd shell am start -W -n "$PKG/$ACTIVITY" --es holzwave_selftest "$step" --es holzwave_selftest_args "$STEP_ARGS" >/dev/null 2>&1 || die "the activity did not start for $step"
            else
                adbd shell am start -W -n "$PKG/$ACTIVITY" --es holzwave_selftest "$step" >/dev/null 2>&1 || die "the activity did not start for $step"
            fi
            waited=0
            line=
            while [ "$waited" -lt "$limit" ]; do
                line=$(step_line "$step")
                [ -n "$line" ] && break
                if dialog_up; then
                    shown=1
                    if [ -z "$tapped" ] && [ "$button" != none ]; then
                        # The second time the system asks, its Don't allow is the button "deny and don't ask again" (same text, other id).
                        if ui_tap_text "id:com.android.permissioncontroller:id/permission_${button}_button"; then
                            tapped=1
                        elif [ "$button" = deny ] && ui_center "$tmp/hw-ui.xml" "id:com.android.permissioncontroller:id/permission_deny_and_dont_ask_again_button" >/dev/null \
                            && ui_tap_text "id:com.android.permissioncontroller:id/permission_deny_and_dont_ask_again_button"; then
                            tapped=1
                        else
                            mkdir -p "$outdir"
                            cp "$tmp/hw-ui.xml" "$outdir/permission-dialog.xml" 2>/dev/null
                        fi
                    fi
                fi
                sleep 1
                waited=$((waited + 1))
            done
            [ -n "$line" ] || line="(no answer of the step within $limit s)"
        }
        push_ssh_files() {
            adbd shell "run-as $PKG sh -c 'cat > selftest-ssh-key'" <"$ssh_dir/client_key" || stop_here "the key file could not be written into the app's folder"
            adbd shell "run-as $PKG sh -c 'cat > selftest-ssh-pass'" <"$ssh_dir/client_pass" || stop_here "the passphrase file could not be written into the app's folder"
        }
        private_host=10.0.2.2

        # 1. nothing is asked at the start, nor when a connection to a private address is only saved
        [ "$(ln_granted)" = false ] && check "the permission is not held at the start of this part" ok || check "the permission is not held at the start of this part" bad "granted=$(ln_granted)"
        push_ssh_files
        STEP_ARGS="$ssh_port,$ssh_user,$ssh_key_type,$ssh_key_blob,$private_host"
        run_step_dialog ssh-prepare none 60
        STEP_ARGS=
        case "$line" in
            *"ssh-prepare: ok"*) [ -z "$shown" ] && [ "$(ln_granted)" = false ] \
                && check "starting the app and saving a connection to a private address asks for nothing" ok \
                || check "starting the app and saving a connection to a private address asks for nothing" bad "dialog shown: ${shown:-no}, granted=$(ln_granted)" ;;
            *) stop_here "the connection to the private address could not be saved: $line" ;;
        esac

        # 2. the refusal: a plain sentence, no timeout
        STEP_ARGS=$private_host
        run_step_dialog localnet-ask deny 60
        STEP_ARGS=
        case "$line" in
            *"localnet-ask: ok refused: "*"not allowed to reach $private_host"*"local network"*"Nearby devices"*"Android settings"*)
                [ -n "$shown" ] && [ "$(ln_granted)" = false ] \
                    && check "the first connection to a private address shows the system's dialog; Don't allow gives a plain sentence [${line#*refused: }]" ok \
                    || check "the first connection to a private address shows the system's dialog; Don't allow gives a plain sentence" bad "dialog shown: ${shown:-no}, granted=$(ln_granted)" ;;
            *) check "the first connection to a private address shows the system's dialog; Don't allow gives a plain sentence" bad "$line (dialog shown: ${shown:-no})" ;;
        esac

        # 3. Allow in the dialog: the connection is made
        before_allow=$(logins)
        run_step_dialog ssh-connect allow 90
        case "$line" in
            *"ssh-connect: ok connected"*)
                after_allow=$(logins)
                [ -n "$shown" ] && [ "$(ln_granted)" = true ] && [ "$after_allow" -gt "$before_allow" ] \
                    && check "Allow in the dialog: the saved connection to the private address connects without adb reverse (server logins $before_allow before, $after_allow after)" ok \
                    || check "Allow in the dialog: the saved connection to the private address connects" bad "dialog shown: ${shown:-no}, granted=$(ln_granted), logins $before_allow before, $after_allow after" ;;
            *) check "Allow in the dialog: the saved connection to the private address connects" bad "$line (dialog shown: ${shown:-no}, granted=$(ln_granted))" ;;
        esac

        # 4. the permission taken away again (the system ends the app's process): the next connection asks again, Don't allow fails the pane
        adbd shell pm revoke "$PKG" android.permission.ACCESS_LOCAL_NETWORK >/dev/null 2>&1
        sleep 4
        [ "$(ln_granted)" = false ] && check "the permission is revoked again" ok || check "the permission is revoked again" bad "granted=$(ln_granted)"
        expect_ok ssh-unlock prompt "the vault is unlocked again after the app was ended (system prompt, the PIN)" || stop_here "the vault could not be unlocked"
        before_deny=$(logins)
        run_step_dialog ssh-connect deny 90
        sleep 3
        case "$line" in
            *"ssh-connect"*"the pane ended as failed"*)
                [ -n "$shown" ] && [ "$(logins)" = "$before_deny" ] \
                    && check "Don't allow: the pane fails at once with no login at the server and the app keeps running" ok \
                    || check "Don't allow: the pane fails at once with no login at the server" bad "dialog shown: ${shown:-no}, logins $before_deny before, $(logins) after" ;;
            *) check "Don't allow: the pane fails at once with no login at the server" bad "$line (dialog shown: ${shown:-no})" ;;
        esac
        [ -n "$(adbd shell pidof "$PKG" | tr -d '\r')" ] && check "after the refusal the app is still running (no crash)" ok || check "after the refusal the app is still running (no crash)" bad "no process"
        adbd logcat -d 2>/dev/null | grep -q 'FATAL EXCEPTION' && check "the log shows no crash" bad "a FATAL EXCEPTION is in the log" || check "the log shows no crash" ok

        # 4b. two "Don't allow" in a row: the system stops showing the dialog, and the next question must be answered at once with the
        # sentence (the Kotlin side must not wait for a dialog that never comes, which would be its two-minute give-up). Step 4 was the
        # first refusal after the revoke; a second question is answered with Don't allow again if the dialog still shows.
        STEP_ARGS=$private_host
        run_step_dialog localnet-ask deny 150
        case "$line" in
            *"localnet-ask: ok refused: "*) echo "e2e ssh: the second refusal in a row: dialog shown: ${shown:-no}" ;;
            *) check "a second Don't allow in a row is a refusal" bad "$line (dialog shown: ${shown:-no})" ;;
        esac
        t0=$(date +%s)
        run_step_dialog localnet-ask none 150
        t1=$(date +%s)
        STEP_ARGS=
        case "$line" in
            *"localnet-ask: ok refused: "*"not allowed to reach $private_host"*"Nearby devices"*)
                if [ -z "$shown" ] && [ $((t1 - t0)) -le 15 ] && [ "$(ln_granted)" = false ]; then
                    check "after two Don't allow the next connection fails at once with the sentence and no dialog ($((t1 - t0)) s, no two-minute wait)" ok
                else
                    check "after two Don't allow the next connection fails at once with the sentence and no dialog" bad "$((t1 - t0)) s, dialog shown: ${shown:-no}, granted=$(ln_granted)"
                fi
                ;;
            *) check "after two Don't allow the next connection fails at once with the sentence and no dialog" bad "$line ($((t1 - t0)) s, dialog shown: ${shown:-no})" ;;
        esac

        # 5. the way back: the permission allowed in the settings (pm grant does what the switch there does), and the connection is made
        adbd shell pm grant "$PKG" android.permission.ACCESS_LOCAL_NETWORK >/dev/null 2>&1
        sleep 3
        before_settings=$(logins)
        run_step_dialog ssh-connect none 90
        case "$line" in
            *"ssh-connect: ok connected"*)
                [ -z "$shown" ] && [ "$(logins)" -gt "$before_settings" ] \
                    && check "allowed in the settings: the connection is made and no dialog shows (server logins $before_settings before, $(logins) after)" ok \
                    || check "allowed in the settings: the connection is made and no dialog shows" bad "dialog shown: ${shown:-no}, logins $before_settings before, $(logins) after" ;;
            *) check "allowed in the settings: the connection is made and no dialog shows" bad "$line (dialog shown: ${shown:-no})" ;;
        esac
    fi
    stop_app
    # The PIN is cleared while the emulator is still there, the key goes with the app's folder at the next install.
    adbd shell locksettings clear --old "$PIN" >/dev/null && pin_set=
    elif [ "$SECTION" = tls ]; then
    # ---- the tls section ------------------------------------------------------------------------------------------------
    echo "e2e tls: image API $sdk; the PIN $PIN is set by this script (and cleared again) for the vault steps"
    command -v openssl >/dev/null 2>&1 || die "openssl is missing: the throwaway TLS server needs it"
    certdir="$tmp/tls"
    mkdir -m 700 "$certdir" || die "no private folder for the certificate"
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 -subj /CN=127.0.0.1 \
        -addext subjectAltName=IP:127.0.0.1 -keyout "$certdir/key.pem" -out "$certdir/cert.pem" >/dev/null 2>&1 \
        || die "openssl could not make the self-signed certificate (an OpenSSL with -pkeyopt and -addext is needed)"
    # Bound to the loopback address of the Mac: nothing else on the network can reach it. The emulator reaches it at its own
    # loopback address, through the forward of adb reverse.
    openssl s_server -accept 127.0.0.1:8443 -cert "$certdir/cert.pem" -key "$certdir/key.pem" -www >"$tmp/server.log" 2>&1 &
    server_pid=$!
    adbd reverse tcp:8443 tcp:8443 >/dev/null || die "adb reverse did not work"
    reversed=1
    waited=0
    while [ "$waited" -lt 10 ] && ! grep -q ACCEPT "$tmp/server.log" 2>/dev/null; do
        sleep 1
        waited=$((waited + 1))
    done
    grep -q ACCEPT "$tmp/server.log" 2>/dev/null || die "the throwaway TLS server did not start on 127.0.0.1:8443 (is the port in use?): $(head -n 3 "$tmp/server.log" | tr '\n' ' ')"
    echo "e2e tls: a TLS server with a self-signed certificate (EC P-256, valid one day) listens on 127.0.0.1:8443 of the Mac, seen from the emulator as its own 127.0.0.1:8443 (adb reverse)"
    # The attempts the server has seen: its start and every connection (a refused certificate shows as an alert line).
    attempts() {
        n=$(grep -c -E 'ACCEPT|error:' "$tmp/server.log" 2>/dev/null)
        echo "${n:-0}"
    }

    expect_ok vault-info none "the self-test answers: the state of the new app" || stop_here "the self-test did not start"
    case "$line" in
        *"screen_lock=true"*) stop_here "the device already has a screen lock; this script never changes a lock it did not set" ;;
    esac

    # a. the verdict on a certificate the system does not trust
    before=$(attempts)
    expect_ok tls-untrusted none "both clients refuse a self-signed certificate, as an error that names the certificate" || true
    sleep 1
    after=$(attempts)
    if [ "$after" -gt "$before" ]; then
        check "the server saw the connection attempts of the clients ($((after - before)) lines in its log)" ok
    else
        check "the server saw the connection attempts of the clients" bad "its log did not grow"
    fi

    # b. the verdict on a certificate the system trusts
    # (A TCP connect decides; no downloader tool is used in these scripts, the stand-in test refuses one.)
    if nc -z -w 5 example.com 443 >/dev/null 2>&1; then
        expect_ok tls-public none "both clients get an HTTP answer from a public site: the system's trust store accepts it" || true
    else
        skipped "tls-public" "the Mac cannot open a connection to example.com port 443, and the emulator goes through the Mac's network"
    fi
    # A public chain whose leaf carries only a revocation-list address: it passes only when the list can be fetched.
    if nc -z -w 5 letsencrypt.org 443 >/dev/null 2>&1; then
        expect_ok tls-public-crl none "a public chain with only a revocation-list address is accepted by both clients" || true
    else
        skipped "tls-public-crl" "the Mac cannot open a connection to letsencrypt.org port 443, and the emulator goes through the Mac's network"
    fi

    # c. a PIN, the protected vault, the sync saved
    adbd shell locksettings set-pin "$PIN" >/dev/null || stop_here "locksettings set-pin did not work on this image"
    pin_set=1
    sleep 5
    expect_ok vault-create prompt "a screen lock exists: the first unlock makes a protected vault (system prompt, the PIN)" || stop_here "the vault could not be made"
    expect_ok sync-save none "the save through the real path is refused as a certificate error and keeps nothing; the account is put in place" || stop_here "the sync could not be set up"
    HOMEREL=$(as_app 'find . -maxdepth 3 -type d -name home' | head -n 1 | sed 's|^\./||')
    [ -n "$HOMEREL" ] && rel_parent=$(dirname "$HOMEREL") || rel_parent=.
    # The log of the step that held the canary as a password is searched now, before the next step clears it.
    canary=$(as_app "cat $rel_parent/selftest-canary" | head -n 1)
    case "$canary" in
        HW-CANARY-????????????????????????????????) ;;
        *) stop_here "the canary file was not written ('$canary')" ;;
    esac
    in_log=$(adbd logcat -d 2>/dev/null | grep -c -F "$canary")
    [ "$in_log" = 0 ] && check "the canary is not in the log of the save step" ok \
        || check "the canary is not in the log of the save step" bad "$in_log lines"
    stop_app

    # d. restart: the vault is locked, the sync is paused, the server sees nothing
    before=$(attempts)
    expect_ok sync-paused none "after the restart the vault is locked and the sync is paused, with no error text" 60 || stop_here "the paused state was not reached"
    sleep 2
    after=$(attempts)
    if [ "$after" = "$before" ]; then
        check "the server saw no connection from the app while the sync was paused" ok
    else
        check "the server saw no connection from the app while the sync was paused" bad "its log grew from $before to $after lines"
    fi

    # e. the unlock starts one run that reaches the TLS handshake
    expect_ok sync-resume prompt "the unlock (system prompt, PIN) starts one sync run, which reaches the server and refuses its certificate" 120 || true
    waited=0
    while [ "$waited" -lt 15 ] && [ "$(attempts)" = "$after" ]; do
        sleep 1
        waited=$((waited + 1))
    done
    if [ "$(attempts)" -gt "$after" ]; then
        check "the server's log shows the connection attempt of the resumed run" ok
    else
        check "the server's log shows the connection attempt of the resumed run" bad "its log did not grow after the unlock"
    fi

    # f. the canary, used as the sync's password and passphrase, is nowhere
    app_pid=$(adbd shell pidof "$PKG" | tr -d '\r')
    echo "e2e tls: canary scan of: the app's data folder (every file but the canary's own), its folder on the shared storage, the whole log, /proc/$app_pid/environ, the argument lists of every process"
    in_log=$(adbd logcat -d 2>/dev/null | grep -c -F "$canary")
    [ "$in_log" = 0 ] && check "the canary is not in the log" ok \
        || check "the canary is not in the log" bad "$in_log lines: $(adbd logcat -d 2>/dev/null | grep -F "$canary" | head -n 2 | sed "s/$canary/<canary>/g" | cut -c1-240)"
    in_files=$(as_app "grep -rlaF $canary . --exclude=selftest-canary 2>/dev/null" | head -n 3)
    [ -z "$in_files" ] && check "the canary is in no file of the app's data folder" ok || check "the canary is in no file of the app's data folder" bad "found in: $in_files"
    control=$(as_app "grep -rlaF $canary . 2>/dev/null" | head -n 3)
    { [ "$control" = "./selftest-canary" ] || [ "$control" = "selftest-canary" ]; } \
        && check "the scan can find the canary: it finds exactly the canary's own file when that is not excluded" ok \
        || check "the scan can find the canary: it finds exactly the canary's own file when that is not excluded" bad "found: $control"
    shared=$(adbd shell "grep -rlaF $canary /sdcard/Android/data/$PKG 2>/dev/null" | tr -d '\r' | head -n 3)
    [ -z "$shared" ] && check "the canary is in no file of the app's folder on the shared storage" ok || check "the canary is in no file of the app's folder on the shared storage" bad "found in: $shared"
    in_env=$(as_app "cat /proc/$app_pid/environ" | grep -a -c -F "$canary")
    [ "$in_env" = 0 ] && check "the canary is not in the environment of the app's process" ok || check "the canary is not in the environment of the app's process" bad "$in_env matches"
    in_args=$(adbd shell ps -A -o PID,ARGS 2>/dev/null | tr -d '\r' | grep -c -F "$canary")
    [ "$in_args" = 0 ] && check "the canary is in no process's argument list" ok || check "the canary is in no process's argument list" bad "$in_args matches"

    # the PIN is cleared while the emulator is still there, and the app stopped
    stop_app
    adbd shell locksettings clear --old "$PIN" >/dev/null && pin_set=
    elif [ "$SECTION" = opener ]; then
    # ---- the opener section ---------------------------------------------------------------------------------------------------
    echo "e2e opener: image API $sdk; the link opener of the host over the real plugin, a browser of the image, and every browser disabled in turn"
    # The package of the activity that is resumed (in front). The line is `topResumedActivity=ActivityRecord{... u0 <pkg>/<class> t<n>}`
    # on current images and `mResumedActivity: ActivityRecord{...}` on older ones; the first of them wins.
    resumed_pkg() {
        adbd shell dumpsys activity activities | tr -d '\r' | grep -E 'topResumedActivity|mResumedActivity|ResumedActivity:' | head -n 1 \
            | sed -n 's|.* \([A-Za-z][A-Za-z0-9_.]*\)/[A-Za-z0-9_.$]*.*|\1|p'
    }
    # Wait up to <seconds> for the package in front to be (or not to be) the app's.
    wait_front() { # <app|other> <seconds>
        waited=0
        while [ "$waited" -lt "$2" ]; do
            front=$(resumed_pkg)
            if [ "$1" = app ]; then
                [ "$front" = "$PKG" ] && return 0
            else
                [ -n "$front" ] && [ "$front" != "$PKG" ] && return 0
            fi
            sleep 1
            waited=$((waited + 1))
        done
        front=$(resumed_pkg)
        return 1
    }
    # The packages with an activity that resolves a browsable https view, one per line.
    browsers() {
        adbd shell cmd package query-activities --brief -a android.intent.action.VIEW -d https://example.com/ -c android.intent.category.BROWSABLE \
            | tr -d '\r' | grep '/' | sed 's|^[[:space:]]*||; s|/.*||' | grep -v -e '[[:space:]]' | sort -u
    }
    back_to_app() {
        adbd shell am start -W -n "$PKG/$ACTIVITY" >/dev/null 2>&1
        wait_front app 15 || true
    }

    opener_list="$tmp/disabled-by-this-run"
    : >"$opener_list"
    adbd shell pm list packages -d | tr -d '\r' | sort >"$tmp/disabled-before"
    echo "e2e opener: packages disabled before the run: $(wc -l <"$tmp/disabled-before" | tr -d ' ')"
    found=$(browsers)
    echo "e2e opener: activities that resolve a browsable https view on this image: $(echo "$found" | tr '\n' ' ')"

    # a. the opener path opens a browser
    if [ -z "$found" ]; then
        skipped "open-link opens a browser" "no package of the image resolves a browsable https view, so there is nothing to open"
    else
        run_step open-link none 60
        case "$line" in
            *"open-link: ok opened"*)
                if wait_front other 20; then
                    check "open-link answers opened and the activity in front is the package $front, not the app's" ok
                else
                    check "open-link answers opened and an activity of another package comes to the front" bad "in front: '${front:-none}'"
                fi
                ;;
            *) check "open-link answers opened" bad "$line" ;;
        esac
    fi
    back_to_app

    # b. the plugin refuses by itself
    run_step open-link-refused none 60
    case "$line" in
        *"open-link-refused: ok"*)
            sleep 3
            front=$(resumed_pkg)
            if [ "$front" = "$PKG" ]; then
                check "the plugin rejected intent:, javascript:, file:, an over-long, a blank and an upper-case INTENT: address with its fixed word and no activity started (in front: the app) [${line#*"open-link-refused: ok "}]" ok
            else
                check "the plugin refused every address by itself and the app stayed in front" bad "in front: '${front:-none}'"
            fi
            ;;
        *) check "the plugin rejects every address it must refuse, by itself" bad "$line" ;;
    esac
    back_to_app

    # c. no browser at all
    if [ -z "$found" ]; then
        # The image has none, so the answer is the no-app word without anything disabled.
        run_step open-link none 60
        case "$line" in
            *"open-link: ok no_app"*) check "with no browser on the image open-link answers no_app" ok ;;
            *) check "with no browser on the image open-link answers no_app" bad "$line" ;;
        esac
    else
        undone=
        for pkg in $found; do
            # Named in the list first, so that a run that ends in the middle still enables it again.
            echo "$pkg" >>"$opener_list"
            adbd shell pm disable-user --user 0 "$pkg" >"$tmp/disable.out" 2>&1 || true
            grep -q 'new state: disabled-user' "$tmp/disable.out" || undone="$undone $pkg"
        done
        left=$(browsers)
        if [ -n "$undone" ] || [ -n "$left" ]; then
            skipped "open-link answers no_app with every browser disabled" "could not disable:${undone:-}; still resolving: $(echo "$left" | tr '\n' ' ')"
        else
            run_step open-link none 60
            case "$line" in
                *"open-link: ok no_app"*) check "with every browsable https handler disabled open-link answers no_app (ActivityNotFoundException) [$(echo "$found" | tr '\n' ' ')]" ok ;;
                *) check "with every browsable https handler disabled open-link answers no_app" bad "$line" ;;
            esac
        fi
        # d. every package comes back
        while IFS= read -r pkg; do
            [ -n "$pkg" ] && adbd shell pm enable --user 0 "$pkg" >/dev/null 2>&1
        done <"$opener_list"
        if [ "$(browsers | sort -u | tr '\n' ' ')" = "$(echo "$found" | tr '\n' ' ')" ]; then
            check "after the run the same activities resolve a browsable https view again" ok
        else
            check "after the run the same activities resolve a browsable https view again" bad "now: $(browsers | tr '\n' ' ')"
        fi
    fi
    adbd shell pm list packages -d | tr -d '\r' | sort >"$tmp/disabled-after"
    if cmp -s "$tmp/disabled-before" "$tmp/disabled-after"; then
        check "the list of disabled packages after the run is the list before it" ok
    else
        check "the list of disabled packages after the run is the list before it" bad "$(diff "$tmp/disabled-before" "$tmp/disabled-after" | tr '\n' ' ' | cut -c1-200)"
    fi
    back_to_app
    stop_app
    elif [ "$SECTION" = handover ]; then
    # ---- the handover section -------------------------------------------------------------------------------------------------
    echo "e2e handover: image API $sdk; the system's own document dialog (the documents app of the image) is driven with uiautomator"
    dl=/sdcard/Download
    dialog_up() { adbd shell dumpsys window | grep mCurrentFocus | grep -qi documentsui; }
    handover_listing() { as_app "ls -l home/handover 2>/dev/null" | awk 'NR > 1 { print $1, $5, $NF }' | sort; }
    sha_device() { adbd exec-out run-as "$PKG" cat "$1" 2>/dev/null | shasum -a 256 | cut -d ' ' -f 1; }
    sha_mac() { shasum -a 256 "$1" | cut -d ' ' -f 1; }

    # The open dialog: the file is in the list of recent files, or it is found by opening the roots drawer and the root `Downloads`,
    # at most three tries.
    want_name=
    drive_open() {
        tries=0
        while [ "$tries" -lt 3 ]; do
            ui_tap_text "$want_name" && return 0
            ui_tap_text "Show roots" && {
                sleep 1
                ui_tap_text "Downloads"
            }
            sleep 2
            tries=$((tries + 1))
        done
        return 1
    }
    # The create dialog: the button Save of the dialog (the system draws its text in capitals, so the resource id is the way in).
    drive_save() {
        ui_tap_text "id:android:id/button1" && return 0
        ui_tap_text "SAVE" && return 0
        ui_tap_text "Save"
    }
    drive_back() {
        adbd shell input keyevent KEYCODE_BACK
        return 0
    }
    # run_dialog_step <step> <driver> [seconds]: start the step, wait for the focused window of the documents app, call the driver
    # once, and wait for the line the step logs. A driver that cannot do its work (a node was not found) presses Back so that the step
    # ends, and the check is `not run`. Sets $line and $driven (ok, notrun, none when no dialog showed).
    run_dialog_step() {
        step=$1
        driver=$2
        limit=${3:-90}
        driven=none
        drives=0
        drove_at=0
        adbd logcat -c >/dev/null 2>&1
        adbd shell am start -W -n "$PKG/$ACTIVITY" --es holzwave_selftest "$step" >/dev/null 2>&1 || die "the activity did not start for $step"
        waited=0
        line=
        while [ "$waited" -lt "$limit" ]; do
            line=$(step_line "$step")
            [ -n "$line" ] && break
            # The driver acts once the dialog is up. If the dialog is still in front 10 s after a successful drive (the tap came while
            # the list was still being drawn and chose nothing), it is driven again, at most three times in all.
            if { [ "$driven" = none ] || { [ "$driven" = ok ] && [ "$drives" -lt 3 ] && [ $((waited - drove_at)) -ge 10 ]; }; } && dialog_up; then
                sleep 2
                if "$driver"; then
                    driven=ok
                    drives=$((drives + 1))
                    drove_at=$waited
                else
                    driven=notrun
                    adbd shell input keyevent KEYCODE_BACK
                fi
            fi
            sleep 1
            waited=$((waited + 1))
        done
        if [ -z "$line" ]; then
            # What the screen and the log held when nothing came: the window in front, and the last lines of the app's own self-test log.
            echo "e2e $SECTION: no answer of $step after $limit s; window in front: $(adbd shell dumpsys window | grep mCurrentFocus | head -n 1 | tr -d '\r'); dialog driven: $driven" >&2
            adbd logcat -d 2>/dev/null | grep -i "holzwave-selftest" | tail -n 5 | cut -c1-240 >&2
            line="holzwave-selftest $step: FAIL no line in the log after $limit s"
        fi
    }
    # The back of a focus: after a step the app is in front again before the next one starts.
    wait_app_front() {
        waited=0
        while [ "$waited" -lt 30 ]; do
            adbd shell dumpsys window | grep mCurrentFocus | grep -q "$PKG/$ACTIVITY" && return 0
            sleep 1
            waited=$((waited + 1))
        done
        return 1
    }

    command -v shasum >/dev/null 2>&1 || die "shasum is missing (the checksums of the copies are made with it)"
    head -c 1048576 /dev/urandom >"$tmp/hw-handover-test.bin" || die "no random bytes for the test file"
    src_sha=$(sha_mac "$tmp/hw-handover-test.bin")
    adbd push "$tmp/hw-handover-test.bin" "$dl/hw-handover-test.bin" >/dev/null || die "the test file could not be pushed to the emulator"
    echo "e2e handover: the test file hw-handover-test.bin (1 MiB of random bytes, SHA-256 ${src_sha}) is in $dl on the emulator"
    # The app is started once, so that its folders exist and the self-test route answers.
    expect_ok vault-info none "the self-test answers" || stop_here "the self-test did not start"

    # a. an open
    want_name=hw-handover-test.bin
    run_dialog_step handover-in drive_open
    got_first=
    case "$driven:$line" in
        ok:*"handover-in: ok done name=\"hw-handover-test.bin\" size=1048576 "*)
            check "an open: the chosen file is copied, the host reports its name and its size [${line#*"handover-in: ok "}]" ok
            got_first=1
            ;;
        notrun:* | none:*) skipped "an open through the dialog" "the dialog could not be driven (driven=$driven; $line)" ;;
        *) check "an open: the chosen file is copied" bad "$line" ;;
    esac
    wait_app_front || die "the app did not come back to the front after the dialog"

    # b. the checksum of the copy
    if [ -n "$got_first" ]; then
        copy_sha=$(sha_device home/handover/hw-handover-test.bin)
        [ "$copy_sha" = "$src_sha" ] && check "the copy in home/handover has the SHA-256 of the source" ok \
            || check "the copy in home/handover has the SHA-256 of the source" bad "source $src_sha, copy '$copy_sha'"
        # c. the mode, and no staging file
        listing=$(as_app "ls -la home/handover")
        mode=$(echo "$listing" | awk '$NF == "hw-handover-test.bin" { print $1 }')
        [ "$mode" = "-rw-------" ] && check "the copy has mode -rw------- (the app alone reads it)" ok \
            || check "the copy has mode -rw-------" bad "mode '$mode'"
        if echo "$listing" | awk 'NR > 1 { print $NF }' | grep -q '^\.incoming-'; then
            check "no staging file is left in the folder" bad "$(echo "$listing" | grep incoming)"
        else
            check "no staging file is left in the folder" ok
        fi
        before_second=$(handover_listing)

        # d. a second copy of the same file is numbered
        run_dialog_step handover-in drive_open
        case "$driven:$line" in
            ok:*"handover-in: ok done name=\"hw-handover-test.bin\" size=1048576 shown=\"~/handover/hw-handover-test-2.bin\" renamed=true"*)
                second_sha=$(sha_device home/handover/hw-handover-test-2.bin)
                first_sha=$(sha_device home/handover/hw-handover-test.bin)
                if [ "$second_sha" = "$src_sha" ] && [ "$first_sha" = "$src_sha" ]; then
                    check "a second copy of the same file is numbered hw-handover-test-2.bin, has the same checksum, and the first copy is unchanged" ok
                else
                    check "a second copy is numbered and both copies have the checksum of the source" bad "first '$first_sha', second '$second_sha'"
                fi
                ;;
            notrun:* | none:*) skipped "the second copy" "the dialog could not be driven (driven=$driven; $line)" ;;
            *) check "a second copy of the same file is numbered" bad "$line" ;;
        esac
        wait_app_front || die "the app did not come back to the front after the dialog"
        before_cancel=$(handover_listing)

        # e. a dismissed dialog
        run_dialog_step handover-in drive_back
        case "$driven:$line" in
            ok:*"handover-in: ok cancelled"*)
                [ "$(handover_listing)" = "$before_cancel" ] && check "a dismissed dialog is cancelled and the folder is exactly as before" ok \
                    || check "a dismissed dialog changes nothing" bad "the folder changed"
                ;;
            none:*) skipped "the dismissed dialog" "no dialog showed" ;;
            *) check "a dismissed dialog is cancelled" bad "$line" ;;
        esac
        wait_app_front || die "the app did not come back to the front after the dialog"

        # f. a file above the limit
        adbd shell truncate -s 300M "$dl/hw-big.bin" >/dev/null 2>&1
        before_big=$(handover_listing)
        want_name=hw-big.bin
        run_dialog_step handover-in drive_open 120
        case "$driven:$line" in
            ok:*"handover-in: ok too_large name=\"hw-big.bin\""*)
                [ "$(handover_listing)" = "$before_big" ] && check "a file of 300 MiB is refused as too_large with its name and nothing new is in the folder [${line#*"handover-in: ok "}]" ok \
                    || check "a file above the limit adds nothing" bad "the folder changed"
                ;;
            notrun:* | none:*) skipped "the file above the limit" "the dialog could not be driven (driven=$driven; $line)" ;;
            *) check "a file above the limit is refused as too_large" bad "$line" ;;
        esac
        wait_app_front || die "the app did not come back to the front after the dialog"
    else
        skipped "the checks b to f, which need the first copy" "the first open could not be driven"
    fi

    # g. a name with a space and a letter outside ASCII
    odd="hw sp\303\244ce.bin"
    odd_name=$(printf "$odd")
    head -c 4096 /dev/urandom >"$tmp/$odd_name" || die "no random bytes for the second test file"
    odd_sha=$(sha_mac "$tmp/$odd_name")
    adbd push "$tmp/$odd_name" "$dl/$odd_name" >/dev/null || die "the file with the odd name could not be pushed"
    want_name=$odd_name
    run_dialog_step handover-in drive_open
    case "$driven:$line" in
        ok:*"handover-in: ok done "*)
            seen_name=$(echo "$line" | sed -n 's/.*handover-in: ok done name="\([^"]*\)".*/\1/p')
            case "$seen_name" in
                */* | *\\* | "") check "a name with a space and a letter outside ASCII keeps no separator" bad "name '$seen_name'" ;;
                *)
                    final=$(as_app "ls home/handover" | grep -F -x -- "$seen_name" | head -n 1)
                    if [ "$final" = "$seen_name" ] && [ "$(sha_device "home/handover/$seen_name")" = "$odd_sha" ]; then
                        check "a name with a space and a letter outside ASCII is copied in as '$seen_name' (the cleaned name, no separator), with the checksum of the source" ok
                    else
                        check "the file with the odd name is in the folder under the name the host reported" bad "reported '$seen_name', found '$final'"
                    fi
                    ;;
            esac
            ;;
        notrun:* | none:*) skipped "the odd name" "the dialog could not be driven (driven=$driven; $line)" ;;
        *) check "a name with a space and a letter outside ASCII is copied in" bad "$line" ;;
    esac
    wait_app_front || die "the app did not come back to the front after the dialog"

    # h. a copy out
    adbd shell "rm -f $dl/hw-out-test.bin" >/dev/null 2>&1
    run_dialog_step handover-out drive_save
    case "$driven:$line" in
        ok:*"handover-out: ok done name=\"hw-out-test.bin\" size=4096 "*)
            if adbd pull "$dl/hw-out-test.bin" "$tmp/hw-out-pulled.bin" >/dev/null 2>&1; then
                pattern_sha=
                if command -v perl >/dev/null 2>&1; then
                    perl -e 'binmode STDOUT; print map { chr } ((0 .. 255) x 16)' >"$tmp/hw-out-pattern.bin" && pattern_sha=$(sha_mac "$tmp/hw-out-pattern.bin")
                fi
                made_sha=$(sha_device home/hw-out-test.bin)
                pulled_sha=$(sha_mac "$tmp/hw-out-pulled.bin")
                pulled_size=$(wc -c <"$tmp/hw-out-pulled.bin" | tr -d ' ')
                if [ -n "$pattern_sha" ] && [ "$pulled_sha" = "$pattern_sha" ] && [ "$pulled_size" = 4096 ]; then
                    check "a copy out: the file pulled from the Download folder has the SHA-256 and the size (4096 bytes) of the pattern the step wrote" ok
                elif [ -z "$pattern_sha" ] && [ "$pulled_sha" = "$made_sha" ] && [ "$pulled_size" = 4096 ]; then
                    check "a copy out: the file pulled from the Download folder equals the file in the shell's folder (perl is missing, the pattern itself was not recomputed)" ok
                else
                    check "a copy out: the pulled file equals the pattern" bad "pulled $pulled_sha ($pulled_size bytes), written $made_sha, pattern '$pattern_sha'"
                fi
            else
                check "a copy out: the saved file could be pulled from the Download folder" bad "adb pull failed"
            fi
            ;;
        notrun:* | none:*) skipped "a copy out through the create dialog" "the dialog could not be driven (driven=$driven; $line)" ;;
        *) check "a copy out through the create dialog" bad "$line" ;;
    esac
    wait_app_front || true
    stop_app
    else
    # ---- the clipboard section --------------------------------------------------------------------------------------------------
    echo "e2e clipboard: image API $sdk"
    expect_ok clipboard-roundtrip none "the clipboard is written and read back through the plugin as plain text, a text over 512 KiB is refused and the first text stays" \
        || stop_here "the clipboard step did not run"
    case "$line" in
        *"sensitive=true"*)
            if [ "$sdk" -ge 33 ]; then
                check "the clip carries the sensitive mark on API $sdk (Android 13 and later hide its preview)" ok
            else
                check "the clip carries the sensitive mark only from API 33" bad "API $sdk reported sensitive=true"
            fi
            ;;
        *"sensitive=false"*)
            if [ "$sdk" -lt 33 ]; then
                check "below API 33 the clip carries no sensitive mark (the system has none; the text is written all the same)" ok
            else
                check "the clip carries the sensitive mark on API $sdk" bad "sensitive=false"
            fi
            ;;
        *) check "the step reports whether the clip is marked sensitive" bad "$line" ;;
    esac
    dump=$(adbd shell dumpsys clipboard 2>/dev/null | tr -d '\r')
    if echo "$dump" | grep -q -F "holzwave clipboard test"; then
        echo "e2e clipboard: information: dumpsys clipboard lists the test text ($(echo "$dump" | wc -l | tr -d ' ') lines)"
    else
        echo "e2e clipboard: information: dumpsys clipboard does not list the test text ($(echo "$dump" | wc -l | tr -d ' ') lines; not a pass condition)"
    fi
    stop_app
    fi
fi

end_time=$(date +%s)
echo "e2e $SECTION: $((end_time - start_time)) s"
if [ "$fails" -ne 0 ]; then
    echo "e2e $SECTION: $fails check(s) failed" >&2
    exit 1
fi
if [ "${notrun:-0}" -ne 0 ]; then
    echo "e2e $SECTION: ok ($notrun check(s) not run, named above)"
else
    echo "e2e $SECTION: ok"
fi
