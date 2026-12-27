# Empaquetado y publicación de Ritmia

> **Distribución v2 (2026-12-27, manda sobre lo de abajo):** GitHub
> Actions compila **solo Mac Apple Silicon** (`macos-15`, arm64) y
> publica `Ritmia-Mac-AppleSilicon.dmg` + `checksums.txt` inicial (solo
> dmg). **Windows no se compila en GitHub y no hay setup v2**: es
> `Ritmia-Windows-x64-portable.zip`, compilado fuera (cross-compile
> x86_64-pc-windows-gnu en la VM) y subido a la release a mano junto
> con el `checksums.txt` final (dmg + zip). Mac Intel sigue excluido.
> Contrato crítico: la v1 instalada en el Mac del padre busca en
> releases/latest el dmg con ese nombre exacto y `checksums.txt`
> (`<sha256>  <nombre>`), y el dmg lleva `Ritmia.app` en la raíz.
> Las secciones de setup/Inno de abajo describen la v1 y quedan como
> histórico; `packaging/windows/ritmia.iss` ya no se usa.

Cómo salen los instaladores de Ritmia, cómo se publica una versión nueva y
qué ve el usuario al instalar y al actualizar. Repo destino:
`SoyHckrcitoo/Ritmia`. Todo el empaquetado vive en `.github/`,
`packaging/` y `scripts/`; el código de la app (`src/`, `Cargo.toml`,
`web/`) no se toca desde aquí.

> Nota de subida: el repo se sube con el conector de GitHub (solo UTF-8,
> sin modos de archivo). Por eso **no hay ningún binario en el repo**
> (ni iconos) y los `.sh` pierden el bit ejecutable: en workflows y docs
> se invocan siempre con `bash scripts/...` / `bash packaging/...`,
> nunca `./script.sh`.

## Alcance v1 y contrato de assets de cada release

Alcance v1 (orden del usuario): **Windows x64 y Mac Apple Silicon
(arm64) + web**. **Mac Intel no se compila, no se empaqueta y no se
publica**: no hay job Intel en `release.yml`, `package.sh` rechaza
cualquier arquitectura que no sea `arm64` y `build-local.sh` se niega
en un Mac Intel.

Cada release de GitHub lleva exactamente estos 4 archivos. Los nombres
son contrato: la auto-actualización de la app y los enlaces de la web
(`releases/latest/download/<nombre>`) dependen de ellos.

| Asset | Qué es | De dónde sale |
|---|---|---|
| `Ritmia-Setup-Windows-x64.exe` | Instalador Windows (Inno Setup 6), por usuario y sin administrador | job `build-windows` de `release.yml` + `packaging/windows/ritmia.iss` |
| `Ritmia-Windows-x64-portable.zip` | Solo `Ritmia.exe` suelto en la raíz del zip | job `build-windows` |
| `Ritmia-Mac-AppleSilicon.dmg` | `Ritmia.app` arm64 + enlace a `/Applications` | job `build-macos` (arm64) + `packaging/macos/package.sh` |
| `checksums.txt` | SHA-256 de los 3 assets, formato `<hash>  <nombre>` | job `release`, tras descargar los artifacts |

El job `release` genera `checksums.txt`, pasa
`bash scripts/verificar-assets.sh dist` y, tras publicar, comprueba con
`gh` que la release tiene exactamente esos 4 assets. Si falta algo, el
workflow falla en vez de publicar una release incompleta.

## Cómo se publica una versión nueva

1. Sube la versión en `Cargo.toml` (p. ej. `1.0.1`) y commitea. Esto es
   obligatorio: el workflow compara la versión del tag con la de
   `Cargo.toml` y **falla si no coinciden**, porque la app usa su versión
   interna para decidir si hay actualización; si el tag dijera 1.0.1 pero
   la app llevara 1.0.0 dentro, se ofrecería la misma actualización en
   bucle.
2. Etiqueta y pushea:

   ```bash
   git tag v1.0.1
   git push origin v1.0.1
   ```

   Alternativa: lanzar el workflow **Release** a mano desde la pestaña
   Actions (`workflow_dispatch`) escribiendo la versión sin la `v`. En
   ese caso el tag se crea al crear la release, apuntando al commit
   lanzado. No marques *prerelease* salvo que quieras que la
   auto-actualización la ignore (`releases/latest` no devuelve
   pre-releases).
3. El workflow corre, en orden: validación de versión → `cargo test` en
   Ubuntu (con `libasound2-dev`, `libudev-dev`, `libxkbcommon-dev`, etc.,
   que es lo que necesitan cpal/midir/eframe en Linux) → build Windows
   x64 → build macOS Apple Silicon arm64 → publicación de la release
   con los 4 assets. Si una release con ese tag ya existe, sube los assets con
   `--clobber` y actualiza título/notas (re-lanzar es seguro).
4. La web no hay que tocarla para una versión nueva si enlaza a
   `releases/latest/download/...`. La web se despliega sola con
   `pages.yml` al pushear a `main` cambios en `web/**`.

La versión debe ser `X.Y.Z` numérica: Inno Setup exige
`VersionInfoVersion` numérica y la comparación de versiones de la app es
más simple así.

### Runners elegidos

- **Windows**: `windows-latest`, target `x86_64-pc-windows-msvc`. Inno
  Setup suele venir en la imagen; si `ISCC.exe` no está en
  `C:\Program Files (x86)\Inno Setup 6\`, el workflow lo instala con
  Chocolatey.
- **Mac Apple Silicon**: `macos-14` (runner arm64), target
  `aarch64-apple-darwin` nativo. Sin matriz y sin cross-compile: tanto
  el workflow como `package.sh` verifican con `lipo -archs`/`file` que
  el binario es arm64 y fallan si no.
- **Mac Intel**: excluido en v1 por orden del usuario. No hay runner,
  target ni asset Intel; si algún día se añade, será un cambio de
  alcance explícito, no algo que un tag active solo.

## El instalador de Windows (`packaging/windows/ritmia.iss`)

- Inno Setup 6, `PrivilegesRequired=lowest`: **sin administrador**,
  instala en `%LOCALAPPDATA%\Programs\Ritmia`.
- `AppId` fijo (`{844A2C13-D514-4D63-AFF4-623092BA8A81}`): no cambiarlo
  nunca; es lo que hace que una versión nueva actualice encima de la
  anterior en vez de instalarse como otra app.
- Acceso directo en menú inicio siempre; en escritorio, casilla opcional
  (desmarcada por defecto). Desinstalador estándar de Windows.
- Actualizar encima conserva los datos de usuario: viven fuera de la
  carpeta de instalación y ni el setup ni el desinstalador los borran.
- Si Ritmia está abierta, RestartManager la cierra
  (`CloseApplications=yes`) para poder reemplazar el `.exe`; no la
  relanza solo (`RestartApplications=no`) ni reinicia Windows.
- Soporta la instalación silenciosa de la auto-actualización:
  `Ritmia-Setup-Windows-x64.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`
  (en silencioso no se ofrece «ejecutar al terminar»).
- Versión y rutas parametrizables por línea de comandos
  (`ISCC /DMyAppVersion=1.0.1 /DMyBinaryPath=... /DMyIconPath=...
  /DMyOutputDir=... packaging\windows\ritmia.iss`). Si el `.ico` no
  existe, el setup sale sin icono propio (fallback con
  `#if FileExists(...)`), no falla.

### ¿Y NSIS?

En la VM de desarrollo no hay `makensis` ni ISCC, así que **no se ha
preparado alternativa NSIS** y el setup oficial sale del CI con Inno
Setup. Si algún día se quiere generar el setup desde Linux, habría que
instalar NSIS y escribir un `ritmia.nsi` equivalente (mismo AppId de
desinstalación, instalación por usuario y modo silencioso `/S`, que no es
el mismo flag que el `/VERYSILENT` que usa la app: habría que tocar
también la auto-actualización). No merece la pena mientras el CI funcione.

## La app de Mac (`packaging/macos/package.sh`)

```bash
bash packaging/macos/package.sh arm64 <ruta-al-binario> [version] [carpeta-salida]
```

- Crea `Ritmia.app` con `Info.plist` (`CFBundleIdentifier`
  `com.soyhckrcitoo.ritmia`, versión, `NSHighResolutionCapable`,
  `LSMinimumSystemVersion` 11.0, descripción de uso de micrófono por si la
  app captura audio) y el `.dmg` con `hdiutil` (UDZO) conteniendo la app
  y el enlace a `/Applications` para arrastrar.
- Verifica con `lipo` que el binario es arm64 (rechaza Intel).
- Firma **ad-hoc** (`codesign -s -`): en Apple Silicon un binario sin
  ninguna firma ni arranca. La ad-hoc permite ejecutar tras aprobar en
  Gatekeeper, pero no quita el aviso (eso solo lo hace firma con
  certificado Developer ID + notarización, de pago).

## Iconos sin binarios en el repo

`scripts/generar-iconos.py` dibuja el icono (carriles de notas cayendo
con pads de colores sobre fondo oscuro) usando **solo la stdlib de
Python** (`zlib`/`struct`): PIL no está garantizado en los runners. Escribe
el PNG a mano, el ICO con PNGs embebidos (válido desde Windows Vista e
Inno Setup 6) y el ICNS como contenedor con PNGs por tamaño.

```bash
python3 scripts/generar-iconos.py --out-dir packaging/generated
```

Genera `icon.png`, `icon.ico`, `icon.icns` e `icon-<tamaño>.png` en
`packaging/generated/`. El CI lo ejecuta antes de empaquetar en Windows y
en Mac. **Esa carpeta no se commitea** (son binarios generados; igual que
`dist/`). Si se quiere otro icono, se cambia el dibujo en el script, no
se sube un `.png`/`.ico` al repo.

## Auto-actualización, de cara al usuario

La app comprueba si hay versión nueva en
`github.com/SoyHckrcitoo/Ritmia/releases/latest`. Si la hay:

1. Descarga el asset de su plataforma (en Windows el setup
   `Ritmia-Setup-Windows-x64.exe`; en Mac Apple Silicon el
   `Ritmia-Mac-AppleSilicon.dmg`) y `checksums.txt`.
2. Verifica el SHA-256 del asset contra `checksums.txt`. Si no coincide,
   no instala nada.
3. En Windows ejecuta el setup con
   `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`: actualiza encima, sin
   administrador, conservando datos y sin pedirle nada al usuario. La app
   se cierra para actualizarse y vuelve a abrir ya en la versión nueva.
4. En Mac monta el `.dmg`, reemplaza `Ritmia.app` en Aplicaciones y
   relanza. Como la app no está notarizada, macOS puede volver a pedir
   aprobación tras reemplazarla (ver Gatekeeper abajo); es la limitación
   conocida de no pagar el programa de desarrollador de Apple.

Para el usuario: no descarga versiones a mano nunca; solo ve, como
mucho, un aviso de «actualizando» y la app reabierta. El portable de
Windows es la excepción: quien lo use actualiza a mano (o se pasa al
instalador), porque no hay instalación que actualizar encima.

## Primera instalación: SmartScreen y Gatekeeper (sin firmar)

**Nada está firmado con certificado de pago**: ni el setup ni el `.exe`
de Windows (sin certificado Authenticode), ni la `.app` de Mac (sin
Developer ID ni notarización, solo firma ad-hoc). Consecuencias y pasos
exactos para el usuario, que también van en las notas de cada release:

- **Windows / SmartScreen**: al abrir el setup puede salir «Windows
  protegió tu PC». Pulsa **Más información** → **Ejecutar de todas
  formas**. Solo la primera vez por versión descargada; la
  auto-actualización silenciosa no pasa por SmartScreen porque el archivo
  lo descarga la propia app, no el navegador. El instalador no pide
  administrador en ningún momento.
- **Mac / Gatekeeper**: tras arrastrar Ritmia a Aplicaciones, la primera
  vez haz **clic derecho sobre Ritmia → Abrir** y confirma con **Abrir**.
  Si en vez de eso sale «está dañada y no se puede abrir» (pasa cuando el
  `.dmg` se descargó con cuarentena y la firma ad-hoc no basta en esa
  versión de macOS), la vía es Terminal:
  `xattr -dr com.apple.quarantine /Applications/Ritmia.app` y abrirla de
  nuevo. Esto es exactamente el síntoma de no estar notarizada; la
  solución de fondo es el programa de desarrollador de Apple (99 $/año),
  decisión de Hckrcitoo, no del empaquetado.

## Web (GitHub Pages)

`.github/workflows/pages.yml` despliega `web/` con
`upload-pages-artifact` + `deploy-pages` en cada push a `main` que toque
`web/**` (y a mano con `workflow_dispatch`). Requisito único, una vez, en
el repo: **Settings → Pages → Build and deployment → Source = «GitHub
Actions»**. Sin eso el despliegue falla aunque el workflow esté bien. La
web debería enlazar descargas a
`https://github.com/SoyHckrcitoo/Ritmia/releases/latest/download/<asset>`,
que siempre apunta a la última release sin tocar la web.

## Build y verificación en local

```bash
bash scripts/build-local.sh [version]        # Linux / macOS / Git Bash
bash scripts/verificar-assets.sh [carpeta]   # defecto: dist
```

- `build-local.sh` genera iconos y compila para el sistema actual. En
  Linux además hace el portable de Windows si están el target
  `x86_64-pc-windows-gnu` y mingw; el setup no sale de Linux (Inno es
  solo Windows y no hay NSIS en la VM). En Mac Apple Silicon genera el
  `.dmg` arm64 (en Mac Intel se niega: excluido en v1). En Windows
  (Git Bash) genera portable y, si `ISCC` está en el PATH, el setup.
- `verificar-assets.sh` comprueba que están los 4 assets, muestra
  `file` de cada uno, en Mac monta cada `.dmg` y verifica la arquitectura
  con `lipo`, y valida `checksums.txt` con `sha256sum -c`/`shasum -c`.
  Sale con código ≠ 0 si algo falta o un hash no coincide.

## Riesgos conocidos del CI

- **Mac Intel fuera de v1**: no se compila ni se prueba; un usuario con
  Mac Intel no tiene asset que descargar (solo le queda la web). Es el
  alcance ordenado por el usuario, no un fallo del CI.
- **midir/cpal en Windows**: midir usa WinMM y cpal WASAPI; ambos vienen
  con el SDK de Windows del runner, sin instalación extra. El riesgo es
  de runtime (dispositivos MIDI/audio), no de compilación.
- **Tests en Linux**: si algún test abre ventana, audio o MIDI de verdad,
  fallará en el runner sin pantalla/dispositivos aunque la app esté bien.
  Los tests deben ser headless; si no, habrá que acotar qué corre en CI.
- **Sin `Cargo.lock` commiteado**, cada build resuelve dependencias de
  nuevo: una versión nueva de un crate puede romper el build sin tocar
  código. Si el lock se sube al repo (es texto UTF-8, puede), conviene
  añadir `--locked` a los `cargo build`/`cargo test` del workflow.
- **Inno Setup en el runner**: si la imagen `windows-latest` dejara de
  traerlo, el workflow lo instala con Chocolatey (añade minutos, no
  rompe). `ArchitecturesAllowed=x64compatible` requiere Inno Setup 6.3+;
  con uno anterior ISCC fallaría y habría que bajar a `x64`.
- **Firma**: mientras no haya certificados, SmartScreen/Gatekeeper
  avisarán en la primera instalación de cada usuario (pasos arriba) y la
  auto-actualización en Mac puede re-disparar Gatekeeper. No es un fallo
  del workflow; es el coste de no pagar firma.
