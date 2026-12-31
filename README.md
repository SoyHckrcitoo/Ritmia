# Ritmia

Aprende a tocar **Keys** (piano/teclado MIDI) y **Pads** (finger drumming) tocando de verdad. **Todo gratis: sin suscripción, sin cuentas y sin límites.** Antes de cada paso ves qué teclas/pads vas a usar («Escucha y posición»); en Keys las notas caen en vertical y su longitud es la duración (mantén la tecla hasta que la línea termine); en Pads la línea de tiempo avanza hacia la línea de golpeo con líneas verticales de compás. Nada se mueve hasta que empieza el tiempo, cada lección lleva música de acompañamiento integrada y Ritmia te dice al instante si vas a tiempo (verde), adelantado (naranja) o tarde (morado).

**Web jugable y descargas:** https://soyhckrcitoo.github.io/Ritmia/

Versión actual: **v3.2.0** — experiencia replicada al nivel de la referencia (reproductor, resultados, inicio, biblioteca y curso rediseñados) con identidad propia, selector de canciones con M4A y una canción distinta por lección.

## Descargar

Alcance actual: **Mac Apple Silicon (arm64) y Windows x64**. No hay versión Mac Intel.

- **Mac Apple Silicon (M1/M2/M3/M4):** [Ritmia-Mac-AppleSilicon.dmg](https://github.com/SoyHckrcitoo/Ritmia/releases/latest/download/Ritmia-Mac-AppleSilicon.dmg) — abre el dmg y arrastra Ritmia a Aplicaciones. Comprueba tu chip en menú Apple → Acerca de este Mac.
- **Windows x64:** [Ritmia-Windows-x64-portable.zip](https://github.com/SoyHckrcitoo/Ritmia/releases/latest/download/Ritmia-Windows-x64-portable.zip) — zip portable, sin instalar: descomprime y abre `Ritmia.exe`. Desde la v2 no hay instalador/setup de Windows.

## Actualizaciones

- **Mac:** la app se actualiza sola. Si tienes la v1 instalada, al abrirla verás el aviso de versión nueva: pulsa **«Actualizar ahora»** y Ritmia descarga el dmg de la última release, verifica su SHA-256 contra `checksums.txt`, sustituye la app y se reabre. Tu progreso se conserva. También puedes buscar actualizaciones en Ajustes.
- **Windows (v2 en adelante):** igual, desde dentro: descarga el zip portable, verifica su SHA-256, sustituye `Ritmia.exe` y se reabre.
- **Windows v1:** la v1 buscaba el antiguo setup, que ya no se publica. Para pasar a la versión actual descarga el zip portable de arriba una vez; a partir de ahí se actualiza sola.

Sin firmar (no hay certificado de pago), así que la primera vez:

- Windows SmartScreen: **Más información → Ejecutar de todas formas**.
- Mac Gatekeeper: **clic derecho sobre Ritmia → Abrir** y confirma con **Abrir**.

## Qué incluye

- 24 lecciones Keys + 24 Pads originales, etiquetadas por género (electrónica, techno, house, hip-hop, drum and bass, funk, rock, pop, ambient, breakbeat, R&B, afrobeats, latin) con filtros y ruta por niveles.
- 8 cursos con secuencia y progreso: finger drumming básico, subdivisiones rítmicas, coordinación/dos manos, patrones y escalas-acordes, grooves por géneros.
- Cada lección en 4 pasos progresivos, de la frase simple al arreglo completo.
- Modo **Tocar** (tempo objetivo, evaluado) y modo **Práctica**: slider BPM, Auto BPM (+10 solo si tocas bien, hasta el objetivo), loop por compases, Wait Mode (espera a que toques la nota correcta) y metrónomo con sonidos y subdivisiones.
- Resultados con revisión nota a nota y compás a compás, consejo de qué mejorar y botón para practicar la sección problemática.
- Objetivo diario de 5 minutos (configurable), calendario de progreso, racha, objetivo semanal (3 días), XP, trofeos y rangos de constancia «Estrella Ritmia» con desbloqueos.
- MIDI real con **detección automática del dispositivo** (Akai, Novation, Native Instruments, Arturia, Korg y más): propone la asignación completa, la compruebas tocando y se guarda por dispositivo. Sin hardware, teclado del ordenador (A–K piano, 1234/QWER/ASDF/ZXCV pads) y ratón.
- **Latencia mínima + calibración guiada**: juicio con el instante real del golpe y asistente para medir y corregir el desfase de tu equipo, guardado por dispositivo.
- **Mis canciones**: importa tus archivos MIDI o de audio (MP3/WAV/OGG/FLAC/M4A) y Ritmia genera el chart en local, o pega un link de Spotify/YouTube y juega sobre el reproductor oficial (sin descargar ni ripear nada). También puedes grabar tu propio chart tocando encima.
- Música de acompañamiento integrada y original por género, con volumen separado. Audio sintetizado propio, sin samples de terceros.
- La web incluye la misma versión jugable en el navegador (Web MIDI en Brave/Chrome, embeds oficiales de Spotify/YouTube) con progreso en el navegador.

## Desarrollo

App nativa en Rust (egui/eframe + midir + cpal), sin Electron ni navegador oculto.

```bash
cargo test
cargo build --release
```

La release sale de GitHub Actions (`.github/workflows/release.yml`), que compila **solo Mac Apple Silicon** (macos-15, arm64) y publica el dmg con un `checksums.txt` inicial. El zip portable de Windows se compila fuera de GitHub (cross-compile x86_64-pc-windows-gnu) y se sube a la release junto con el `checksums.txt` final (dmg + zip). Subir la versión en `Cargo.toml` y pushear a `main` (o tag `vX.Y.Z`) dispara la release. La web se despliega a GitHub Pages desde `web/`.

Licencia: proyecto personal de SoyHckrcitoo. Patrones y lecciones originales de Ritmia.
