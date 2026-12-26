/* Tests de la lógica pura de Ritmia. Ejecutar: node tests.mjs
   No afecta a GitHub Pages: es solo un archivo más en la carpeta web. */
import { createRequire } from "node:module";
import assert from "node:assert/strict";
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

console.log("\n" + passed + " tests OK");
