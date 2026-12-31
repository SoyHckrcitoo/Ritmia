/* Tests de la lógica pura de Ritmia. Ejecutar: node tests.mjs
   No afecta a GitHub Pages: es solo un archivo más en la carpeta web. */
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const requireFs = () => createRequire(import.meta.url)("node:fs");
const L = createRequire(import.meta.url)("./logic.js");

let passed = 0;
function test(name, fn) {
  fn();
  passed++;
  console.log("ok -", name);
}

/* Scoring / clasificación */
test("clasifica a tiempo, temprano, tarde y fallo", () => {
  assert.equal(L.classifyTiming(0), "perfect");
  assert.equal(L.classifyTiming(50), "perfect");
  assert.equal(L.classifyTiming(-50), "perfect");
  assert.equal(L.classifyTiming(-120), "early");
  assert.equal(L.classifyTiming(120), "late");
  assert.equal(L.classifyTiming(201), "miss");
  assert.equal(L.classifyTiming(null), "miss");
  assert.equal(L.pointsFor(10), 300);
  assert.ok(L.pointsFor(-150) < 300 && L.pointsFor(-150) >= 120);
  assert.equal(L.pointsFor(999), 0);
});

/* Revisión nota a nota por compases */
test("revisión agrupa por compás, marca inconsistentes y aconseja", () => {
  const notes = [
    { beat: 0, value: 60, result: "perfect", deltaMs: 10 },
    { beat: 1, value: 62, result: "early", deltaMs: -130 },
    { beat: 2, value: 64, result: "late", deltaMs: 140 },
    { beat: 3, value: 65, result: "perfect", deltaMs: -20 },
    { beat: 4, value: 67, result: "miss", deltaMs: null },
    { beat: 5, value: 67, result: "miss", deltaMs: null },
    { beat: 6, value: 64, result: "perfect", deltaMs: 0 },
    { beat: 7, value: 60, result: "perfect", deltaMs: 30 }
  ];
  const review = L.buildReview(notes);
  assert.equal(review.bars.length, 2);
  assert.deepEqual(review.counts, { perfect: 4, early: 1, late: 1, miss: 2 });
  assert.equal(review.worstBar, 2);
  assert.ok(review.inconsistentBars.includes(2));
  assert.ok(review.bars[0].notes[1].deltaMs === -130);
  assert.match(L.adviceFor(review), /compás 2|escapan/);
  const earlyReview = L.buildReview([
    { beat: 0, value: 60, result: "early", deltaMs: -150 },
    { beat: 1, value: 60, result: "early", deltaMs: -140 },
    { beat: 2, value: 60, result: "early", deltaMs: -160 },
    { beat: 3, value: 60, result: "early", deltaMs: -130 }
  ]);
  assert.match(L.adviceFor(earlyReview), /adelantarte/);
});

/* Auto BPM */
test("Auto BPM sube +10 solo si acierta y para en el objetivo", () => {
  assert.equal(L.nextAutoBpm(70, 100, 90, true), 80);
  assert.equal(L.nextAutoBpm(70, 100, 79, true), 70);
  assert.equal(L.nextAutoBpm(95, 100, 100, true), 100);
  assert.equal(L.nextAutoBpm(100, 100, 100, true), 100);
  assert.equal(L.nextAutoBpm(70, 100, 100, false), 70);
});

/* Loop por compases */
test("loop respeta compases de inicio y fin", () => {
  const notes = [[0, 12], [2, 13], [4, 12], [6, 13], [8, 12], [12, 15]];
  const { loop, notes: inLoop } = L.loopNotes(notes, 2, 3, 4);
  assert.equal(loop.startBeat, 4);
  assert.equal(loop.endBeat, 12);
  assert.equal(loop.beats, 8);
  assert.deepEqual(inLoop.map(n => n.originalBeat), [4, 6, 8]);
  assert.deepEqual(inLoop.map(n => n.beat), [0, 2, 4]);
  const clamped = L.clampLoop(0, 99, 4);
  assert.equal(clamped.startBar, 1);
  assert.equal(clamped.endBar, 4);
  const inverted = L.clampLoop(3, 1, 4);
  assert.ok(inverted.endBar >= inverted.startBar);
});

/* Wait Mode */
test("Wait Mode espera la nota correcta y no avanza con errores", () => {
  const wait = L.createWaitMode([
    { time: 0, value: 60 }, { time: 1, value: 64 },
    { time: 2, value: 65 }, { time: 2, value: 69 }, { time: 3, value: 72 }
  ]);
  assert.equal(wait.update(-0.5), false);
  assert.equal(wait.update(0), true);
  assert.deepEqual(wait.waitingFor, [60]);
  assert.equal(wait.press(62).accepted, false);
  assert.equal(wait.waiting, true);
  assert.equal(wait.press(60).groupDone, true);
  assert.equal(wait.update(0.5), false);
  assert.equal(wait.update(1.2), true);
  wait.press(64);
  assert.equal(wait.update(2), true);
  assert.deepEqual(wait.waitingFor.sort(), [65, 69]);
  assert.equal(wait.press(65).groupDone, false);
  assert.equal(wait.waiting, true);
  assert.equal(wait.press(69).groupDone, true);
  wait.update(3);
  const last = wait.press(72);
  assert.equal(last.done, true);
  assert.equal(wait.done, true);
});

/* Pasos progresivos */
test("pasos: simple < base < casi completo <= completo", () => {
  const notes = [[0, 60], [0, 64], [0.5, 62], [1, 64], [1.25, 65], [2, 67],
                 [4, 60], [4.5, 62], [5, 64], [6, 65], [8, 67], [9, 64]];
  const s1 = L.stepNotes(notes, 1), s2 = L.stepNotes(notes, 2);
  const s3 = L.stepNotes(notes, 3), s4 = L.stepNotes(notes, 4);
  assert.ok(s1.length >= 3 && s1.length < s4.length);
  assert.ok(s1.every(n => n[0] < 8 && Number.isInteger(n[0])));
  assert.ok(s2.length > s1.length && s2.length < s4.length);
  assert.ok(s3.length >= s2.length && s3.length <= s4.length);
  assert.equal(s4.length, notes.length);
  assert.ok(!s3.some(n => n[0] === 1.25), "paso 3 quita semicorcheas");
});

/* Objetivo diario / semanal / racha con fechas simuladas */
test("objetivo diario, racha y semana con fechas simuladas", () => {
  let days = {};
  days = L.addPracticeTime(days, "2026-12-21", 300); // lunes, 5 min
  days = L.addPracticeTime(days, "2026-12-22", 360);
  days = L.addPracticeTime(days, "2026-12-23", 120); // no cumple
  days = L.addPracticeTime(days, "2026-12-24", 300);
  days = L.addPracticeTime(days, "2026-12-25", 600);
  assert.equal(L.goalMet(days, "2026-12-21", 5), true);
  assert.equal(L.goalMet(days, "2026-12-23", 5), false);
  const week = L.weekStatus(days, 5, "2026-12-25"); // viernes
  assert.equal(week.days[0].key, "2026-12-21");
  assert.equal(week.metDays, 4);
  assert.equal(week.achieved, true);
  assert.equal(L.streak(days, 5, "2026-12-25"), 2);
  assert.equal(L.streak(days, 5, "2026-12-26"), 2, "hoy sin cumplir no rompe la racha de ayer");
  assert.equal(L.streak(days, 5, "2026-12-27"), 0);
  const cal = L.calendarMonth(2026, 11, days, 5, "2026-12-25");
  const cells = cal.filter(Boolean);
  assert.equal(cells.length, 31);
  assert.equal(cells.find(c => c.key === "2026-12-25").minutes, 10);
  assert.equal(cells.find(c => c.key === "2026-12-25").isToday, true);
  const rank = L.consistencyRank(days);
  assert.equal(rank.activeDays, 5);
  assert.ok(rank.next);
});

/* Cursos */
test("curso: progreso %, siguiente recomendada, avance por lección suelta y duración", () => {
  const course = { id: "c1", lessonIds: ["a", "b", "c", "d"] };
  const lessonsById = {
    a: { totalBeats: 16, bpm: 60 }, b: { totalBeats: 16, bpm: 60 },
    c: { totalBeats: 32, bpm: 120 }, d: { totalBeats: 16, bpm: 60 }
  };
  let progress = {};
  assert.equal(L.courseProgress(course, progress).pct, 0);
  assert.equal(L.nextRecommendedLesson(course, progress), "a");
  // Completar una lección suelta (fuera del curso) también avanza el curso.
  progress = { b: { stars: 2 } };
  let cp = L.courseProgress(course, progress);
  assert.equal(cp.done, 1);
  assert.equal(cp.pct, 25);
  assert.equal(cp.stars, 2);
  assert.equal(cp.maxStars, 12);
  assert.equal(L.nextRecommendedLesson(course, progress), "a");
  progress = { a: { stars: 3 }, b: { stars: 2 }, c: { stars: 1 }, d: { stars: 0 } };
  assert.equal(L.nextRecommendedLesson(course, progress), "d");
  progress.d = { stars: 1 };
  cp = L.courseProgress(course, progress);
  assert.equal(cp.pct, 100);
  assert.equal(cp.complete, true);
  assert.equal(L.nextRecommendedLesson(course, progress), null);
  // 16+16+16+16 s por pasada = 64 s; x3 pasadas = 192 s -> 3 min
  assert.equal(L.estimatedCourseMinutes(course, lessonsById), 3);
});

/* Filtros de biblioteca */
test("filtros por género, modo y dificultad", () => {
  const lessons = [
    { id: "1", genre: "House", mode: "pads", diff: 2 },
    { id: "2", genre: "House", mode: "keys", diff: 3 },
    { id: "3", genre: "Funk", mode: "pads", diff: 2 }
  ];
  assert.equal(L.filterLessons(lessons, { genre: "House" }).length, 2);
  assert.equal(L.filterLessons(lessons, { genre: "House", mode: "pads" }).length, 1);
  assert.equal(L.filterLessons(lessons, { difficulty: 2 }).length, 2);
  assert.equal(L.filterLessons(lessons, { genre: "all", mode: "all", difficulty: "all" }).length, 3);
});


/* v2: nota S/A/B/C */
test("nota S/A/B/C por precisión", () => {
  assert.equal(L.gradeFor(100).grade, "S");
  assert.equal(L.gradeFor(95).grade, "S");
  assert.equal(L.gradeFor(94.9).grade, "A");
  assert.equal(L.gradeFor(85).grade, "A");
  assert.equal(L.gradeFor(70).grade, "B");
  assert.equal(L.gradeFor(69).grade, "C");
  assert.equal(L.gradeFor(0).grade, "C");
  assert.equal(L.gradeFor(NaN).grade, "C");
});

/* v2: buscador sin acentos + filtro combinado */
test("buscador encuentra por título, género y modo sin acentos", () => {
  const all = L.ALL_LESSONS;
  assert.ok(L.searchLessons(all, "electronica").length >= 3);
  assert.ok(L.searchLessons(all, "clave").some(l => l.id === "pads-16"));
  assert.ok(L.searchLessons(all, "house pads").every(l => l.mode === "pads"));
  assert.equal(L.searchLessons(all, "").length, all.length);
  assert.equal(L.searchLessons(all, "zzz-inexistente").length, 0);
  const filtered = L.filterLessons(all, { genre: "House", mode: "pads", query: "cuatro" });
  assert.ok(filtered.length >= 1 && filtered.every(l => l.genre === "House"));
});

/* v2: catálogo 24 Keys + 24 Pads, 8 cursos, todo jugable */
test("catálogo v2: 24+24 lecciones válidas y 8 cursos con referencias reales", () => {
  assert.equal(L.KEYS_LESSONS.length, 24);
  assert.equal(L.PADS_LESSONS.length, 24);
  assert.equal(L.COURSES.length, 8);
  const ids = new Set(L.ALL_LESSONS.map(l => l.id));
  assert.equal(ids.size, 48, "ids únicos (compatibles con el progreso v1)");
  for (let i = 1; i <= 24; i++) {
    assert.ok(ids.has("keys-" + i), "keys-" + i);
    assert.ok(ids.has("pads-" + i), "pads-" + i);
  }
  for (const lesson of L.ALL_LESSONS) {
    assert.ok(L.GENRES.includes(lesson.genre), lesson.id + " género conocido");
    assert.ok(L.GENRE_ART[lesson.genre], lesson.id + " género con arte");
    assert.ok(lesson.bpm >= 50 && lesson.bpm <= 140, lesson.id + " BPM jugable");
    assert.ok(lesson.diff >= 1 && lesson.diff <= 5, lesson.id + " dificultad 1-5");
    assert.ok(lesson.notes.length >= 8, lesson.id + " con notas suficientes");
    assert.ok(lesson.totalBars >= 3, lesson.id + " al menos 3 compases");
    let prev = -Infinity;
    for (const [beat, value] of lesson.notes) {
      assert.ok(beat >= prev, lesson.id + " notas ordenadas");
      prev = beat;
      if (lesson.mode === "keys") assert.ok(value >= 60 && value <= 83, lesson.id + " nota en el piano");
      else assert.ok(value >= 0 && value <= 15, lesson.id + " pad 0-15");
    }
    const steps = [1, 2, 3, 4].map(s => L.stepNotes(lesson.notes, s).length);
    assert.ok(steps[0] >= 3, lesson.id + " paso 1 jugable");
    assert.ok(steps[0] <= steps[1] && steps[1] <= steps[3], lesson.id + " pasos progresivos");
    assert.equal(steps[3], lesson.notes.length, lesson.id + " paso 4 completo");
  }
  const courseIds = new Set(L.COURSES.map(c => c.id));
  assert.equal(courseIds.size, 8);
  for (const course of L.COURSES) {
    assert.ok(course.lessonIds.length >= 5, course.id + " con secuencia");
    for (const id of course.lessonIds) assert.ok(L.LESSON_BY_ID[id], course.id + " -> " + id + " existe");
    assert.ok(L.estimatedCourseMinutes(course, L.LESSON_BY_ID) >= 1);
  }
  for (const genre of L.GENRES) {
    assert.ok(L.ALL_LESSONS.some(l => l.genre === genre), "género con lecciones: " + genre);
  }
});


/* ===== v3: calibración, perfiles, links, MIDI, audio ===== */
test("v3 calibración: desfase medio sin outliers", () => {
  const r = L.calibrationOffset([40, 42, 38, 41, 39, 43, 40, 300, -220, 41]);
  assert.equal(r.offsetMs, 41);
  assert.equal(r.used, 8);
  assert.equal(r.rejected, 2);
  assert.equal(r.reliable, true);
  assert.equal(L.calibrationOffset([]).reliable, false);
  assert.equal(L.correctedDelta(91, 41), 50);
  assert.equal(L.timingLabelEs(L.correctedDelta(91, 41)), "Perfecto");
  assert.equal(L.timingLabelEs(-90), "Adelantado");
  assert.equal(L.timingLabelEs(90), "Tarde");
});

test("v3 perfiles MIDI: detección por nombre y mapas de pads", () => {
  const cases = [
    ["MPK mini mk3", "akai-mpk"], ["Akai MPD218", "akai-mpd"],
    ["MPC One", "akai-mpc"], ["Launchpad X", "novation-launchpad"],
    ["Launchkey Mini MK3", "novation-launchkey"], ["Maschine Mikro MK3", "ni-maschine"],
    ["Komplete Kontrol A49", "ni-komplete"], ["MiniLab 3", "arturia-minilab"],
    ["BeatStep Pro", "arturia-beatstep"], ["KeyLab Essential 49", "arturia-keylab"],
    ["nanoPAD2", "korg-nanopad"], ["nanoKEY2", "korg-nanokey"],
    ["Roland A-49", "roland-keys"], ["Yamaha P-125", "yamaha-keys"],
    ["Alesis V25", "alesis-v"], ["Oxygen Pro 49", "maudio-oxygen"],
    ["Nektar Impact LX49+", "nektar-impact"], ["USB MIDI Keyboard", "generic-keys"]
  ];
  for (const [name, id] of cases) assert.equal(L.detectDeviceProfile(name).id, id, name);
  assert.equal(L.detectDeviceProfile("Cosa Rara 3000").unknown, true);
  // Cromático base 36: inferior izquierdo (36) -> pad 12 (kick), superior der (51) -> pad 3
  const chrom = L.buildPadMapForProfile(L.detectDeviceProfile("MPD218"));
  assert.equal(chrom[36], 12); assert.equal(chrom[39], 15);
  assert.equal(chrom[48], 0); assert.equal(chrom[51], 3);
  assert.equal(Object.keys(chrom).length, 16);
  // Launchpad: 11 inferior izq -> 12; 44 superior der del bloque -> 3
  const lp = L.buildPadMapForProfile(L.detectDeviceProfile("Launchpad X"));
  assert.equal(lp[11], 12); assert.equal(lp[44], 3);
  // MPC clásico: 37 inferior izq -> 12, 53 superior der -> 3
  const mpc = L.buildPadMapForProfile(L.detectDeviceProfile("MPC Live"));
  assert.equal(mpc[37], 12); assert.equal(mpc[53], 3);
  // GM: kick 36 -> 12, caja 38 -> 13, hat 42 -> 14
  assert.equal(L.gmPadForNote(36), 12);
  assert.equal(L.gmPadForNote(38), 13);
  assert.equal(L.gmPadForNote(42), 14);
  assert.equal(L.foldMidiToRange(48), 60);
  assert.equal(L.foldMidiToRange(96), 84 - 12);
  assert.equal(L.foldMidiToRange(72), 72);
});

test("v3 asistente 4 toques deduce el mapa de un desconocido", () => {
  // Rejilla cromática base 40, columnas +1, filas +4
  const deduced = L.deducePadMapFromCorners([40, 43, 52, 55]);
  assert.ok(deduced);
  assert.equal(deduced.map[40], 12);
  assert.equal(deduced.map[55], 3);
  assert.equal(Object.keys(deduced.map).length, 16);
  // Rejilla tipo Launchpad base 11 (+1 columna, +10 fila)
  const lp = L.deducePadMapFromCorners([11, 14, 41, 44]);
  assert.equal(lp.map[11], 12); assert.equal(lp.map[44], 3);
  // Inconsistente -> null
  assert.equal(L.deducePadMapFromCorners([40, 43, 52, 99]), null);
  assert.equal(L.deducePadMapFromCorners([40, 40, 52, 55]), null);
});

test("v3 links Spotify/YouTube: parseo sin ripear", () => {
  const yt = L.parseMediaLink("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42s");
  assert.equal(yt.platform, "youtube"); assert.equal(yt.id, "dQw4w9WgXcQ");
  assert.match(yt.embedUrl, /youtube-nocookie\.com\/embed\/dQw4w9WgXcQ/);
  assert.match(yt.oembedUrl, /youtube\.com\/oembed/);
  assert.equal(L.parseMediaLink("https://youtu.be/dQw4w9WgXcQ?si=x").id, "dQw4w9WgXcQ");
  assert.equal(L.parseMediaLink("https://www.youtube.com/shorts/abcDEF123_-").id, "abcDEF123_-");
  assert.equal(L.parseMediaLink("https://music.youtube.com/watch?v=dQw4w9WgXcQ").platform, "youtube");
  const sp = L.parseMediaLink("https://open.spotify.com/intl-es/track/4cOdK2wGLETKBW3PvgPWqT?si=zz");
  assert.equal(sp.platform, "spotify"); assert.equal(sp.kind, "track");
  assert.match(sp.embedUrl, /open\.spotify\.com\/embed\/track\//);
  assert.equal(L.parseMediaLink("spotify:track:4cOdK2wGLETKBW3PvgPWqT").id, "4cOdK2wGLETKBW3PvgPWqT");
  assert.equal(L.parseMediaLink("https://example.com/video/123"), null);
  assert.equal(L.parseMediaLink("no es un link"), null);
  assert.equal(L.parseMediaLink(""), null);
});

function buildMidiFixture() {
  // Formato 1, PPQ 480. Pista 0: tempo 120 BPM. Pista 1: melodía. Pista 2: batería (canal 10).
  const u32 = n => [(n >>> 24) & 255, (n >>> 16) & 255, (n >>> 8) & 255, n & 255];
  const u16 = n => [(n >> 8) & 255, n & 255];
  const vlq = n => { const out = [n & 127]; n >>= 7; while (n) { out.unshift((n & 127) | 128); n >>= 7; } return out; };
  const track = events => {
    const body = events.flat();
    return [..."MTrk"].map(c => c.charCodeAt(0)).concat(u32(body.length), body);
  };
  const header = [..."MThd"].map(c => c.charCodeAt(0)).concat(u32(6), u16(1), u16(3), u16(480));
  const tempoTrack = track([
    [...vlq(0), 0xff, 0x03, 5, ..."Tempo"].map(x => typeof x === "string" ? x.charCodeAt(0) : x),
    [...vlq(0), 0xff, 0x51, 3, 0x07, 0xa1, 0x20], // 500000 us = 120 BPM
    [...vlq(0), 0xff, 0x2f, 0]
  ]);
  // Melodía: Do4 Mi4 Sol4 Do5 en negras (running status en la 2ª nota), luego acorde
  const melody = track([
    [...vlq(0), 0x90, 60, 100], [...vlq(480), 0x80, 60, 0],
    [...vlq(0), 0x90, 64, 90], [...vlq(480), 64, 0], // running status, vel 0 = off
    [...vlq(0), 0x90, 67, 95], [...vlq(480), 0x80, 67, 0],
    [...vlq(0), 0x90, 48, 100], [...vlq(0), 0x90, 72, 100],
    [...vlq(960), 0x80, 48, 0], [...vlq(0), 0x80, 72, 0],
    [...vlq(0), 0xff, 0x2f, 0]
  ]);
  // Batería canal 9: kick 36, hat 42, caja 38, hat 42 (corcheas)
  const drums = track([
    [...vlq(0), 0x99, 36, 110], [...vlq(240), 0x89, 36, 0],
    [...vlq(0), 0x99, 42, 80], [...vlq(240), 0x89, 42, 0],
    [...vlq(0), 0x99, 38, 105], [...vlq(240), 0x89, 38, 0],
    [...vlq(0), 0x99, 42, 80], [...vlq(240), 0x89, 42, 0],
    [...vlq(0), 0xff, 0x2f, 0]
  ]);
  return new Uint8Array([...header, ...tempoTrack, ...melody, ...drums]);
}

test("v3 parser MIDI propio: pistas, tempo, running status y charts", () => {
  const parsed = L.parseMidiFile(buildMidiFixture());
  assert.equal(parsed.format, 1);
  assert.equal(parsed.ppq, 480);
  assert.equal(parsed.bpm, 120);
  assert.equal(parsed.tracks.length, 3);
  assert.equal(parsed.tracks[0].name, "Tempo");
  assert.equal(parsed.tracks[1].noteCount, 5);
  assert.equal(parsed.tracks[2].isDrums, true);
  const keys = L.midiChartFromTrack(parsed, 1, { mode: "keys", density: 0.8 });
  // 48 se pliega a 60 por octavas; el acorde queda 60+72 en el beat 3
  assert.deepEqual(keys.notes, [[0, 60, 1], [1, 64, 1], [2, 67, 1], [3, 60, 2], [3, 72, 2]]);
  assert.equal(keys.bpm, 120);
  assert.ok(keys.difficulty >= 1 && keys.difficulty <= 5);
  const pads = L.midiChartFromTrack(parsed, 2, { mode: "pads", density: 0.8 });
  assert.deepEqual(pads.notes.map(n => n.slice(0, 2)), [[0, 12], [0.5, 14], [1, 13], [1.5, 14]]);
  assert.throws(() => L.parseMidiFile(new Uint8Array([1, 2, 3])), /MIDI/);
  assert.equal(L.difficultyFromDensity(0.2, 1), 1);
  assert.equal(L.difficultyFromDensity(3.5, 3), 5);
});

test("v3 análisis de audio sintético: tempo, onsets y chart", () => {
  // 8 segundos a 120 BPM: golpe grave (kick) en cada pulso y tono agudo en contratiempo
  const sr = 22050, dur = 8, samples = new Float32Array(sr * dur);
  const burst = (t0, freq, amp, len) => {
    const start = Math.floor(t0 * sr), n = Math.floor(len * sr);
    for (let i = 0; i < n && start + i < samples.length; i++) {
      samples[start + i] += amp * Math.sin(2 * Math.PI * freq * i / sr) * Math.exp(-i / (sr * 0.05));
    }
  };
  for (let beat = 0; beat < 16; beat++) {
    burst(beat * 0.5, 90, 0.9, 0.22);            // kick en el pulso
    burst(beat * 0.5 + 0.25, 5200, 0.35, 0.08);  // hat en contratiempo
  }
  const analysis = L.analyzeAudio(samples, sr);
  assert.ok(Math.abs(analysis.bpm - 120) <= 6, "bpm detectado " + analysis.bpm);
  assert.ok(analysis.onsets.length >= 20, "onsets " + analysis.onsets.length);
  const pads = L.chartFromAnalysis(analysis, { mode: "pads", density: 0.7 });
  assert.ok(pads.notes.length >= 16);
  assert.ok(pads.notes.some(n => n[1] === 12), "hay kicks en el chart de pads");
  assert.ok(pads.notes.every(n => n[1] >= 0 && n[1] <= 15));
  const keys = L.chartFromAnalysis(analysis, { mode: "keys", density: 0.5 });
  assert.ok(keys.notes.every(n => n[1] >= 60 && n[1] <= 83));
  const sparse = L.chartFromAnalysis(analysis, { mode: "pads", density: 0.1 });
  assert.ok(sparse.notes.length <= pads.notes.length, "menos densidad = menos notas");
});

test("v3 tap recording: golpes grabados -> chart cuantizado", () => {
  const chart = L.chartFromTapEvents([
    { time: 0.01, value: 12 }, { time: 0.51, value: 13 },
    { time: 0.99, value: 12 }, { time: 1.02, value: 12 }, // duplicado en el mismo slot
    { time: 1.49, value: 14 }
  ], { bpm: 120, mode: "pads" });
  assert.deepEqual(chart.notes, [[0, 12], [1, 13], [2, 12], [3, 14]]);
  const keys = L.chartFromTapEvents([{ time: 0, value: 48 }], { bpm: 100, mode: "keys" });
  assert.equal(keys.notes[0][1], 60, "pliega a la octava jugable");
});


test("v3 notas largas Keys: duración derivada, real MIDI y tap con hold", () => {
  const derived = L.deriveDurations([[0,60],[0.5,62],[1,64],[3,65],[4,67]]);
  assert.equal(derived[0], 0.425);
  assert.equal(derived[2], 1.75, "hueco de 2 pulsos = nota larga");
  assert.equal(derived[4], 1.75, "última nota larga de cierre");
  const lesson = L.LESSON_BY_ID["keys-6"];
  assert.ok(lesson.notes.every(n => n[2] > 0), "todas las notas Keys traen duración");
  assert.ok(lesson.notes.some(n => n[2] >= 1.5), "hay notas largas reales en pasos avanzados");
  const parsed = L.parseMidiFile(buildMidiFixture());
  const chart = L.midiChartFromTrack(parsed, 1, {mode:"keys", density:0.8});
  assert.equal(chart.notes[0][2], 1, "duración real del MIDI (negra = 1 pulso)");
  assert.equal(chart.notes[3][2], 2, "acorde final de blanca = 2 pulsos");
  const tap = L.chartFromTapEvents(
    [{time:0,value:60,durationSec:1.5},{time:2,value:64}],
    {bpm:120, mode:"keys"});
  assert.equal(tap.notes[0][2], 3, "hold grabado de 1,5 s a 120 BPM = 3 pulsos");
});


test("v3 nada se mueve hasta t=0: posición visual congelada", () => {
  assert.equal(L.frozenPos(-4), 0);
  assert.equal(L.frozenPos(-0.001), 0);
  assert.equal(L.frozenPos(0), 0);
  assert.equal(L.frozenPos(0.5), 0.5);
  // Keys: la nota está quieta en su sitio inicial durante la cuenta atrás
  const yAntes = L.keysNoteBottomY(1, -3, 400, 2);
  const yJustoAntes = L.keysNoteBottomY(1, -0.001, 400, 2);
  const yEnCero = L.keysNoteBottomY(1, 0, 400, 2);
  assert.equal(yAntes, yJustoAntes);
  assert.equal(yAntes, yEnCero);
  assert.ok(L.keysNoteBottomY(1, 0.5, 400, 2) > yEnCero, "desde t=0 sí cae");
  // Pads: la nota no se acerca al playhead hasta t=0
  const xAntes = L.padsNoteX(2, -2, 300, 80, 0.5);
  assert.equal(xAntes, L.padsNoteX(2, 0, 300, 80, 0.5));
  assert.ok(L.padsNoteX(2, 0.5, 300, 80, 0.5) < xAntes, "desde t=0 sí avanza");
});

test("v3 música integrada: patrones por género y hueco en Pads", () => {
  for (const genre of L.GENRES) {
    const keys = L.backingEventsForBar(genre, "keys", 0);
    const pads = L.backingEventsForBar(genre, "pads", 0);
    assert.ok(keys.length >= 6, genre + " con backing");
    assert.ok(keys.every(e => e.step >= 0 && e.step <= 15), genre + " pasos en el compás");
    assert.ok(keys.some(e => e.type === "chord" && e.step === 0), genre + " acorde al inicio");
    assert.ok(keys.some(e => e.type === "bass"), genre + " con bajo");
    assert.ok(!pads.some(e => ["kick","snare","clap"].includes(e.type)),
      genre + " en Pads deja hueco a tus golpes");
    assert.ok(pads.some(e => e.type === "bass") && pads.some(e => e.type === "chord"));
  }
  const house = L.backingEventsForBar("House", "keys", 0);
  assert.deepEqual(house.filter(e => e.type === "kick").map(e => e.step), [0, 4, 8, 12]);
  // La progresión cambia por compás (raíz distinta en el compás 3 de Pop)
  const bar0 = L.backingEventsForBar("Pop", "keys", 0).find(e => e.type === "bass").midi;
  const bar2 = L.backingEventsForBar("Pop", "keys", 2).find(e => e.type === "bass").midi;
  assert.notEqual(bar0, bar2);
});

test("v3 paso siguiente: lección nueva Paso 1, avanza con estrellas, tope Paso 4", () => {
  assert.equal(L.nextStepForStars([0,0,0,0]), 1);
  assert.equal(L.nextStepForStars([]), 1);
  assert.equal(L.nextStepForStars([2,0,0,0]), 2);
  assert.equal(L.nextStepForStars([3,1,0,0]), 3);
  assert.equal(L.nextStepForStars([1,1,1,0]), 4);
  assert.equal(L.nextStepForStars([3,3,3,3]), 4);
  assert.equal(L.nextStepForStars([0,3,3,3]), 1);
});

test("regresión: progreso corrupto o de versión anterior no tumba la web", () => {
  const defaults = {xp:0, lessons:{}, padMap:{}, volume:80, mode:"keys", lessonId:"keys-1",
    playMode:"tocar", stepByLesson:{}, practiceBpm:{}, autoBpm:false,
    loop:{enabled:false,start:1,end:2}, waitMode:false, metroSound:"click", metroSubdiv:1,
    dailyGoalMin:5, days:{}, trophies:{}, theme:"ritmia", latencyOffsets:{}, deviceMaps:{},
    foldKeys:true, musicOn:true, musicVolume:55,
    stats:{plays:0,perfectNotes:0,maxCombo:0,bestAccuracy:0}};
  for (const bad of [null, "x", 42, [1,2],
      {xp:"x", lessons:null, days:null, stats:null, loop:null},
      {lessons:{"keys-1":null, "keys-2":"hola"}, days:{"2026-12-30":"mucho"}},
      {dailyGoalMin:0, xp:-500, volume:9999, metroSubdiv:99, metroSound:"xxx"}]) {
    const out = L.normalizeProgress(bad, defaults);
    assert.ok(isFinite(out.xp) && out.xp >= 0);
    assert.ok(out.dailyGoalMin >= 1 && out.dailyGoalMin <= 120);
    assert.ok(out.volume >= 0 && out.volume <= 100);
    assert.equal(typeof out.lessons, "object");
    assert.equal(L.streak(out.days, out.dailyGoalMin, "2026-12-30") >= 0, true);
  }
  // v1 legacy: estrellas sin pasos se conservan
  const legacy = L.normalizeProgress(
    {xp:120, lessons:{"keys-1":{stars:2,best:900}}, mode:"pads", lessonId:"pads-3"}, defaults);
  assert.equal(legacy.xp, 120);
  assert.equal(L.lessonStars(legacy.lessons["keys-1"]), 2);
  assert.equal(legacy.mode, "pads");
  // objetivo 0 no cuelga la racha
  assert.equal(L.streak({}, 0, "2026-12-30"), 0);
  assert.equal(L.goalMet({"2026-12-30": 99999}, "2026-12-30", 0), true);
});

test("regresión: spam de golpes erróneos y nota larga soltada bajan la precisión", () => {
  const notes = Array.from({length: 8}, (_, i) =>
    ({beat: i, value: 60, result: "perfect", deltaMs: 0}));
  assert.equal(L.buildReview(notes).accuracy, 100);
  const spam = L.buildReview(notes, {wrongPresses: 8 * 23});
  assert.equal(spam.accuracy, 0, "tocar todo a la vez no da 3 estrellas");
  const oneWrong = L.buildReview(notes, {wrongPresses: 1});
  assert.ok(oneWrong.accuracy < 100 && oneWrong.accuracy > 95);
  const hold = L.buildReview([{beat:0, value:60, result:"perfect", deltaMs:0, holdBroken:true}]);
  assert.equal(hold.accuracy, 60, "soltar la larga pierde el 40 % de mantener");
});

test("regresión: curso no se completa con el paso 1; Auto BPM no baja de golpe", () => {
  const course = {id:"c", lessonIds:["a","b"]};
  const progress = {a:{stars:3, steps:{1:{stars:3}}}, b:{stars:0, steps:{}}};
  assert.equal(L.lessonStars(progress.a), 0, "sin paso 4 no hay estrellas de lección");
  assert.equal(L.courseProgress(course, progress).done, 0);
  progress.a.steps[4] = {stars:2};
  assert.equal(L.lessonStars(progress.a), 2);
  assert.equal(L.courseProgress(course, progress).done, 1);
  assert.equal(L.nextAutoBpm(110, 100, 100, true), 110);
});

test("regresión: tap con tiempos inválidos y audio cortísimo no rompen", () => {
  const chart = L.chartFromTapEvents(
    [{time:-2,value:12},{time:NaN,value:13},{time:0,value:12},null],
    {bpm:120, mode:"pads"});
  assert.deepEqual(chart.notes, [[0,12]]);
  const tiny = L.analyzeAudio(new Float32Array(100), 44100);
  assert.deepEqual(tiny.onsets, []);
});

test("canción por lección: semilla única, determinista y distinta en las 48", () => {
  const seeds = L.ALL_LESSONS.map(l => L.lessonSeed(l.id));
  assert.equal(new Set(seeds).size, 48, "hash FNV-1a único entre ids reales");
  const signatures = new Set();
  for (const lesson of L.ALL_LESSONS) {
    const song = L.lessonSong(lesson.id, lesson.genre, lesson.mode);
    // Determinista: misma lección, misma canción y mismos eventos
    assert.deepEqual(L.lessonSong(lesson.id, lesson.genre, lesson.mode), song);
    const bars = [];
    for (let bar = 0; bar < song.bars; bar++)
      bars.push(L.backingEventsForBar(lesson.genre, lesson.mode, bar, lesson.id, 4));
    assert.deepEqual(
      L.backingEventsForBar(lesson.genre, lesson.mode, 0, lesson.id, 4), bars[0]);
    signatures.add(JSON.stringify(bars));
    // Hay melodía propia y bajo sobre la progresión, no solo batería
    const flat = bars.flat();
    assert.ok(flat.some(e => e.type === "melody"), lesson.id + " con melodía");
    assert.ok(flat.some(e => e.type === "bass"), lesson.id + " con bajo");
    assert.ok(flat.some(e => e.type === "chord"), lesson.id + " con acordes");
  }
  assert.equal(signatures.size, 48, "ninguna canción se repite entre lecciones");
});

test("canción por lección: offsets en el compás y hueco en Pads", () => {
  for (const lesson of L.ALL_LESSONS) {
    for (let step = 1; step <= 4; step++) {
      for (let bar = 0; bar < 8; bar++) {
        const events = L.backingEventsForBar(lesson.genre, lesson.mode, bar, lesson.id, step);
        for (const e of events) {
          assert.ok(Number.isInteger(e.step) && e.step >= 0 && e.step <= 15,
            lesson.id + " offset dentro del compás");
          if (e.midi != null)
            assert.ok(e.midi >= 30 && e.midi <= 84, lesson.id + " midi saneado");
        }
        if (lesson.mode === "pads")
          assert.ok(!events.some(e => ["kick", "snare", "clap"].includes(e.type)),
            lesson.id + " en Pads deja hueco a tus golpes (paso " + step + ")");
      }
    }
  }
});

test("canción por lección: paso 1 simple, paso 4 arreglo completo", () => {
  for (const lesson of L.ALL_LESSONS) {
    const counts = [1, 2, 3, 4].map(step =>
      [0, 1, 2, 3].reduce((acc, bar) =>
        acc + L.backingEventsForBar(lesson.genre, lesson.mode, bar, lesson.id, step).length, 0));
    assert.ok(counts[0] < counts[3],
      lesson.id + " paso 1 (" + counts[0] + ") con menos eventos que paso 4 (" + counts[3] + ")");
    assert.ok(counts[0] < counts[1] && counts[1] <= counts[2] && counts[2] < counts[3],
      lesson.id + " el arreglo crece paso a paso: " + counts.join("/"));
    // El arpegio y los adornos solo entran en el arreglo completo
    const step1 = [0, 1, 2, 3].flatMap(bar =>
      L.backingEventsForBar(lesson.genre, lesson.mode, bar, lesson.id, 1));
    assert.ok(!step1.some(e => e.type === "arp"), lesson.id + " sin arpegio en paso 1");
  }
});

test("motivos de dominio público donde encajan y resto original", () => {
  const used = {};
  for (const lesson of L.ALL_LESSONS) {
    const song = L.lessonSong(lesson.id, lesson.genre, lesson.mode);
    used[song.motif || "original"] = (used[song.motif || "original"] || 0) + 1;
  }
  for (const motif of L.PUBLIC_DOMAIN_MOTIFS)
    assert.ok(used[motif.name] >= 1, "se usa " + motif.name);
  assert.ok(used["original"] >= 20, "la mayoría lleva melodía original generada");
});

test("subida de canciones: selector, accept con .m4a y errores en español", () => {
  const { readFileSync } = requireFs();
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  // Los tres selectores de archivo existen, visibles (sin hidden) y con accept
  for (const id of ["midiFileInput", "audioFileInput", "linkMidiInput"]) {
    const tag = html.match(new RegExp('<input type="file" id="' + id + '"[^>]*>'));
    assert.ok(tag, id + " existe");
    assert.ok(!/hidden/.test(tag[0]), id + " visible: el selector abre al tocarlo");
    if (id !== "audioFileInput")
      assert.match(tag[0], /accept="[^"]*\.midi?/, id + " acepta MIDI");
  }
  const audioTag = html.match(/<input type="file" id="audioFileInput"[^>]*>/)[0];
  assert.match(audioTag, /\.m4a/, "audio acepta .m4a explícito");
  assert.match(audioTag, /audio\/\*/, "audio acepta audio/*");
  // Guardar y jugar cableados, errores en español (nada de mensajes del navegador)
  for (const id of ["midiSaveBtn", "midiPlayBtn", "audioSaveBtn", "audioPlayBtn",
                    "linkLoadBtn", "linkSaveBtn"])
    assert.ok(html.includes('$("' + id + '").addEventListener'), id + " con handler");
  assert.match(html, /ese formato no se pudo decodificar en este navegador/);
  assert.match(html, /Ese archivo está vacío/);
  assert.match(html, /Ese link no parece de Spotify ni de YouTube/);
  // Links: variantes reales que pega la gente
  assert.equal(L.parseMediaLink("https://open.spotify.com/intl-es/track/4uLU6hMCjMI75M1A2tKUQC?si=abc").platform, "spotify");
  assert.equal(L.parseMediaLink("https://youtu.be/dQw4w9WgXcQ?t=3").platform, "youtube");
  assert.equal(L.parseMediaLink("https://www.youtube.com/shorts/dQw4w9WgXcQ").platform, "youtube");
  assert.equal(L.parseMediaLink("https://ejemplo.com/cancion"), null);
  assert.equal(L.parseMediaLink(""), null);
});


/* ===== Reproductor / resultados / inicio (nivel de referencia) ===== */
test("carriles Pads: uno por sonido, Kick y Kick 2 comparten carril", () => {
  const lanes = L.padLanesFor([12, 8, 13, 9, 14, 15, 2, 4, 5]);
  assert.deepEqual(lanes.map(l => l.sound),
    ["hat", "clap", "snare", "tom", "kick"]);
  assert.deepEqual(lanes.find(l => l.sound === "kick").pads, [8, 12]);
  assert.deepEqual(lanes.find(l => l.sound === "snare").pads, [9, 13]);
  assert.deepEqual(lanes.find(l => l.sound === "tom").pads, [2, 4, 5]);
  assert.equal(L.laneIndexForPad(lanes, 8), L.laneIndexForPad(lanes, 12));
  assert.notEqual(L.laneIndexForPad(lanes, 12), L.laneIndexForPad(lanes, 13));
  // Toda lección Pads: carriles <= sonidos distintos, nunca uno por pad repetido
  for (const lesson of L.PADS_LESSONS) {
    const values = [...new Set(lesson.notes.map(n => n[1]))];
    const ls = L.padLanesFor(values);
    const sounds = new Set(values.map(v => L.PAD_SOUND_BY_INDEX[v]));
    assert.equal(ls.length, sounds.size, lesson.id);
    assert.equal(ls.flatMap(l => l.pads).sort((a, b) => a - b).join(),
      values.sort((a, b) => a - b).join(), lesson.id + " cubre sus pads");
  }
  assert.ok(L.padLanesFor([]).length >= 4, "sin notas hay carriles base");
  assert.ok(L.padLanesFor([99, -1, "x"]).length >= 4, "valores raros no rompen");
});

test("minimapa: puntos por estado y ventana de progreso acotada", () => {
  const dots = L.minimapDots([
    { beat: 0, judged: true, result: "perfect" },
    { beat: 4, judged: true, result: "early" },
    { beat: 8, judged: true, result: "miss" },
    { beat: 16, judged: false, result: null },
    { beat: 99, judged: true, result: "preview" }
  ], 16);
  assert.deepEqual(dots.map(d => d.state),
    ["perfect", "early", "miss", "pending", "pending"]);
  assert.equal(dots[0].x, 0); assert.equal(dots[2].x, 0.5);
  assert.equal(dots[4].x, 1, "x acotada a 1");
  const w0 = L.minimapWindow(0, 16, 8);
  assert.equal(w0.start, 0); assert.equal(w0.end, 0.5);
  const wMid = L.minimapWindow(8, 16, 8);
  assert.ok(wMid.start > 0 && wMid.end <= 1 && wMid.end > wMid.start);
  const wEnd = L.minimapWindow(16, 16, 8);
  assert.equal(wEnd.end, 1);
  assert.deepEqual(L.minimapWindow(0, 4, 8), { start: 0, end: 1 },
    "lección más corta que la ventana: todo visible");
});

test("aviso de mitad: salta una sola vez por pasada y se rearma al reiniciar", () => {
  const t = L.createHalfwayTracker(16);
  assert.equal(t.update(0), false);
  assert.equal(t.update(7.9), false);
  assert.equal(t.update(8), true, "en la mitad salta");
  assert.equal(t.update(8.1), false, "no se repite");
  assert.equal(t.update(16), false);
  t.reset(16);
  assert.equal(t.update(9), true, "tras reiniciar vuelve a poder saltar");
  const empty = L.createHalfwayTracker(0);
  assert.equal(empty.update(10), false, "sin duración no salta");
});

test("insignias de resultados: solo con métricas reales que las sostienen", () => {
  const great = L.resultBadges({ accuracy: 96, total: 20, perfect: 17,
    early: 1, late: 2, miss: 0, maxCombo: 20 });
  assert.deepEqual(great.map(b => b.id), ["preciso", "constante", "combo", "ritmo"]);
  assert.ok(great.every(b => b.earned), "pasada excelente: las 4");
  const poor = L.resultBadges({ accuracy: 40, total: 20, perfect: 3,
    early: 9, late: 1, miss: 7, maxCombo: 3 });
  assert.ok(poor.every(b => !b.earned), "pasada floja: ninguna regalada");
  const noMissShort = L.resultBadges({ accuracy: 80, total: 4, perfect: 2,
    early: 1, late: 1, miss: 0, maxCombo: 4 });
  assert.equal(noMissShort.find(b => b.id === "constante").earned, false,
    "Constante pide una pasada con sustancia (>=8 notas)");
  assert.match(great[0].detail, /85 % a tiempo/);
  const bd = L.resultsBreakdown({ perfect: 10, early: 5, late: 3, miss: 2 });
  assert.equal(bd.total, 20);
  assert.deepEqual(bd.rows.map(r => r.pct), [50, 25, 15, 10]);
  assert.equal(L.starsForAccuracy(90), 3);
  assert.equal(L.starsForAccuracy(70), 2);
  assert.equal(L.starsForAccuracy(45), 1);
  assert.equal(L.starsForAccuracy(44), 0);
});

test("onboarding: primera vez sí, perfil existente nunca bloqueado", () => {
  assert.equal(L.shouldShowOnboarding({ xp: 0, lessons: {}, days: {} }), true);
  assert.equal(L.shouldShowOnboarding(null), true);
  assert.equal(L.shouldShowOnboarding({ xp: 120, lessons: {}, days: {} }), false,
    "con XP no se enseña");
  assert.equal(L.shouldShowOnboarding(
    { xp: 0, lessons: { "keys-1": { plays: 2 } }, days: {} }), false,
    "con lecciones jugadas no se enseña");
  assert.equal(L.shouldShowOnboarding(
    { xp: 0, lessons: {}, days: { "2026-12-30": 300 } }), false,
    "con días de práctica no se enseña");
  assert.equal(L.shouldShowOnboarding({ xp: 0, lessons: {}, days: {},
    onboarding: { done: true, skipped: true } }), false, "saltado = no vuelve");
  const norm = L.normalizeOnboarding({ done: true, level: "pro", instrument: "pads",
    genres: ["House", "Inventado", "Funk"] });
  assert.equal(norm.level, "", "nivel inválido se descarta");
  assert.deepEqual(norm.genres, ["House", "Funk"]);
  const rec = L.onboardingRecommendation(
    { level: "principiante", instrument: "pads", genres: ["House"] }, L.ALL_LESSONS);
  const lesson = L.LESSON_BY_ID[rec];
  assert.equal(lesson.mode, "pads");
  assert.ok(lesson.diff <= 3, "principiante no cae en nivel 5: " + rec);
  // El progreso guardado conserva el onboarding (y uno corrupto no rompe)
  const kept = L.normalizeProgress(
    { onboarding: { done: true, level: "algo", instrument: "keys", genres: ["Pop"] } },
    { xp: 0, lessons: {}, days: {} });
  assert.equal(kept.onboarding.done, true);
  assert.equal(kept.onboarding.level, "algo");
  assert.deepEqual(L.normalizeProgress({ onboarding: "basura" }, {}).onboarding.genres, []);
});

test("inicio: sesión de hoy de 3 tarjetas y reto semanal con datos reales", () => {
  const prog = { "keys-1": { plays: 3, stars: 0, steps: { 4: { stars: 0 } } } };
  const session = L.todaySession(L.ALL_LESSONS, prog,
    { instrument: "pads", genres: ["House"] });
  assert.equal(session.length, 3);
  assert.equal(new Set(session.map(s => s.lessonId)).size, 3, "sin repetir");
  assert.equal(session[0].lessonId, "keys-1", "seguir donde ibas primero");
  assert.equal(L.LESSON_BY_ID[session[2].lessonId].diff >= 4, true, "reto de nivel alto");
  const fresh = L.todaySession(L.ALL_LESSONS, {}, {});
  assert.equal(fresh.length, 3);
  assert.equal(new Set(fresh.map(s => s.lessonId)).size, 3);
  const week = L.weeklyChallenge(
    { "2026-12-28": 600, "2026-12-29": 600 }, 5, "2026-12-31");
  assert.equal(week.metDays, 2);
  assert.equal(week.achieved, false);
  assert.equal(week.pct, 67);
  const done = L.weeklyChallenge(
    { "2026-12-28": 600, "2026-12-29": 600, "2026-12-30": 600 }, 5, "2026-12-31");
  assert.equal(done.achieved, true);
  assert.equal(done.pct, 100);
});

test("curso: ruta de nodos serpenteante con estado y desglose de estrellas", () => {
  const course = L.COURSES[0];
  const prog = {};
  prog[course.lessonIds[0]] = { plays: 2, steps: { 4: { stars: 3 } } };
  prog[course.lessonIds[1]] = { plays: 1, steps: {} };
  const path = L.coursePath(course, prog);
  assert.equal(path.length, course.lessonIds.length);
  assert.equal(path[0].state, "done");
  assert.equal(path[0].stars, 3);
  assert.equal(path[1].state, "next", "la siguiente recomendada es el nodo activo");
  assert.ok(path.slice(2).every(n => n.state === "pending"));
  assert.deepEqual(path.slice(0, 4).map(n => n.side),
    ["left", "right", "left", "right"], "serpiente alterna lados");
  const bd = L.starBreakdown(L.ALL_LESSONS, prog);
  assert.equal(bd.rows.find(r => r.stars === 3).lessons, 1);
  assert.equal(bd.totalStars, 3);
  assert.equal(bd.maxStars, 144);
  assert.equal(bd.rows.reduce((s, r) => s + r.lessons, 0), 48);
  assert.ok(L.lessonDurationSec(L.LESSON_BY_ID["keys-1"]) > 0);
});

test("reproductor web: inmersivo, minimapa, mitad, insignias y onboarding en el HTML", () => {
  const { readFileSync } = requireFs();
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  for (const id of ["immersiveExitBtn", "halfwayNotice", "onboardingModal",
                    "todaySession", "weeklyChallenge", "resultsBadges",
                    "resultsBreakdown", "streakReward", "starBreakdown"])
    assert.ok(html.includes('id="' + id + '"'), id + " existe");
  assert.match(html, /drawMinimap/, "minimapa dibujado en el canvas");
  assert.match(html, /createHalfwayTracker/, "mitad una vez cableada");
  assert.match(html, /resultBadges\(/, "insignias desde métricas");
  assert.match(html, /shouldShowOnboarding/, "onboarding solo primera vez");
  assert.match(html, /padLanesFor/, "carriles por sonido en el reproductor");
  assert.match(html, /course-path/, "ruta de nodos del curso");
});

console.log("\n" + passed + " tests OK");
