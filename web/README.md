# Ritmia — web jugable

Web estática de Ritmia v1, pensada para GitHub Pages desde el repo `SoyHckrcitoo/Ritmia`.
Sin CDN ni fuentes externas: todo el audio se sintetiza con WebAudio y el progreso
vive en `localStorage` del navegador.

## Archivos

- `index.html` — portada, juego (Keys/Pads), cursos, progreso y descargas.
- `logic.js` — lógica pura compartida (scoring, revisión, Auto BPM, loop, Wait Mode,
  pasos, objetivo diario/semanal, cursos, filtros). Se carga como script clásico,
  así que también funciona abriendo el archivo en local.
- `tests.mjs` — tests de esa lógica con Node: `node tests.mjs`.

## Qué incluye

- 24 lecciones (12 Keys + 12 Pads) etiquetadas por género, con biblioteca filtrable
  por género/modo/dificultad y ruta por niveles.
- 5 cursos originales por técnica/objetivo con secuencia, progreso y siguiente
  lección recomendada (desbloqueo suave).
- Lecciones en 4 pasos progresivos con progreso por paso.
- Modos Tocar (tempo objetivo, evaluado) y Práctica (slider BPM, Auto BPM +10,
  loop por compases, Wait Mode, metrónomo con sonidos y subdivisiones).
- Revisión nota a nota por compases con consejo y «Practicar esta sección».
- Objetivo diario configurable (5 min por defecto), calendario, racha, semana,
  trofeos, rango «Estrella Ritmia» y temas desbloqueables.
- Web MIDI real (Chrome/Edge/Brave) con mapeo learn de pads, más teclado del
  ordenador, ratón y táctil.

## Descargas de la app (v1)

Solo dos: **Windows x64** y **Mac Apple Silicon (M1/M2/M3/M4)**, desde la última
release de GitHub. Sin firmar (SmartScreen/Gatekeeper piden confirmación la
primera vez) y con auto-actualización desde dentro de la app.
