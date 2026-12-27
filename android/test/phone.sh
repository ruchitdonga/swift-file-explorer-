#!/bin/bash
# An emulated phone (called "phone") sends files to a real Swift on this
# machine. For the test machines of GitHub: see .github/workflows/phone.yml.
cd "$(dirname "$0")/../.." || exit 1
export PATH="$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"
# Plain bytes: no character in a text can make grep skip the line.
export LC_ALL=C
W=$(mktemp -d); mkdir -p shots "$W"/{home/Downloads,cfg,f}; bad=0
P=io.github.ruchitdonga.swift

ok() { if eval "$2"; then echo "PASS  $1"; else echo "FAIL  $1"; bad=1; phone "fail-${3:-x}"; pc "fail-pc-${3:-x}"; fi; }
show() { convert "$1" -resize 50% -quality 80 "shots/$2.jpg"; echo; base64 -w 3000 "shots/$2.jpg" | sed "s/^/SHOT:$2:/"; }
phone() { adb exec-out screencap -p > "$W/s.png"; show "$W/s.png" "$1"; }
pc() { import -window root "$W/p.png"; show "$W/p.png" "$1"; }
# Where on the phone is this text? Waits for it. (Android 9 writes a text with
# quotation marks in it between single ones.)
at() {
    local i b
    for i in $(seq "${2:-12}"); do
        adb exec-out uiautomator dump /dev/tty 2>/dev/null | sed 's/<node/\n<node/g' > "$W/ui"
        b=$(grep -aiE "(text|content-desc)=[\"']$1" "$W/ui" | head -1 | grep -aoE 'bounds="[^"]*"' | grep -oE '[0-9]+' | tr '\n' ' ')
        [ -n "$b" ] && { set -- $b; echo $((($1 + $3) / 2)) $((($2 + $4) / 2)); return 0; }
        sleep 1
    done
    echo "not on the phone: $1; there is: $(grep -aoE 'text="[^"]+"' "$W/ui" | tr '\n' ' ' | cut -c1-600)" >&2
    return 1
}
tap() { local p; p=$(at "$1") && adb shell input tap $p; sleep 1; }
got() { local i; for i in $(seq "${3:-20}"); do cmp -s "$1" "$W/home/Downloads/$2" && return 0; sleep 1; done; ls -la "$W/home/Downloads"; return 1; }

# The PC.
export HOME_=$HOME DISPLAY=:77
Xvfb :77 -screen 0 1200x760x24 -nolisten tcp >/dev/null 2>&1 &
printf 'window_size = [1200.0, 760.0]\ncheck_updates = false\nanimations = false\nnearby_receive = true\nnearby_auto = true\nnearby_name = "Living room"\n' > "$W/cfg/settings.toml"
sleep 1
env HOME="$W/home" XDG_CONFIG_HOME="$W/home/.config" XDG_DATA_HOME="$W/home/.local/share" XDG_CACHE_HOME="$W/home/.cache" \
    SWIFT_CONFIG_DIR="$W/cfg" target/debug/swift "$W/f" > "$W/swift.log" 2>&1 &
swift=$!
accept() { xdotool mousemove "$1" "$2"; sleep .2; xdotool click 1; sleep .4; }

# The phone.
emulator -avd phone -no-window -no-audio -no-boot-anim -no-snapshot -gpu swiftshader_indirect -memory 3072 > "$W/emu.log" 2>&1 &
emu=$!
for i in $(seq 120); do
    [ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = 1 ] && break
    [ "$i" = 120 ] || kill -0 $emu 2>/dev/null || { echo "FAIL  the emulator stopped"; tail -30 "$W/emu.log"; exit 1; }
    [ "$i" = 120 ] && { echo "FAIL  Android didn't start"; tail -30 "$W/emu.log"; exit 1; }
    sleep 2
done
echo "booted after $SECONDS s"
adb shell getprop ro.build.version.release
for s in window_animation_scale transition_animation_scale animator_duration_scale; do adb shell settings put global $s 0; done
# Slow machines: no "isn't responding" windows of other apps over ours.
adb shell settings put global hide_error_dialogs 1
adb shell svc power stayon true; adb shell input keyevent 82; adb shell cmd uimode night yes >/dev/null
sleep 10
ok "installs" 'adb install -r swift.apk | grep Success' install

convert -size 900x700 plasma:orange-blue "$W/holiday picture.jpg"
head -c 150000000 /dev/urandom > "$W/film.mp4"; echo "some notes" > "$W/notes.txt"
adb push "$W/holiday picture.jpg" "$W/notes.txt" "$W/film.mp4" /sdcard/Download/ >/dev/null
for f in "holiday%20picture.jpg" notes.txt film.mp4; do adb shell am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d "file:///sdcard/Download/$f" >/dev/null; done

adb shell am start -W -n $P/.MainActivity | grep -E "Status|TotalTime"
sleep 7; phone start
ok "says what to do when no PC is found" 'at "No PC found yet" >/dev/null' none
adb shell cmd uimode night no >/dev/null; sleep 3; phone light; adb shell cmd uimode night yes >/dev/null; sleep 2

# Choose a file and send it to an address.
choose() {
    tap Files; sleep 3; phone "${2:-picker}"
    at "$1" 4 >/dev/null || { tap "Show roots"; tap "Downloads"; sleep 2; }
    tap "$1"; sleep 2
}
choose "notes.txt"; phone chosen
ok "a file is chosen" 'at "1 file  " >/dev/null' chosen
tap "Or its address"; adb shell input text 10.0.2.2; sleep 1; phone typed; adb shell input keyevent 66
ok "shows the code" 'at "Is this Living room" >/dev/null' code
phone check; sleep 1; pc pc-check
tap "It.s the same"; sleep 2; phone asked; pc pc-asked
# "Remember this PC", then "Accept"; tried where they are in Swift's window.
accept "${REMEMBER_X:-412}" "${REMEMBER_Y:-485}"; accept "${ACCEPT_X:-743}" "${ACCEPT_Y:-526}"
ok "the file arrives" 'got "$W/notes.txt" notes.txt' first
# Newer Androids ask about notifications, once.
at "Allow Swift" 3 >/dev/null 2>&1 && { phone notifications; at "Allow\"" 3 >/dev/null; tap "Allow\""; }
sleep 1; phone sent; pc pc-done
ok "both remember" 'grep -q "\"name\"" "$W/cfg/nearby.json"' remember
tap Done

# A big file, and the screen goes off meanwhile.
share() { adb shell "am start -a android.intent.action.$1 -t '$2' $3 -n $P/.MainActivity" | tail -1; sleep 3; }
choose film.mp4 picker-big
ok "a big file is chosen" 'at "1 file  " >/dev/null' share
phone shared
tap "Or its address"; adb shell input text 10.0.2.2; adb shell input keyevent 66; sleep .8; adb shell input keyevent 26
ok "goes on with the screen off, without a question" 'got "$W/film.mp4" film.mp4 90' big
adb shell input keyevent 224; adb shell input keyevent 82; sleep 2
phone big-sent
adb shell dumpsys activity services $P | grep -c "ServiceRecord" | sed 's/^/services left: /'
ok "the service ends" '! adb shell dumpsys activity services $P | grep -q ServiceRecord' service
adb shell dumpsys meminfo $P | grep -E "TOTAL( PSS)?:? " | head -1
tap Done

share SEND text/plain "--es android.intent.extra.TEXT https://example.org/a"
tap "Or its address"; adb shell input text 10.0.2.2; adb shell input keyevent 66
printf 'https://example.org/a' > "$W/link"
ok "a shared link arrives" 'got "$W/link" "Shared text.txt"' text
tap Done

# Errors in words.
choose "holiday picture.jpg" picker-photo
tap "Or its address"; adb shell input text 8.8.8.8; adb shell input keyevent 66; sleep 1
ok "only the own network" 'at "Or its address|text=.8.8.8.8" >/dev/null' far
kill $swift; sleep 1
adb shell input keyevent 67 67 67 67 67 67 67; adb shell input text 10.0.2.2; adb shell input keyevent 66
ok "says that the PC can't be reached" 'at "Can.{1,6}t reach that PC" >/dev/null' reach
phone unreachable
tap Back
ok "and keeps the files" 'at "1 file  " >/dev/null' keep
ok "never crashed" '! adb logcat -d | grep -A12 "FATAL EXCEPTION" | grep -A12 "'$P'"' crash
adb logcat -d | grep -E "AndroidRuntime|$P" | grep -iE " E | W " | tail -15
grep -i panick "$W/swift.log"
adb emu kill >/dev/null 2>&1
exit $bad
