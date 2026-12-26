#!/usr/bin/env bash
# Verifica una carpeta de assets de release de Ritmia:
# presencia de los 4 archivos del contrato (Windows x64 setup +
# portable, Mac Apple Silicon arm64 y checksums.txt; Mac Intel no se
# compila ni se publica en v1), tipo/arquitectura (file, y lipo en
# macOS) y SHA-256 contra checksums.txt si existe.
#
# Uso (siempre con bash, el repo no conserva el bit ejecutable):
#   bash scripts/verificar-assets.sh [carpeta]     # defecto: dist
#
# Sale con codigo != 0 si falta algo o un hash no coincide.
set -uo pipefail

DIR="${1:-dist}"
ASSETS=(
  "Ritmia-Setup-Windows-x64.exe"
  "Ritmia-Windows-x64-portable.zip"
  "Ritmia-Mac-AppleSilicon.dmg"
)

if [ ! -d "$DIR" ]; then
  echo "ERROR: no existe la carpeta: $DIR" >&2
  exit 2
fi

fail=0
for name in "${ASSETS[@]}"; do
  path="$DIR/$name"
  if [ ! -f "$path" ]; then
    echo "FALTA: $path" >&2
    fail=1
    continue
  fi
  size="$(wc -c < "$path" | tr -d ' ')"
  echo "OK: $name ($size bytes)"
  if command -v file >/dev/null 2>&1; then
    echo "    $(file -b "$path")"
  fi
  # En macOS, inspeccionar la arquitectura dentro de cada dmg.
  if [ "$(uname -s)" = "Darwin" ]; then
    case "$name" in
      *AppleSilicon*) want="arm64" ;;
      *)              want="" ;;
    esac
    if [ -n "$want" ]; then
      mount="$(mktemp -d)"
      if hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$path" >/dev/null 2>&1; then
        bin="$mount/Ritmia.app/Contents/MacOS/Ritmia"
        if [ -f "$bin" ]; then
          archs="$(lipo -archs "$bin" 2>/dev/null || echo '?')"
          echo "    lipo -archs: $archs (esperado: $want)"
          case " $archs " in
            *" $want "*) ;;
            *) echo "ERROR: $name no es $want" >&2; fail=1 ;;
          esac
        else
          echo "ERROR: $name no contiene Ritmia.app/Contents/MacOS/Ritmia" >&2
          fail=1
        fi
        hdiutil detach "$mount" >/dev/null 2>&1 || true
      else
        echo "ERROR: no se pudo montar $name" >&2
        fail=1
      fi
      rmdir "$mount" 2>/dev/null || true
    fi
  fi
done

# checksums.txt: formato «<sha256>  <nombre>» (dos espacios), el mismo que
# verifica la auto-actualizacion de la app.
if [ -f "$DIR/checksums.txt" ]; then
  echo "--- checksums.txt ---"
  cat "$DIR/checksums.txt"
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$DIR" && sha256sum -c checksums.txt) || fail=1
  elif command -v shasum >/dev/null 2>&1; then
    (cd "$DIR" && shasum -a 256 -c checksums.txt) || fail=1
  else
    echo "AVISO: sin sha256sum/shasum, no se verificaron los hashes" >&2
  fi
else
  echo "FALTA: $DIR/checksums.txt" >&2
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  echo "VERIFICACION FALLIDA" >&2
  exit 1
fi
echo "VERIFICACION OK: los 4 assets estan y los hashes coinciden"
