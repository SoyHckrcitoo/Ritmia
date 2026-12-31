# Ritmia — web jugable (v3.2.0)

Web estática de Ritmia 3.2.0, todo gratis, sin suscripción y sin cuentas, pensada
para GitHub Pages desde el repo `SoyHckrcitoo/Ritmia`. Sin CDN ni fuentes externas
(salvo los reproductores oficiales incrustados de YouTube/Spotify cuando el usuario
pega un link): el audio se sintetiza con WebAudio, el arte es SVG original y el
progreso vive en `localStorage` (misma clave que la v1: las estrellas se conservan).
Mis canciones (archivos y charts) se guardan en IndexedDB, solo en el navegador.

## Archivos

- `index.html` — portada, instrumentos, géneros, cursos, juego (sidebar +
  reproductor), Mis canciones, progreso, ajustes y descargas.
- `logic.js` — lógica pura compartida y catálogo completo (24 Keys + 24 Pads,
  8 cursos). En v3 suma: calibración de latencia sin outliers, perfiles de
  dispositivos MIDI y asistente de 4 toques, parseo de links Spotify/YouTube,
  parser MIDI (.mid) propio, análisis local de audio (onsets/tempo/croma),
  chart desde análisis o tap recording y duraciones de notas largas Keys.
- `tests.mjs` — tests con Node: `node tests.mjs` (40 tests).

## Qué incluye la v3.2.0

- Pantalla previa «Escucha y posición» antes de cada paso: rejilla 4×4 gris con
  solo los pads del paso encendidos en su color (kick azul, caja amarilla…) o
  piano con solo las teclas usadas, manos/dedos guía con número y color,
  «Escuchar el paso», editar distribución y girar distribución (guardado).
- Keys vertical: carriles por tecla, notas-línea cuya longitud es la duración;
  hay que mantener la tecla mientras la línea cruza la zona de golpeo (60 % por
  entrar a tiempo + 40 % por mantener; soltar antes = fallo parcial). Duración
  real si viene de MIDI/tap grabado; si no, derivada del hueco hasta el
  siguiente ataque (notas largas reales en pasos avanzados).
- Pads horizontal: timeline hacia playhead vertical fijo con triángulo, líneas
  de compás/beat, carriles por sonido con etiqueta y mini-rejilla 4×4, notas
  cuadradas del color del pad, pestañas Tocar/Práctica, progreso y botones
  circulares atrás/pausa/reiniciar. Junto al timeline, rejilla 4×4 grande y
  protagonista (debajo en móvil) con color/nombre/tecla por pad: se ilumina al
  tocarlo, marca con «TOCA» el pad que viene y es clicable/táctil.
- Latencia mínima: WebAudio `latencyHint: "interactive"`, juicio con timestamp
  del evento (MIDI/teclado/ratón), asistente de calibración guiado (clic regular,
  10 toques, desfase medio sin outliers, ajuste fino, verificación
  Perfecto/Adelantado/Tarde antes de guardar), offset por dispositivo y
  latencia estimada visible. Sin prometer «0 delay» literal.
- Detección automática Web MIDI con perfiles por nombre (Akai MPK/MPD/MPC,
  Novation Launchpad/Launchkey, NI Maschine/Komplete, Arturia
  MiniLab/BeatStep/KeyLab, Korg nano, Roland, Yamaha, Alesis, M-Audio, Nektar
  y genéricos/GM) y configuración guiada por pasos: detectado → comprobar
  tocando (vista previa que se ilumina) → corregir con learn o asistente de
  4 toques → guardar por dispositivo. Sin Web MIDI: mensaje claro y fallback
  teclado/ratón/táctil.
- Mis canciones (solo en esta web): importar MIDI (pistas, tempo, densidad,
  transposición), importar audio MP3/WAV/OGG/M4A con análisis local y backing
  sincronizado, links Spotify/YouTube con oEmbed y reproductor oficial
  incrustado (chart de archivo/MIDI/biblioteca o grabado tocando encima,
  desfase ajustable; sin descargar ni convertir audio), tap recording con
  metrónomo/audio/link, biblioteca en IndexedDB con jugar/práctica/resultados,
  renombrar/borrar y aviso si no cabe.
- Nada se mueve hasta t=0: en posición, vista previa y cuenta atrás notas,
  líneas de compás y playhead quedan quietos en la posición inicial; el
  movimiento (y la música) empieza exactamente tras la cuenta atrás, sin
  salto. Pausa congela y reiniciar vuelve a la posición inicial quieta.
- Música integrada: cada lección tiene su propia canción de acompañamiento
  (semilla determinista por id de lección: tonalidad, progresión, bajo y
  melodía propios; el género solo da el carácter de la batería), con motivos
  de dominio público adaptados donde encajan (Oda a la Alegría 1824, Canon de
  Pachelbel c. 1694, Estrellita s. XVIII, Greensleeves tradicional) y melodía
  original generada en el resto. Crece del paso 1 (simple) al 4 (arreglo
  completo), sincronizada con tempo/compases, sin samples, con volumen
  separado de instrumento y metrónomo en reproductor y Ajustes, y opción de
  apagarla. En Keys va suave y bajo tu registro; en Pads sin kick/caja/clap.
- Reproductor inmersivo a ventana completa al tocar (salida clara, pausa,
  reiniciar y pantalla completa), minimapa superior con un punto por nota
  según su estado y ventana de progreso, playhead amarillo al 28 % en Pads,
  carriles uno por sonido (Kick y Kick 2 comparten carril), notas cuadradas
  color por sonido en pendiente (kick azul, caja amarilla) y recolor por
  juicio (verde a tiempo, naranja adelantado, morado tarde, rojo fallo),
  cuenta atrás circular 1-2-3-4 con todo quieto hasta t=0 y aviso de mitad
  no bloqueante una sola vez con gráfico circular. Keys con el mismo
  lenguaje y notas-línea.
- Resultados con estrellas en secuencia a dorado, barra de precisión,
  puntuación contando, insignias hexagonales propias (Preciso, Constante,
  Combo, Ritmo) solo cuando las métricas reales las sostienen, desglose con
  barras, repetir/siguiente y recompensa de racha si aplica.
- Inicio con saludo, sesión de hoy de 3 tarjetas (seguir, intereses, reto),
  reto semanal y destacadas; biblioteca densa con arte, estrellas, duración
  y BPM; curso como ruta vertical serpenteante de nodos sobre degradado con
  resumen de estadísticas; desglose de estrellas con barras en Progreso.
- Onboarding de primera vez (nivel, instrumento, géneros) en localStorage,
  saltable y sin bloquear perfiles existentes: con progreso previo no se
  enseña nunca.
- 48 lecciones, 8 cursos, Práctica (BPM, Auto BPM, loop, Wait Mode, metrónomo),
  revisión nota a nota, objetivo diario/racha/trofeos. Con audio de fondo o
  reproductor oficial el tempo lo manda la canción: loop/Wait/cambio de BPM
  no aplican y la UI lo dice.

## Descargas de la app (v3.2.0)

Solo dos: **Windows x64** (zip portable) y **Mac Apple Silicon (M1/M2/M3/M4)**
(dmg), desde la última release de GitHub. Sin firmar (SmartScreen/Gatekeeper
piden confirmación la primera vez) y con auto-actualización desde dentro.
