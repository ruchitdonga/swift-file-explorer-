#!/bin/bash
# Builds the phone app with nothing but Android's own tools (no Gradle, no
# libraries). Needs a JDK and the Android SDK in $ANDROID_HOME.
#
#   android/build.sh <out.apk>
#
# Signed with $ANDROID_KEYSTORE (password in $ANDROID_KEYSTORE_PASSWORD), or,
# without one, with a throwaway key: good for trying, but Android refuses to
# update an app that was signed with another key.
set -euo pipefail
out=$(realpath -m "${1:?where should the apk go?}")
cd "$(dirname "$0")"
newest() { ls -d "$ANDROID_HOME/$1"/$2 | sort -V | tail -1; }
tools=$(newest build-tools '[0-9]*[0-9]')
jar=$ANDROID_HOME/platforms/android-36/android.jar
[ -f "$jar" ] || jar=$ANDROID_HOME/platforms/android-35/android.jar
version=$(grep -m1 '^version' ../Cargo.toml | cut -d'"' -f2)
IFS=. read -r a b c <<<"$version"
code=$((a * 1000000 + b * 1000 + c))
tmp=$(mktemp -d)
trap 'rm -r -- "$tmp"' EXIT

"$tools/aapt2" compile --dir res -o "$tmp/res.zip"
"$tools/aapt2" link -o "$tmp/app.apk" -I "$jar" --manifest AndroidManifest.xml --java "$tmp/gen" \
    --min-sdk-version 26 --target-sdk-version 35 --version-code "$code" --version-name "$version" \
    "$tmp/res.zip"
find src "$tmp/gen" -name '*.java' > "$tmp/files"
javac -Xlint:-options -Xlint:-deprecation -nowarn --release 11 -classpath "$jar" -d "$tmp/classes" @"$tmp/files"
find "$tmp/classes" -name '*.class' > "$tmp/classlist"
"$tools/d8" --release --min-api 26 --lib "$jar" --output "$tmp" @"$tmp/classlist"
(cd "$tmp" && jar uf app.apk classes.dex)
"$tools/zipalign" -f 4 "$tmp/app.apk" "$tmp/aligned.apk"
if [ -z "${ANDROID_KEYSTORE:-}" ]; then
    echo "No key given: signing with a throwaway one" >&2
    export ANDROID_KEYSTORE=$tmp/key.p12 ANDROID_KEYSTORE_PASSWORD=throwaway
    keytool -genkeypair -keystore "$ANDROID_KEYSTORE" -storetype PKCS12 -storepass throwaway \
        -alias swift -keyalg RSA -keysize 2048 -validity 10000 -dname CN=Swift 2>/dev/null
fi
"$tools/apksigner" sign --ks "$ANDROID_KEYSTORE" --ks-pass env:ANDROID_KEYSTORE_PASSWORD \
    --out "$out" "$tmp/aligned.apk"
rm -f "$out.idsig"
ls -l "$out"
