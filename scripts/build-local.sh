#!/usr/bin/env bash
# Build local de Ritmia (desarrollo / prueba rapida).
#
# Uso (siempre con bash, el repo no conserva el bit ejecutable):
#   bash scripts/build-local.sh [version]     # defecto: 3.1.0
#
# - En Linux: compila el binario nativo y, si esta el toolchain
#   x86_64-pc-windows-gnu (+ mingw), tambien el portable de Windows
#   (dist/Ritmia-Windows-x64-portable.zip). Desde la v2 Windows es
#   solo ese zip portable (sin setup) y se compila aqui, no en GitHub:
#   el CI (release.yml) compila unicamente el dmg de Mac Silicon.
# - En macOS Apple Silicon: compila arm64 y genera su .dmg con
#   packaging/macos/package.sh. Mac Intel esta excluido en v1 (orden
#   del usuario): en un Mac Intel este script se niega a compilar.
# - En Windows (Git Bash): compila x86_64-pc-windows-msvc y genera
#   portable + setup si ISCC esta en el PATH.
#
# Los iconos se generan al vuelo (scripts/generar-iconos.py, stdlib pura);
# ningun binario se commitea al repo.
set -euo pipefail

VERSION="${1:-3.1.0}"
cd "$(dirname "${BASH_SOURCE[0]}")/.."
mkdir -p dist

echo "== Iconos =="
python3 scripts/generar-iconos.py --out-dir packaging/generated

OS="$(uname -s)"
case "$OS" in
  Linux)
    echo "== Linux nativo (prueba) =="
    echo "Si falla enlazando audio/MIDI, instala: libasound2-dev libudev-dev pkg-config"
    cargo build --release
    cp target/release/ritmia dist/ritmia-linux-x86_64 2>/dev/null \
      || cp target/release/Ritmia dist/ritmia-linux-x86_64
    ls -lh dist/ritmia-linux-x86_64

    if rustup target list --installed 2>/dev/null | grep -qx "x86_64-pc-windows-gnu" \
       && command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
      echo "== Windows portable (gnu/mingw) =="
      cargo build --release --target x86_64-pc-windows-gnu
      stage="$(mktemp -d)"
      cp target/x86_64-pc-windows-gnu/release/ritmia.exe "$stage/Ritmia.exe" 2>/dev/null \
        || cp target/x86_64-pc-windows-gnu/release/Ritmia.exe "$stage/Ritmia.exe"
      (cd "$stage" && zip -9 "$OLDPWD/dist/Ritmia-Windows-x64-portable.zip" Ritmia.exe)
      rm -rf "$stage"
      ls -lh dist/Ritmia-Windows-x64-portable.zip
    else
      echo "AVISO: sin target x86_64-pc-windows-gnu o sin mingw; se salta el portable."
      echo "       rustup target add x86_64-pc-windows-gnu  +  sudo apt install mingw-w64"
    fi
    echo "NOTA: el dmg de Mac Silicon sale del CI (release.yml); Windows es este zip."
    ;;

  Darwin)
    ARCH="$(uname -m)"
    if [ "$ARCH" != "arm64" ]; then
      echo "ERROR: Mac Intel ($ARCH) excluido por orden del usuario;" >&2
      echo "       solo se compila Mac Apple Silicon (arm64) y Windows x64." >&2
      exit 2
    fi
    TARGET="aarch64-apple-darwin"
    echo "== macOS $ARCH ($TARGET) =="
    rustup target add "$TARGET"
    cargo build --release --target "$TARGET"
    BIN="target/$TARGET/release/ritmia"
    [ -f "$BIN" ] || BIN="target/$TARGET/release/Ritmia"
    bash packaging/macos/package.sh "$ARCH" "$BIN" "$VERSION" dist
    ;;

  MINGW*|MSYS*|CYGWIN*)
    echo "== Windows (msvc) =="
    rustup target add x86_64-pc-windows-msvc
    cargo build --release --target x86_64-pc-windows-msvc
    stage="$(mktemp -d)"
    cp target/x86_64-pc-windows-msvc/release/ritmia.exe "$stage/Ritmia.exe" 2>/dev/null \
      || cp target/x86_64-pc-windows-msvc/release/Ritmia.exe "$stage/Ritmia.exe"
    # Rutas Windows de verdad para PowerShell/ISCC (Git Bash da /c/...).
    winpath() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else echo "$1"; fi; }
    (cd "$stage" && powershell -NoProfile -Command \
      "Compress-Archive -Force -Path Ritmia.exe -DestinationPath '$(winpath "$OLDPWD/dist/Ritmia-Windows-x64-portable.zip")'")
    if command -v ISCC >/dev/null 2>&1; then
      MSYS_NO_PATHCONV=1 ISCC "/DMyAppVersion=$VERSION" \
           "/DMyBinaryPath=$(winpath "$stage/Ritmia.exe")" \
           "/DMyIconPath=$(winpath "$(pwd)/packaging/generated/icon.ico")" \
           "/DMyOutputDir=$(winpath "$(pwd)/dist")" \
           "$(winpath "$(pwd)/packaging/windows/ritmia.iss")"
    else
      echo "AVISO: ISCC (Inno Setup 6) no esta en el PATH; se salta el setup."
    fi
    rm -rf "$stage"
    ;;

  *)
    echo "ERROR: sistema no soportado: $OS" >&2
    exit 2
    ;;
esac

echo "== dist/ =="
ls -lh dist/
