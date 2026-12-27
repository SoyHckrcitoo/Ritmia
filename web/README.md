# Ritmia — web jugable (v2.0.0)

Web estática de Ritmia 2.0, pensada para GitHub Pages desde el repo `SoyHckrcitoo/Ritmia`.
Sin CDN ni fuentes externas: todo el audio se sintetiza con WebAudio, el arte de
géneros/cursos/lecciones es SVG original generado en el navegador y el progreso
vive en `localStorage` (misma clave que la v1: las estrellas se conservan).

## Archivos

- `index.html` — portada premium con mockup de la app dibujado en CSS/SVG,
  instrumentos, géneros, cursos, juego (sidebar + reproductor), progreso y descargas.
- `logic.js` — lógica pura compartida (scoring, revisión, Auto BPM, loop, Wait Mode,
  pasos, objetivo diario/semanal, cursos, filtros, buscador, nota S/A/B/C) y el
  catálogo completo: 24 lecciones Keys + 24 Pads y 8 cursos, con patrones originales
  (parte escritos a mano y parte generados por código desde motivos por género).
  Se carga como script clásico, así que también funciona abriendo el archivo en local.
- `tests.mjs` — tests de esa lógica y del catálogo con Node: `node tests.mjs`.

## Qué incluye

- 48 lecciones (24 Keys + 24 Pads) en 13 géneros, con tarjetas con arte por género,
  buscador sin acentos y biblioteca filtrable por género/modo/dificultad o ruta por niveles.
- 8 cursos originales por técnica/objetivo con secuencia, progreso y siguiente
  lección recomendada (desbloqueo suave).
- Lecciones en 4 pasos progresivos con progreso por paso.
- Reproductor inmersivo: carriles con brillo, estelas de luz, juicios flotantes,
  partículas al acertar, combo, progreso por compases y cuenta atrás con anillo.
- Modos Tocar (tempo objetivo, evaluado, con nota S/A/B/C y anillo de precisión) y
  Práctica (slider BPM, Auto BPM +10, loop por compases, Wait Mode, metrónomo con
  sonidos y subdivisiones).
- Revisión nota a nota por compases con consejo y «Practicar esta sección».
- Objetivo diario configurable (5 min por defecto), calendario, racha, semana,
  trofeos, rango «Estrella Ritmia» y temas desbloqueables.
- Web MIDI real (Chrome/Edge/Brave) con mapeo learn de pads, más teclado del
  ordenador, ratón y táctil. Responsive móvil sin desbordamiento horizontal.

## Descargas de la app (v2.0.0)

Solo dos: **Windows x64** y **Mac Apple Silicon (M1/M2/M3/M4)**, desde la última
release de GitHub. Sin firmar (SmartScreen/Gatekeeper piden confirmación la
primera vez) y con auto-actualización desde dentro de la app.
