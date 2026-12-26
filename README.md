# Ritmia

Aprende a tocar **Keys** (piano/teclado MIDI) y **Pads** (finger drumming) tocando de verdad: las notas caen en pantalla, Ritmia escucha lo que tocas con tu instrumento MIDI (o con el teclado del ordenador y el ratón) y te dice al instante si vas a tiempo (verde), adelantado (naranja) o tarde (morado).

**Web jugable y descargas:** https://soyhckrcitoo.github.io/Ritmia/

## Descargar

Alcance de la v1: **Windows x64 y Mac Apple Silicon (arm64)**. No hay versión Mac Intel.

- **Windows:** [Ritmia-Setup-Windows-x64.exe](https://github.com/SoyHckrcitoo/Ritmia/releases/latest/download/Ritmia-Setup-Windows-x64.exe) — instalador de doble clic, sin administrador. También hay [portable](https://github.com/SoyHckrcitoo/Ritmia/releases/latest/download/Ritmia-Windows-x64-portable.zip).
- **Mac Apple Silicon (M1/M2/M3/M4):** [Ritmia-Mac-AppleSilicon.dmg](https://github.com/SoyHckrcitoo/Ritmia/releases/latest/download/Ritmia-Mac-AppleSilicon.dmg) — abre el dmg y arrastra Ritmia a Aplicaciones. Comprueba tu chip en menú Apple → Acerca de este Mac.

La app **se actualiza sola**: al abrirla (y con el botón de Ajustes) busca la última versión, la descarga, verifica su SHA-256 y la instala sin que tengas que descargar nada a mano. Tu progreso se conserva.

Sin firmar (no hay certificado de pago), así que la primera vez:

- Windows SmartScreen: **Más información → Ejecutar de todas formas**.
- Mac Gatekeeper: **clic derecho sobre Ritmia → Abrir**.

## Qué incluye

- 12 lecciones Keys + 12 Pads originales, etiquetadas por género (electrónica, techno, house, hip-hop, drum and bass, funk, rock, pop, ambient, breakbeat, R&B, afrobeats, latin) con filtros y ruta por niveles.
- 5 cursos con secuencia y progreso: finger drumming básico, subdivisiones rítmicas, coordinación/dos manos, patrones y escalas-acordes, grooves por géneros.
- Cada lección en 4 pasos progresivos, de la frase simple al arreglo completo.
- Modo **Tocar** (tempo objetivo, evaluado) y modo **Práctica**: slider BPM, Auto BPM (+10 solo si tocas bien, hasta el objetivo), loop por compases, Wait Mode (espera a que toques la nota correcta) y metrónomo con sonidos y subdivisiones.
- Resultados con revisión nota a nota y compás a compás, consejo de qué mejorar y botón para practicar la sección problemática.
- Objetivo diario de 5 minutos (configurable), calendario de progreso, racha, objetivo semanal (3 días), XP, trofeos y rangos de constancia «Estrella Ritmia» con desbloqueos.
- MIDI real con mapeo learn para pads; sin hardware, teclado del ordenador (A–K piano, 1234/QWER/ASDF/ZXCV pads) y ratón. Audio sintetizado propio, sin samples.
- La web incluye la misma versión jugable en el navegador (Web MIDI en Brave/Chrome) con progreso en el navegador.

## Desarrollo

App nativa en Rust (egui/eframe + midir + cpal), sin Electron ni navegador oculto.

```bash
cargo test
cargo build --release
```

Las releases salen de GitHub Actions (`.github/workflows/release.yml`): subir la versión en `Cargo.toml` y pushear a `main` (o tag `vX.Y.Z`) compila Windows x64 y Mac arm64, genera setup/dmg/checksums y publica la release. La web se despliega a GitHub Pages desde `web/`.

Licencia: proyecto personal de SoyHckrcitoo. Patrones y lecciones originales de Ritmia.
