#!/usr/bin/env bash
# Construit l'APK de Horodate, sans Gradle : cargo + NDK pour la bibliothèque Rust,
# javac + d8 pour MainActivity, aapt2 pour le manifeste et les ressources, zipalign + apksigner.
#
#   scripts/build-apk.sh                 → dist/Horodate-<version>.apk (clé signing/horodate.jks)
#   ESSAI=1 scripts/build-apk.sh         → dist/Horodate-essai.apk (fr.guiwald.horodate.essai, clé jetable)
#
# Variables : ANDROID_HOME (défaut ~/Library/Android/sdk), NDK_VERSION, BUILD_TOOLS, PLATFORM,
#             KEYSTORE, KEY_ALIAS, KEYSTORE_PASS (mot de passe de la clé de release).
set -euo pipefail

RACINE="$(cd "$(dirname "$0")/.." && pwd)"
cd "$RACINE"

SDK="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
NDK_VERSION="${NDK_VERSION:-28.2.13676358}"
NDK="${ANDROID_NDK_HOME:-$SDK/ndk/$NDK_VERSION}"
BUILD_TOOLS="${BUILD_TOOLS:-$(ls "$SDK/build-tools" | sort -V | tail -n 1)}"
BT="$SDK/build-tools/$BUILD_TOOLS"
PLATFORM="${PLATFORM:-$(ls "$SDK/platforms" | sort -V | tail -n 1)}"
ANDROID_JAR="$SDK/platforms/$PLATFORM/android.jar"
MIN_SDK=26
TARGET_SDK=36
CIBLE=aarch64-linux-android
ABI=arm64-v8a

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
# versionCode : 1.2.3 → 10203
IFS=. read -r MAJ MIN PAT <<<"$VERSION"
VERSION_CODE=$((MAJ * 10000 + MIN * 100 + PAT))

if [ "${ESSAI:-0}" = "1" ]; then
    APP_ID=fr.guiwald.horodate.essai
    APP_LABEL="Horodate essai"
    SORTIE="dist/Horodate-essai.apk"
    KEYSTORE="${KEYSTORE:-signing/essai.jks}"
    KEY_ALIAS="${KEY_ALIAS:-essai}"
    KEYSTORE_PASS="${KEYSTORE_PASS:-essai-jetable}"
    if [ ! -f "$KEYSTORE" ]; then
        mkdir -p "$(dirname "$KEYSTORE")"
        keytool -genkeypair -keystore "$KEYSTORE" -alias "$KEY_ALIAS" -keyalg RSA -keysize 2048 \
            -validity 10000 -storepass "$KEYSTORE_PASS" -keypass "$KEYSTORE_PASS" \
            -dname "CN=Horodate essai" >/dev/null 2>&1
    fi
else
    APP_ID=fr.guiwald.horodate
    APP_LABEL="Horodate"
    SORTIE="dist/Horodate-$VERSION.apk"
    KEYSTORE="${KEYSTORE:-signing/horodate.jks}"
    KEY_ALIAS="${KEY_ALIAS:-horodate}"
    : "${KEYSTORE_PASS:?KEYSTORE_PASS manquant (mot de passe de signing/horodate.jks)}"
fi

HOTE="$(ls "$NDK/toolchains/llvm/prebuilt" | head -n 1)"
TC="$NDK/toolchains/llvm/prebuilt/$HOTE/bin"
export ANDROID_HOME="$SDK" ANDROID_SDK_ROOT="$SDK" ANDROID_NDK_HOME="$NDK"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TC/aarch64-linux-android$MIN_SDK-clang"
export CC_aarch64_linux_android="$TC/aarch64-linux-android$MIN_SDK-clang"
export CXX_aarch64_linux_android="$TC/aarch64-linux-android$MIN_SDK-clang++"
export AR_aarch64_linux_android="$TC/llvm-ar"
if [ -z "${JAVA_HOME:-}" ] && [ -x /usr/libexec/java_home ]; then
    JAVA_HOME="$(/usr/libexec/java_home -v 17 2>/dev/null || /usr/libexec/java_home)"
    export JAVA_HOME
fi

echo "▸ Rust ($CIBLE, NDK $NDK_VERSION, plateforme $PLATFORM, build-tools $BUILD_TOOLS)"
cargo build --lib --release --target "$CIBLE"

B="build/apk"
rm -rf "$B" && mkdir -p "$B/classes" "$B/dex" "$B/res" "$B/stage/lib/$ABI"

echo "▸ Java"
javac -source 8 -target 8 -nowarn -encoding UTF-8 -classpath "$ANDROID_JAR" -d "$B/classes" \
    $(find java -name '*.java') 2>&1 | grep -v "bootstrap class path\|^1 warning\|source value 8\|target value 8\|To suppress warnings" || true
"$BT/d8" --release --min-api "$MIN_SDK" --lib "$ANDROID_JAR" --output "$B/dex" $(find "$B/classes" -name '*.class')

echo "▸ Ressources"
cp -R android/res "$B/res-src"
sed -i.bak "s/@APP_LABEL@/$APP_LABEL/" "$B/res-src/values/strings.xml" && rm "$B/res-src/values/strings.xml.bak"
sed "s/@APP_ID@/$APP_ID/" android/AndroidManifest.xml >"$B/AndroidManifest.xml"
"$BT/aapt2" compile --dir "$B/res-src" -o "$B/res.zip"
"$BT/aapt2" link -o "$B/base.apk" -I "$ANDROID_JAR" --manifest "$B/AndroidManifest.xml" \
    --min-sdk-version "$MIN_SDK" --target-sdk-version "$TARGET_SDK" \
    --version-code "$VERSION_CODE" --version-name "$VERSION" "$B/res.zip"

echo "▸ Assemblage"
cp "target/$CIBLE/release/libhorodate.so" "$B/stage/lib/$ABI/"
cp "$B/dex/classes.dex" "$B/stage/"
cp "$B/base.apk" "$B/non-signe.apk"
(cd "$B/stage" && zip -q -X ../non-signe.apk classes.dex && zip -q -X -0 ../non-signe.apk "lib/$ABI/libhorodate.so")
"$BT/zipalign" -f -P 16 4 "$B/non-signe.apk" "$B/aligne.apk"
mkdir -p dist
"$BT/apksigner" sign --ks "$KEYSTORE" --ks-key-alias "$KEY_ALIAS" \
    --ks-pass "pass:$KEYSTORE_PASS" --key-pass "pass:$KEYSTORE_PASS" --out "$SORTIE" "$B/aligne.apk"
"$BT/apksigner" verify "$SORTIE"
echo "✓ $SORTIE ($(du -h "$SORTIE" | cut -f1), $APP_ID $VERSION)"
