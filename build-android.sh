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
SF_FIXED="target/aarch64-linux-android/${PROFILE}/stockfish-android"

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

# ── 2. Injection de libstockfish.so ───────────────────────────────────────────

echo ""
echo "▶ Injection de libstockfish.so dans l'APK…"

if [ ! -f "$SF_FIXED" ]; then
    echo "✗ Stockfish Android introuvable : $SF_FIXED" >&2
    exit 1
fi

python3 - <<PYEOF
import zipfile, shutil, os, sys

sf  = "$SF_FIXED"
apk = "$APK"
tmp = apk + ".tmp"

shutil.copy(apk, tmp)
with zipfile.ZipFile(tmp, 'a', compression=zipfile.ZIP_STORED) as z:
    # Ne pas dupliquer si déjà présent (rebuild sans recompilation Stockfish)
    if "lib/arm64-v8a/libstockfish.so" not in z.namelist():
        z.write(sf, "lib/arm64-v8a/libstockfish.so")
        print("  libstockfish.so ajouté (" + str(os.path.getsize(sf) // 1024) + " Ko)")
    else:
        print("  libstockfish.so déjà présent, remplacement…")
        # Recréer l'APK sans l'ancienne entrée puis rajouter la nouvelle
        import io
        buf = io.BytesIO()
        with zipfile.ZipFile(apk, 'r') as src, zipfile.ZipFile(buf, 'w', compression=zipfile.ZIP_DEFLATED) as dst:
            for item in src.infolist():
                if item.filename != "lib/arm64-v8a/libstockfish.so":
                    dst.writestr(item, src.read(item.filename))
            with open(sf, 'rb') as f:
                info = zipfile.ZipInfo("lib/arm64-v8a/libstockfish.so")
                info.compress_type = zipfile.ZIP_STORED
                dst.writestr(info, f.read())
        with open(tmp, 'wb') as f:
            f.write(buf.getvalue())
        print("  libstockfish.so remplacé (" + str(os.path.getsize(sf) // 1024) + " Ko)")

os.replace(tmp, apk)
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
