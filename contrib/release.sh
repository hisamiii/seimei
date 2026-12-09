#!/bin/sh
# release.sh VERSION: build seimei VERSION (crates/seimei/Cargo.toml's) with the update key, sign it with minisign and publish the GitHub release `seimei update` installs.
# The phone and Wear OS apps go beside it: no server or Firebase built in, signed with the key android/publish.sh keeps.
# Once: `minisign -G -p contrib/minisign.pub -s ~/.minisign/seimei.key`, then commit contrib/minisign.pub.
# The key's password goes to minisign on stdin from ~/.config/seimei/minisign.pass (mode 600) if it exists, else minisign asks; it never shows in arguments or output.
set -eu
v=${1:?usage: release.sh VERSION}
root=$(dirname "$(dirname "$(readlink -f "$0")")")
cd "$root"
[ -f contrib/minisign.pub ] || { echo "no contrib/minisign.pub: make the key first (see the top of this script)"; exit 1; }
grep -q "^version = \"$v\"" crates/seimei/Cargo.toml || { echo "crates/seimei/Cargo.toml is not at $v"; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo "commit first: the release is built from HEAD"; exit 1; }
# The browser extension as addons.mozilla.org signed it (plugins/browser/extension/sign.py), for the version in its manifest.
ext=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' plugins/browser/extension/manifest.json)
signed=$(python3 -c 'import json,sys,zipfile; print(json.loads(zipfile.ZipFile(sys.argv[1]).read("manifest.json"))["version"])' plugins/browser/extension/seimei.xpi)
[ "$ext" = "$signed" ] || { echo "plugins/browser/extension/seimei.xpi is $signed, the extension $ext: run plugins/browser/extension/sign.py"; exit 1; }
asset=seimei-$(uname -m)-linux
# Fully static (musl, jemalloc, vendored openssl): runs on any Linux of this arch.
# Needs rust-musl and a musl C compiler (musl-clang preferred, or musl-gcc).
target=$(uname -m)-unknown-linux-musl
target_env=$(echo "$target" | tr - _)
if [ -n "${SEIMEI_MUSL_CC:-}" ]; then
    musl_cc=$SEIMEI_MUSL_CC
elif command -v musl-clang >/dev/null 2>&1; then
    musl_cc=musl-clang
elif command -v musl-gcc >/dev/null 2>&1; then
    musl_cc=musl-gcc
else
    echo "no musl C compiler found: install musl-clang or musl-gcc, or set SEIMEI_MUSL_CC" >&2
    exit 1
fi
export "CC_${target_env}=$musl_cc"
case "$musl_cc" in
    *clang*)
        if command -v llvm-ar >/dev/null 2>&1; then export "AR_${target_env}=llvm-ar"; fi
        if command -v llvm-ranlib >/dev/null 2>&1; then export "RANLIB_${target_env}=llvm-ranlib"; fi
        ;;
esac
SEIMEI_UPDATE_KEY=$(tail -n 1 contrib/minisign.pub) nice -n 19 cargo build -q --release --locked -p seimei --target "$target"
mkdir -p dist
cp "target/$target/release/seimei" "dist/$asset"
ldd "dist/$asset" 2>&1 | grep -qE "statically linked|not a dynamic executable" || { echo "dist/$asset is not static"; exit 1; }
[ "$("dist/$asset" version)" = "seimei $v" ] || { echo "the build does not say seimei $v"; exit 1; }
pass=${SEIMEI_MINISIGN_PASS:-$HOME/.config/seimei/minisign.pass}
sign() { minisign -S -s "${SEIMEI_MINISIGN_KEY:-$HOME/.minisign/seimei.key}" -m "dist/$asset" -t "seimei $v $asset"; }
if [ -f "$pass" ]; then
    [ "$(stat -c %a "$pass")" = 600 ] || { echo "$pass must be mode 600"; exit 1; }
    sign < "$pass"
else
    sign
fi
minisign -V -p contrib/minisign.pub -m "dist/$asset"
android/publish.sh release dist/seimei.apk dist/seimei-wear.apk
cp plugins/browser/extension/seimei.xpi dist/seimei.xpi
if [ -n "${SEIMEI_RELEASE_NOTES_FILE:-}" ]; then
    gh release create "v$v" "dist/$asset" "dist/$asset.minisig" dist/seimei.apk dist/seimei-wear.apk dist/seimei.xpi \
        --target "$(git rev-parse HEAD)" --title "seimei $v" --notes-file "$SEIMEI_RELEASE_NOTES_FILE"
else
    gh release create "v$v" "dist/$asset" "dist/$asset.minisig" dist/seimei.apk dist/seimei-wear.apk dist/seimei.xpi \
        --target "$(git rev-parse HEAD)" --title "seimei $v" --notes "Install or update with \`seimei update\`; the binary is signed with contrib/minisign.pub. \
seimei.apk is the phone app (Android 11+): on first run it asks for your seimei's address. \
seimei-wear.apk is the Wear OS app (Wear OS 4+): on first run it asks for your seimei's address. \
seimei.xpi is the browser plugin's extension for Firefox and its forks (about:addons, Install Add-on From File)."
fi
