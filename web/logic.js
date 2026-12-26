/* Ritmia — lógica pura compartida por la web y los tests de Node.
   Sin DOM, sin audio, sin localStorage: solo datos -> datos. */
(function (global) {
  "use strict";
  var PERFECT_MS = 50, HIT_MS = 200;

  function classifyTiming(deltaMs) {
    if (deltaMs === null || deltaMs === undefined || !isFinite(deltaMs)) return "miss";
    var a = Math.abs(deltaMs);
    if (a > HIT_MS) return "miss";
    if (a <= PERFECT_MS) return "perfect";
    return deltaMs < 0 ? "early" : "late";
  }
  function pointsFor(deltaMs) {
    var kind = classifyTiming(deltaMs);
    if (kind === "perfect") return 300;
    if (kind === "miss") return 0;
    return Math.max(120, 300 - Math.round(Math.abs(deltaMs)));
  }

  /* Revisión nota a nota agrupada por compases (4 pulsos por compás).
     notes: [{beat, value, result, deltaMs}] result puede venir ya juzgado. */
  function buildReview(notes) {
    var bars = {}, counts = { perfect: 0, early: 0, late: 0, miss: 0 };
    var earned = 0;
    notes.forEach(function (n) {
      var result = n.result && n.result !== "preview" ? n.result : classifyTiming(n.deltaMs);
      if (!counts.hasOwnProperty(result)) result = "miss";
      counts[result]++;
      var pts = result === "miss" ? 0 : pointsFor(n.deltaMs || 0);
      earned += pts;
      var bar = Math.floor(n.beat / 4) + 1;
      if (!bars[bar]) bars[bar] = { bar: bar, notes: [], earned: 0, counts: { perfect: 0, early: 0, late: 0, miss: 0 } };
      bars[bar].notes.push({ beat: n.beat, value: n.value, result: result, deltaMs: (n.deltaMs == null ? null : Math.round(n.deltaMs)), points: pts });
      bars[bar].earned += pts;
      bars[bar].counts[result]++;
    });
    var barList = Object.keys(bars).map(function (k) { return bars[k]; })
      .sort(function (a, b) { return a.bar - b.bar; });
    barList.forEach(function (b) {
      b.accuracy = b.notes.length ? b.earned / (b.notes.length * 300) * 100 : 0;
      b.inconsistent = b.counts.miss > 0 || b.accuracy < 75;
    });
    var total = notes.length;
    var worst = null;
    barList.forEach(function (b) { if (!worst || b.accuracy < worst.accuracy) worst = b; });
    return {
      bars: barList, counts: counts, total: total, earned: earned,
      accuracy: total ? earned / (total * 300) * 100 : 0,
      worstBar: worst ? worst.bar : null,
      inconsistentBars: barList.filter(function (b) { return b.inconsistent; }).map(function (b) { return b.bar; })
    };
  }
  function adviceFor(review) {
    var c = review.counts;
    if (!review.total) return "Toca la lección entera para recibir un consejo con datos.";
    if (review.accuracy >= 95) return "Casi perfecto. Sube de paso, de lección o de curso: esto ya lo tienes.";
    if (c.miss >= Math.max(3, review.total * 0.25))
      return "Se te escapan notas" + (review.worstBar ? ", sobre todo en el compás " + review.worstBar : "") +
        ". Practica esa sección en bucle y con Wait Mode hasta que salga sin pensar.";
    if (c.early > c.late + 2)
      return "Tiendes a adelantarte (" + c.early + " adelantadas frente a " + c.late +
        " tardes). Escucha el metrónomo y espera a que la nota toque la línea antes de golpear.";
    if (c.late > c.early + 2)
      return "Tiendes a llegar tarde (" + c.late + " tardes frente a " + c.early +
        " adelantadas). Anticipa el gesto: prepara el dedo sobre la tecla o el pad antes de que llegue la nota.";
    if (review.inconsistentBars.length)
      return "El ritmo general está bien, pero el compás " + review.inconsistentBars[0] +
        " es inconsistente. Ponlo en bucle en Práctica unas cuantas vueltas.";
    return "Buen equilibrio. Baja un poco el BPM en Práctica para convertir las notas naranjas y moradas en verdes.";
  }

  /* Auto BPM: +10 solo si la pasada fue buena (>=80 %), nunca pasa del objetivo. */
  function nextAutoBpm(current, target, accuracyPct, enabled) {
    if (!enabled) return current;
    if (current >= target) return target;
    if (accuracyPct < 80) return current;
    return Math.min(target, current + 10);
  }

  /* Loop por compases (1-indexados, fin incluido). Devuelve notas con beat
     relativo al inicio del loop y el beat original para la revisión. */
  function clampLoop(startBar, endBar, totalBars) {
    var s = Math.max(1, Math.min(totalBars, Math.round(startBar) || 1));
    var e = Math.max(s, Math.min(totalBars, Math.round(endBar) || s));
    return { startBar: s, endBar: e, startBeat: (s - 1) * 4, endBeat: e * 4, beats: (e - s + 1) * 4 };
  }
  function loopNotes(notes, startBar, endBar, totalBars) {
    var loop = clampLoop(startBar, endBar, totalBars);
    return {
      loop: loop,
      notes: notes.filter(function (n) { return n[0] >= loop.startBeat && n[0] < loop.endBeat; })
        .map(function (n) { return { beat: n[0] - loop.startBeat, originalBeat: n[0], value: n[1] }; })
    };
  }

  /* Wait Mode: la música espera en cada grupo de notas simultáneas hasta
     que tocas todas las correctas. Sin presión de tempo. */
  function createWaitMode(notes) {
    var groups = [];
    notes.slice().sort(function (a, b) { return a.time - b.time; }).forEach(function (n) {
      var last = groups[groups.length - 1];
      if (last && Math.abs(last.time - n.time) < 0.001) last.values.push(n.value);
      else groups.push({ time: n.time, values: [n.value] });
    });
    var index = 0, waiting = false, remaining = [];
    return {
      groups: groups,
      get waiting() { return waiting; },
      get done() { return index >= groups.length; },
      get waitingFor() { return remaining.slice(); },
      get groupIndex() { return index; },
      /* Avanza el reloj: si la posición alcanza el siguiente grupo, espera. */
      update: function (pos) {
        if (waiting || index >= groups.length) return waiting;
        if (pos >= groups[index].time) {
          waiting = true;
          remaining = groups[index].values.slice();
        }
        return waiting;
      },
      /* Devuelve {accepted, groupDone, done}. Una nota equivocada no avanza. */
      press: function (value) {
        if (!waiting) return { accepted: false, groupDone: false, done: index >= groups.length };
        var at = remaining.indexOf(value);
        if (at === -1) return { accepted: false, groupDone: false, done: false };
        remaining.splice(at, 1);
        if (remaining.length === 0) {
          waiting = false; index++;
          return { accepted: true, groupDone: true, done: index >= groups.length };
        }
        return { accepted: true, groupDone: false, done: false };
      },
      nextTime: function () { return index < groups.length ? groups[index].time : null; }
    };
  }

  /* Pasos progresivos de una lección: 1 simple -> 4 arreglo completo.
     notes: [[beat, value], ...] */
  function stepNotes(notes, step) {
    var sorted = notes.slice().sort(function (a, b) { return a[0] - b[0]; });
    if (step >= 4) return sorted;
    if (step === 1) {
      var simple = sorted.filter(function (n) { return n[0] < 8 && Number.isInteger(n[0]); });
      var seen = {};
      simple = simple.filter(function (n) {
        if (seen[n[0]]) return false; seen[n[0]] = true; return true;
      });
      return simple.length >= 3 ? simple : sorted.slice(0, Math.max(3, Math.ceil(sorted.length / 3)));
    }
    if (step === 2) {
      var seen2 = {};
      return sorted.filter(function (n) {
        if (Math.abs(n[0] * 2 - Math.round(n[0] * 2)) > 0.001) return false;
        if (seen2[n[0]]) return false; seen2[n[0]] = true; return true;
      });
    }
    /* Paso 3: todo menos las subdivisiones más rápidas que corchea. */
    return sorted.filter(function (n) {
      return Math.abs(n[0] * 2 - Math.round(n[0] * 2)) < 0.001 || Number.isInteger(n[0]);
    });
  }
  var STEP_NAMES = ["", "Frase simple", "Ritmo base", "Casi completo", "Arreglo completo"];

  /* Objetivo diario, racha y semana. days: {"2026-12-26": segundos} */
  function dateKey(d) {
    var m = String(d.getMonth() + 1).padStart(2, "0");
    var day = String(d.getDate()).padStart(2, "0");
    return d.getFullYear() + "-" + m + "-" + day;
  }
  function addPracticeTime(days, date, seconds) {
    var out = Object.assign({}, days);
    var k = typeof date === "string" ? date : dateKey(date);
    out[k] = (out[k] || 0) + Math.max(0, seconds);
    return out;
  }
  function goalMet(days, key, goalMin) { return (days[key] || 0) >= goalMin * 60; }
  function shiftKey(key, deltaDays) {
    var p = key.split("-").map(Number);
    var d = new Date(p[0], p[1] - 1, p[2] + deltaDays);
    return dateKey(d);
  }
  function streak(days, goalMin, todayKey) {
    var count = 0, cursor = todayKey;
    if (!goalMet(days, cursor, goalMin)) cursor = shiftKey(cursor, -1);
    while (goalMet(days, cursor, goalMin)) { count++; cursor = shiftKey(cursor, -1); }
    return count;
  }
  function weekStatus(days, goalMin, todayKey) {
    var p = todayKey.split("-").map(Number);
    var d = new Date(p[0], p[1] - 1, p[2]);
    var mondayOffset = (d.getDay() + 6) % 7;
    var monday = shiftKey(todayKey, -mondayOffset);
    var list = [], met = 0;
    for (var i = 0; i < 7; i++) {
      var k = shiftKey(monday, i);
      var ok = goalMet(days, k, goalMin);
      if (ok) met++;
      list.push({ key: k, minutes: Math.round((days[k] || 0) / 60 * 10) / 10, met: ok, isToday: k === todayKey });
    }
    return { days: list, metDays: met, needed: 3, achieved: met >= 3 };
  }
  function calendarMonth(year, month, days, goalMin, todayKey) {
    var first = new Date(year, month, 1);
    var startOffset = (first.getDay() + 6) % 7; /* lunes primero */
    var total = new Date(year, month + 1, 0).getDate();
    var cells = [];
    for (var i = 0; i < startOffset; i++) cells.push(null);
    for (var day = 1; day <= total; day++) {
      var k = dateKey(new Date(year, month, day));
      cells.push({ day: day, key: k, minutes: Math.round((days[k] || 0) / 60 * 10) / 10,
                   met: goalMet(days, k, goalMin), isToday: k === todayKey });
    }
    return cells;
  }

  /* Cursos: progreso derivado del progreso de lecciones (también sueltas). */
  function lessonDone(lessonProgress) {
    return !!(lessonProgress && (lessonProgress.stars || 0) >= 1);
  }
  function courseProgress(course, lessonsProgress) {
    var done = 0, stars = 0;
    course.lessonIds.forEach(function (id) {
      var lp = lessonsProgress[id] || {};
      if (lessonDone(lp)) done++;
      stars += lp.stars || 0;
    });
    return {
      done: done, total: course.lessonIds.length,
      pct: course.lessonIds.length ? Math.round(done / course.lessonIds.length * 100) : 0,
      stars: stars, maxStars: course.lessonIds.length * 3,
      complete: done === course.lessonIds.length && done > 0
    };
  }
  function nextRecommendedLesson(course, lessonsProgress) {
    for (var i = 0; i < course.lessonIds.length; i++) {
      if (!lessonDone(lessonsProgress[course.lessonIds[i]])) return course.lessonIds[i];
    }
    return null;
  }
  /* Duración estimada: 3 pasadas por lección (escuchar, practicar, tocar). */
  function estimatedCourseMinutes(course, lessonsById) {
    var seconds = 0;
    course.lessonIds.forEach(function (id) {
      var l = lessonsById[id];
      if (l) seconds += (l.totalBeats * 60 / l.bpm) * 3;
    });
    return Math.max(1, Math.round(seconds / 60));
  }

  /* Biblioteca filtrable por género / modo / dificultad. */
  function filterLessons(lessons, filters) {
    filters = filters || {};
    return lessons.filter(function (l) {
      if (filters.genre && filters.genre !== "all" && l.genre !== filters.genre) return false;
      if (filters.mode && filters.mode !== "all" && l.mode !== filters.mode) return false;
      if (filters.difficulty && filters.difficulty !== "all" && l.diff !== Number(filters.difficulty)) return false;
      return true;
    });
  }

  /* Rango de constancia «Estrella Ritmia»: participación, no habilidad. */
  var RANKS = [
    { name: "Estrella inicial", days: 0, minutes: 0 },
    { name: "Estrella constante", days: 3, minutes: 15 },
    { name: "Estrella brillante", days: 7, minutes: 60 },
    { name: "Estrella legendaria", days: 21, minutes: 300 }
  ];
  function consistencyRank(days) {
    var activeDays = Object.keys(days).filter(function (k) { return days[k] > 0; }).length;
    var minutes = Object.values(days).reduce(function (s, v) { return s + v; }, 0) / 60;
    var current = RANKS[0], next = null;
    RANKS.forEach(function (r, i) {
      if (activeDays >= r.days && minutes >= r.minutes) { current = r; next = RANKS[i + 1] || null; }
    });
    return { name: current.name, activeDays: activeDays, minutes: Math.round(minutes),
             next: next ? { name: next.name, days: next.days, minutes: next.minutes } : null };
  }

  var api = {
    PERFECT_MS: PERFECT_MS, HIT_MS: HIT_MS,
    classifyTiming: classifyTiming, pointsFor: pointsFor,
    buildReview: buildReview, adviceFor: adviceFor,
    nextAutoBpm: nextAutoBpm, clampLoop: clampLoop, loopNotes: loopNotes,
    createWaitMode: createWaitMode,
    stepNotes: stepNotes, STEP_NAMES: STEP_NAMES,
    dateKey: dateKey, addPracticeTime: addPracticeTime, goalMet: goalMet,
    streak: streak, weekStatus: weekStatus, calendarMonth: calendarMonth,
    lessonDone: lessonDone, courseProgress: courseProgress,
    nextRecommendedLesson: nextRecommendedLesson,
    estimatedCourseMinutes: estimatedCourseMinutes,
    filterLessons: filterLessons, consistencyRank: consistencyRank, RANKS: RANKS
  };
  global.RitmiaLogic = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof window !== "undefined" ? window : globalThis);
