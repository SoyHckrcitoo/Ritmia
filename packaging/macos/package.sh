#!/usr/bin/env bash
# Crea Ritmia.app y su .dmg (arrastrar a Aplicaciones) en un runner macOS.
#
# Uso (siempre con bash, el repo no conserva el bit ejecutable):
#   bash packaging/macos/package.sh arm64 <ruta-al-binario> [version] [carpeta-salida]
#
# Ejemplo CI:
#   bash packaging/macos/package.sh arm64 target/aarch64-apple-darwin/release/ritmia 1.0.0 dist
#
# Salida: dist/Ritmia-Mac-AppleSilicon.dmg  (arm64, unico Mac de v1;
# Mac Intel esta excluido por orden del usuario y aqui se rechaza)
#
# Icono: usa packaging/generated/icon.icns si existe (lo genera antes
# scripts/generar-iconos.py); si falta, la .app sale con icono generico.
# Sin firma ni notarizacion: Gatekeeper pedira clic derecho > Abrir la
# primera vez (documentado en packaging/README-empaquetado.md). Se aplica
# firma ad-hoc (codesign -s -) porque en Apple Silicon un binario sin
# ninguna firma ni siquiera arranca; la ad-hoc no quita el aviso de
# Gatekeeper pero permite ejecutar tras aprobarla.
set -euo pipefail

ARCH="${1:-}"
BINARY="${2:-}"
VERSION="${3:-1.0.0}"
OUT_DIR="${4:-dist}"

case "$ARCH" in
  arm64)  DMG_NAME="Ritmia-Mac-AppleSilicon.dmg"; LIPO_ARCH="arm64" ;;
  *)
    echo "ERROR: arquitectura no valida: '${ARCH}' (v1 solo Mac Apple Silicon: arm64; Intel excluido)" >&2
    exit 2
    ;;
esac

if [ -z "$BINARY" ] || [ ! -f "$BINARY" ]; then
  echo "ERROR: binario no encontrado: '${BINARY}'" >&2
  exit 2
fi
if [ "$(uname -s)" != "Darwin" ]; then
  echo "ERROR: package.sh necesita macOS (hdiutil/codesign); esto es $(uname -s)" >&2
  exit 2
fi

# Verificacion dura de arquitectura: si el binario no es de la arquitectura
# pedida, se falla aqui y no se publica un dmg equivocado.
if ! lipo -archs "$BINARY" | tr ' ' '\n' | grep -qx "$LIPO_ARCH"; then
  echo "ERROR: $BINARY no contiene la arquitectura $LIPO_ARCH" >&2
  echo "  lipo -archs: $(lipo -archs "$BINARY" 2>/dev/null || echo '?')" >&2
  echo "  file:        $(file "$BINARY")" >&2
  exit 1
fi
echo "Binario OK: $(file "$BINARY")"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ICON_ICNS="${ICON_ICNS:-$REPO_ROOT/packaging/generated/icon.icns}"

mkdir -p "$OUT_DIR"
OUT_DIR_ABS="$(cd "$OUT_DIR" && pwd)"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

APP="$STAGE/Ritmia.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BINARY" "$APP/Contents/MacOS/Ritmia"
chmod +x "$APP/Contents/MacOS/Ritmia"

ICON_PLIST=""
if [ -f "$ICON_ICNS" ]; then
  cp "$ICON_ICNS" "$APP/Contents/Resources/icon.icns"
  ICON_PLIST='	<key>CFBundleIconFile</key>
	<string>icon</string>'
  echo "Icono: $ICON_ICNS"
else
  echo "AVISO: sin $ICON_ICNS, la app sale con icono generico" >&2
fi

# Version corta (1.0.0) y build: CFBundleVersion admite la misma.
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key>
	<string>Ritmia</string>
	<key>CFBundleDisplayName</key>
	<string>Ritmia</string>
	<key>CFBundleIdentifier</key>
	<string>com.soyhckrcitoo.ritmia</string>
	<key>CFBundleVersion</key>
	<string>${VERSION}</string>
	<key>CFBundleShortVersionString</key>
	<string>${VERSION}</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleExecutable</key>
	<string>Ritmia</string>
${ICON_PLIST}
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
	<key>NSMicrophoneUsageDescription</key>
	<string>Ritmia usa el microfono solo si activas la deteccion de notas por audio.</string>
</dict>
</plist>
PLIST

# Validar el plist antes de seguir.
plutil -lint "$APP/Contents/Info.plist"

# Firma ad-hoc (sin certificado): imprescindible en Apple Silicon.
codesign --force --deep --sign - "$APP"
codesign --verify --verbose=2 "$APP" || true

# Contenido del dmg: la app + enlace a /Applications para arrastrar.
DMG_STAGE="$STAGE/dmg"
mkdir -p "$DMG_STAGE"
cp -R "$APP" "$DMG_STAGE/Ritmia.app"
ln -s /Applications "$DMG_STAGE/Applications"

rm -f "$OUT_DIR_ABS/$DMG_NAME"
hdiutil create \
  -volname "Ritmia" \
  -srcfolder "$DMG_STAGE" \
  -ov \
  -format UDZO \
  "$OUT_DIR_ABS/$DMG_NAME"

echo "OK: $OUT_DIR_ABS/$DMG_NAME"
ls -lh "$OUT_DIR_ABS/$DMG_NAME"
