#!/bin/sh
# publish.sh minor|patch|major|X.Y.Z: build a signed release APK where the web page's Phone app sheet offers it. SEIMEI_FLAVOR=fcm|foss picks the push flavor.
# publish.sh release OUT [WEAR_OUT]: foss phone build (and optional Wear OS build) with no server or Firebase built in, at the last published version; the page keeps its APK.
# The signing key is made once and kept outside the repo. Back it up: updates only install over the same key.
# The version name is semver (minor for features, patch for fixes); the version code counts up.
set -eu
out=
wear_out=
case "${1:-}" in
    major|minor|patch) bump=$1 ;;
    [0-9]*.[0-9]*.[0-9]*) bump=set ;;
    release)
        bump=same
        out=${2:?usage: publish.sh release OUT [WEAR_OUT]}
        out=$(readlink -f "$out")
        if [ -n "${3:-}" ]; then wear_out=$(readlink -f "$3"); fi
        ;;
    *) echo "usage: publish.sh minor|patch|major|X.Y.Z, or release OUT [WEAR_OUT]" >&2; exit 2 ;;
esac
here=$(dirname "$(readlink -f "$0")")
state="${XDG_DATA_HOME:-$HOME/.local/share}/seimei"
sign="$state/signing"
mkdir -p "$sign" "$state/app"
chmod 700 "$sign"
if [ ! -f "$sign/signing.properties" ]; then
    pw=$(head -c 24 /dev/urandom | base64 | tr -d '/+=')
    keytool -genkeypair -keystore "$sign/seimei.jks" -alias seimei -keyalg EC -groupname secp256r1 -sigalg SHA256withECDSA \
        -validity 36500 -storepass "$pw" -keypass "$pw" -dname "CN=seimei" >/dev/null 2>&1
    umask 077
    printf 'storeFile=%s\npassword=%s\nalias=seimei\n' "$sign/seimei.jks" "$pw" > "$sign/signing.properties"
    chmod 600 "$sign/seimei.jks" "$sign/signing.properties"
    echo "made the release signing key in $sign (back it up)"
fi
code=$(( $(cat "$sign/version" 2>/dev/null || echo 0) + 1 ))
[ "$bump" = same ] && code=$((code - 1))
# The last published version (two-part X.Y defaults patch to 0).
last=$(sed -n 's/.*"version": "\([0-9.]*\)".*/\1/p' "$state/app/app.json" 2>/dev/null || true)
major=$(echo "${last:-0}" | cut -d. -f1)
minor=$(echo "${last:-0}.0" | cut -d. -f2)
patch=$(echo "${last:-0}.0.0" | cut -d. -f3)
case "$bump" in
    major) name="$((major + 1)).0.0" ;;
    minor) name="$major.$((minor + 1)).0" ;;
    patch) name="$major.$minor.$((patch + 1))" ;;
    set) name=$1 ;;
    same) name=${last:?nothing published yet: publish.sh minor first} ;;
esac
cd "$here"
# Firebase when this machine has its config (notifications through Google), else the foss build (UnifiedPush).
flavor=${SEIMEI_FLAVOR:-$([ -f "$state/firebase/google-services.json" ] && echo fcm || echo foss)}
[ -n "$out" ] && flavor=foss
# The app starts at this seimei's own address (config.toml [server] origin); without one it asks on first run.
config="${XDG_CONFIG_HOME:-$HOME/.config}/seimei/config.toml"
server=$(python3 -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1], "rb")).get("server", {}).get("origin", ""))' "$config" 2>/dev/null || true)
case "$server" in https://*) ;; *) server="" ;; esac
[ -n "$out" ] && server=""
Flavor=$(echo "$flavor" | cut -c1 | tr a-z A-Z)$(echo "$flavor" | cut -c2-)
firebase=true
[ -n "$out" ] && firebase=false
tasks=":app:assemble${Flavor}Release"
[ -n "$wear_out" ] && tasks="$tasks :wear:assembleRelease"
# No daemons left behind: a release build is a one-off, and a parked gradle or kotlin daemon holds gigabytes
# shellcheck disable=SC2086
nice -n 19 ./gradlew -q --console=plain --no-daemon -Pkotlin.compiler.execution.strategy=in-process $tasks \
    -Pseimei.versionCode="$code" -Pseimei.versionName="$name" -Pseimei.server="$server" -Pseimei.firebase="$firebase"
apk="$here/app/build/outputs/apk/$flavor/release/app-$flavor-release.apk"
if [ -n "$out" ]; then
    cp "$apk" "$out"
    echo "built seimei $name for the release: $out ($(du -h "$out" | cut -f1))"
    if [ -n "$wear_out" ]; then
        wear_apk="$here/wear/build/outputs/apk/release/wear-release.apk"
        cp "$wear_apk" "$wear_out"
        echo "built seimei-wear $name for the release: $wear_out ($(du -h "$wear_out" | cut -f1))"
    fi
    exit 0
fi
cp "$apk" "$state/app/seimei.apk.tmp"
mv "$state/app/seimei.apk.tmp" "$state/app/seimei.apk"
printf '{"version": "%s", "code": %d, "built": %d}\n' "$name" "$code" "$(date +%s)" > "$state/app/app.json.tmp"
mv "$state/app/app.json.tmp" "$state/app/app.json"
echo "$code" > "$sign/version"
echo "published seimei $name ($(du -h "$state/app/seimei.apk" | cut -f1))"
