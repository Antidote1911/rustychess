#!/usr/bin/env bash
# build-android.sh — Compile, injecte libstockfish.so, aligne et signe l'APK.
# Usage :
#   ./build-android.sh          # build release
#   ./build-android.sh --debug  # build debug
#   ./build-android.sh --install # build release + adb install

set -euo pipefail

# ── Configuration ─────────────────────────────────────────────────────────────

PROFILE="release"
INSTALL=false

for arg in "$@"; do
    case "$arg" in
        --debug)   PROFILE="debug" ;;
        --install) INSTALL=true ;;
        --help)
            echo "Usage: $0 [--debug] [--install]"
            exit 0
            ;;
    esac
done

ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
ANDROID_NDK_ROOT="${ANDROID_NDK_ROOT:-$ANDROID_HOME/ndk/$(ls "$ANDROID_HOME/ndk" | sort -V | tail -1)}"
BUILD_TOOLS="$ANDROID_HOME/build-tools/$(ls "$ANDROID_HOME/build-tools" | sort -V | tail -1)"
KEYSTORE="$HOME/.android/rustychess-debug.jks"

export ANDROID_HOME ANDROID_NDK_ROOT ANDROID_NDK_HOME="$ANDROID_NDK_ROOT"

APK_DIR="target/${PROFILE}/apk"
APK="$APK_DIR/rustychess.apk"

echo "╔══════════════════════════════════════════════════════╗"
echo "║  RustyChess — Build Android APK ($PROFILE)           ║"
echo "╚══════════════════════════════════════════════════════╝"
echo "NDK      : $ANDROID_NDK_ROOT"
echo "SDK tools: $BUILD_TOOLS"
echo ""

# ── 1. Compilation ────────────────────────────────────────────────────────────

echo "▶ cargo apk build (${PROFILE})…"
# cargo-apk 0.10 panique après avoir créé l'APK quand [[bin]] + cdylib coexistent.
# On ignore le code de sortie et on vérifie que l'APK a bien été produit.
if [ "$PROFILE" = "release" ]; then
    cargo apk build --release || true
else
    cargo apk build || true
fi

if [ ! -f "$APK" ]; then
    echo "✗ L'APK n'a pas été créé. Consultez les erreurs ci-dessus." >&2
    exit 1
fi

# ── 2. Injection des moteurs (libstockfish.so, libshuffle.so) ─────────────────
# Android n'autorise l'exécution que depuis le répertoire des libs natives :
# chaque moteur UCI y est donc packagé sous la forme lib<nom>.so.

echo ""
echo "▶ Injection des moteurs dans l'APK…"

ENGINES_DIR="target/aarch64-linux-android/${PROFILE}"
for eng in stockfish shuffle; do
    if [ ! -f "$ENGINES_DIR/$eng-android" ]; then
        echo "✗ Moteur Android introuvable : $ENGINES_DIR/$eng-android" >&2
        exit 1
    fi
done

python3 - "$APK" "$ENGINES_DIR" <<'PYEOF'
import io, os, sys, zipfile

apk, engines_dir = sys.argv[1], sys.argv[2]
libs = {f"lib/arm64-v8a/lib{e}.so": os.path.join(engines_dir, f"{e}-android")
        for e in ("stockfish", "shuffle")}

# Recrée l'APK sans les anciennes entrées des moteurs, puis les ajoute (non compressées).
buf = io.BytesIO()
with zipfile.ZipFile(apk, "r") as src, zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as dst:
    for item in src.infolist():
        if item.filename not in libs:
            dst.writestr(item, src.read(item.filename))
    for name, path in libs.items():
        info = zipfile.ZipInfo(name)
        info.compress_type = zipfile.ZIP_STORED
        with open(path, "rb") as f:
            dst.writestr(info, f.read())
        print(f"  {os.path.basename(name)} ajouté ({os.path.getsize(path) // 1024} Ko)")

with open(apk, "wb") as f:
    f.write(buf.getvalue())
PYEOF

# ── 3. Alignement (zipalign) ──────────────────────────────────────────────────

echo "▶ zipalign…"
"$BUILD_TOOLS/zipalign" -f 4 "$APK" "$APK.aligned"
mv "$APK.aligned" "$APK"

# ── 4. Signature ──────────────────────────────────────────────────────────────

echo "▶ Signature APK…"
"$BUILD_TOOLS/apksigner" sign \
    --ks "$KEYSTORE" \
    --ks-pass pass:android \
    --key-pass pass:android \
    "$APK" 2>/dev/null

# ── 5. Récapitulatif ──────────────────────────────────────────────────────────

SIZE=$(du -h "$APK" | cut -f1)
echo ""
echo "✔ APK prêt : $APK ($SIZE)"
echo "  Contenu libs :"
python3 -c "
import zipfile
with zipfile.ZipFile('$APK') as z:
    for n in z.namelist():
        if n.endswith('.so'):
            info = z.getinfo(n)
            print('    ' + n + ' (' + str(info.file_size // 1024) + ' Ko)')
"

# ── 6. Installation optionnelle ───────────────────────────────────────────────

if [ "$INSTALL" = true ]; then
    echo ""
    echo "▶ Installation sur le téléphone (adb install)…"
    adb install -r "$APK"
    echo "✔ Installé."
fi
