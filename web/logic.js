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
  var WRONG_PRESS_POINTS = 60;
  function buildReview(notes, opts) {
    var bars = {}, counts = { perfect: 0, early: 0, late: 0, miss: 0 };
    var earned = 0;
    var wrongPresses = Math.max(0, Math.round((opts && opts.wrongPresses) || 0));
    notes.forEach(function (n) {
      var result = n.result && n.result !== "preview" ? n.result : classifyTiming(n.deltaMs);
      if (!counts.hasOwnProperty(result)) result = "miss";
      counts[result]++;
      var pts = result === "miss" ? 0 : pointsFor(n.deltaMs || 0);
      if (n.holdBroken) pts -= Math.round(pts * 0.4); /* soltó la nota larga: pierde el 40 % de mantener */
      if (n.points != null && isFinite(n.points)) pts = Math.max(0, Math.min(300, n.points));
      earned += pts;
      var bar = Math.floor(n.beat / 4) + 1;
      if (!bars[bar]) bars[bar] = { bar: bar, notes: [], earned: 0, counts: { perfect: 0, early: 0, late: 0, miss: 0 } };
      bars[bar].notes.push({ beat: n.beat, value: n.value, result: result, deltaMs: (n.deltaMs == null ? null : Math.round(n.deltaMs)), points: pts, holdBroken: !!n.holdBroken });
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
    earned = Math.max(0, earned - wrongPresses * WRONG_PRESS_POINTS);
    var worst = null;
    barList.forEach(function (b) { if (!worst || b.accuracy < worst.accuracy) worst = b; });
    return {
      bars: barList, counts: counts, total: total, earned: earned,
      accuracy: total ? earned / (total * 300) * 100 : 0,
      wrongPresses: wrongPresses,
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
    if (current >= target) return current;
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
        .map(function (n) { return { beat: n[0] - loop.startBeat, originalBeat: n[0], value: n[1], durBeats: n[2] }; })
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
  function cleanDays(days) {
    var out = {};
    if (!days || typeof days !== "object" || Array.isArray(days)) return out;
    Object.keys(days).forEach(function (k) {
      var v = Number(days[k]);
      if (/^\d{4}-\d{2}-\d{2}$/.test(k) && isFinite(v) && v > 0) out[k] = v;
    });
    return out;
  }
  function addPracticeTime(days, date, seconds) {
    var out = cleanDays(days);
    var k = typeof date === "string" ? date : dateKey(date);
    var secs = Number(seconds);
    out[k] = (out[k] || 0) + (isFinite(secs) ? Math.max(0, secs) : 0);
    return out;
  }
  function goalMet(days, key, goalMin) {
    var goal = Number(goalMin);
    if (!isFinite(goal) || goal <= 0) goal = 5;
    var v = days && Number(days[key]);
    return isFinite(v) && v >= goal * 60;
  }
  function shiftKey(key, deltaDays) {
    var p = key.split("-").map(Number);
    var d = new Date(p[0], p[1] - 1, p[2] + deltaDays);
    return dateKey(d);
  }
  function streak(days, goalMin, todayKey) {
    days = cleanDays(days);
    var count = 0, cursor = todayKey;
    if (!goalMet(days, cursor, goalMin)) cursor = shiftKey(cursor, -1);
    while (goalMet(days, cursor, goalMin)) { count++; cursor = shiftKey(cursor, -1); }
    return count;
  }
  function weekStatus(days, goalMin, todayKey) {
    days = cleanDays(days);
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
    days = cleanDays(days);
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
  function lessonStars(lessonProgress) {
    if (!lessonProgress || typeof lessonProgress !== "object") return 0;
    var steps = lessonProgress.steps;
    var hasSteps = steps && typeof steps === "object" &&
      Object.keys(steps).some(function (k) { return steps[k] && typeof steps[k] === "object"; });
    var raw = hasSteps ? (steps[4] ? steps[4].stars : 0) : lessonProgress.stars;
    var n = Number(raw);
    return isFinite(n) ? Math.max(0, Math.min(3, Math.round(n))) : 0;
  }
  function lessonDone(lessonProgress) {
    return lessonStars(lessonProgress) >= 1;
  }
  function courseProgress(course, lessonsProgress) {
    var done = 0, stars = 0;
    course.lessonIds.forEach(function (id) {
      var lp = lessonsProgress[id] || {};
      if (lessonDone(lp)) done++;
      stars += lessonStars(lp);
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
    }).filter(function (l) {
      return !filters.query || searchLessons([l], filters.query).length === 1;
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
    days = cleanDays(days);
    var activeDays = Object.keys(days).filter(function (k) { return days[k] > 0; }).length;
    var minutes = Object.values(days).reduce(function (s, v) { return s + v; }, 0) / 60;
    var current = RANKS[0], next = null;
    RANKS.forEach(function (r, i) {
      if (activeDays >= r.days && minutes >= r.minutes) { current = r; next = RANKS[i + 1] || null; }
    });
    return { name: current.name, activeDays: activeDays, minutes: Math.round(minutes),
             next: next ? { name: next.name, days: next.days, minutes: next.minutes } : null };
  }

  /* ============ v2: nota, buscador y catálogo completo (24 Keys + 24 Pads) ============ */
  function gradeFor(accuracyPct) {
    var a = isFinite(accuracyPct) ? accuracyPct : 0;
    if (a >= 95) return { grade: "S", label: "Impecable", min: 95 };
    if (a >= 85) return { grade: "A", label: "Muy bien", min: 85 };
    if (a >= 70) return { grade: "B", label: "Bien encaminado", min: 70 };
    return { grade: "C", label: "A practicar", min: 0 };
  }
  function normalizeText(s) {
    return String(s || "").toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "");
  }
  function searchLessons(lessons, query) {
    var q = normalizeText(query).trim();
    if (!q) return lessons.slice();
    return lessons.filter(function (l) {
      var hay = normalizeText(l.title + " " + l.genre + " " +
        (l.mode === "keys" ? "keys piano" : "pads finger drumming") + " nivel " + l.diff);
      return q.split(/\s+/).every(function (w) { return hay.indexOf(w) !== -1; });
    });
  }

  /* --- Construcción de patrones originales --- */
  var NOTE_NAMES_C = ["C","C#","D","D#","E","F","F#","G","G#","A","A#","B"];
  function nameToMidiC(name) {
    var m = /^([A-G]#?)(\d)$/.exec(name);
    return 12 * (parseInt(m[2], 10) + 1) + NOTE_NAMES_C.indexOf(m[1]);
  }
  function lineC(str, step, start) {
    step = step || 1; start = start || 0;
    var out = [];
    str.trim().split(/\s+/).forEach(function (tok, i) {
      if (tok === "-" || tok === ".") return;
      tok.split("+").forEach(function (n) { out.push([start + i * step, nameToMidiC(n)]); });
    });
    return out;
  }
  var PAD_ALIAS_C = {K:12,S:13,H:14,C:15,O:6,k:8,s:9,h:10,c:11,T1:2,T2:4,T3:5,SH:0,PE:1,P2:7};
  function grooveC(str, step, start) {
    step = step || 0.5; start = start || 0;
    var out = [];
    str.trim().split(/\s+/).forEach(function (tok, i) {
      if (tok === "-" || tok === ".") return;
      tok.split("+").forEach(function (a) { out.push([start + i * step, PAD_ALIAS_C[a]]); });
    });
    return out;
  }
  function repC(notes, times, beatsPerRep) {
    var out = [];
    for (var r = 0; r < times; r++) notes.forEach(function (n) {
      out.push([n[0] + r * beatsPerRep, n[1]]);
    });
    return out;
  }
  function clampMidi(m) { while (m < 60) m += 12; while (m > 83) m -= 12; return m; }

  /* Keys generadas: motivo de 1 compás (8 corcheas, grado o null) que se
     transforma por compás sobre una progresión de raíces. Patrones propios. */
  function keysFromMotif(spec) {
    var scale = spec.scale, notes = [];
    var barShift = [0, 1, -1, 0];
    for (var bar = 0; bar < 4; bar++) {
      var root = spec.root + spec.prog[bar];
      spec.motif.forEach(function (deg, slot) {
        if (deg === null || deg === undefined) return;
        var d = deg + (bar === 3 && slot >= 6 ? -deg : barShift[bar]);
        if (bar === 3 && slot >= 6) d = 0;
        var midi = root + scale[((d % scale.length) + scale.length) % scale.length] +
          12 * Math.floor(d / scale.length);
        notes.push([bar * 4 + slot * 0.5, clampMidi(midi)]);
        if (spec.harmony && slot === 0) {
          notes.push([bar * 4, clampMidi(root + scale[2])]);
        }
      });
    }
    if (spec.finale) {
      notes.push([16, clampMidi(spec.root)], [16, clampMidi(spec.root + scale[2])],
                 [16, clampMidi(spec.root + scale[4 % scale.length] + (scale.length > 4 ? 0 : 12))]);
    }
    return notes;
  }
  var PENT_MAJ = [0, 2, 4, 7, 9], PENT_MIN = [0, 3, 5, 7, 10], MAJ = [0, 2, 4, 5, 7, 9, 11];
  var KEYS_EXTRA = [
    {id:"keys-13", title:"Acordes con color", genre:"R&B", bpm:84, diff:3, root:60, scale:PENT_MAJ,
     prog:[0,5,7,5], motif:[0,null,2,null,4,null,3,2], harmony:true, finale:true,
     desc:"Melodía espaciada sobre acordes cálidos: deja respirar cada nota y entra justo en el pulso."},
    {id:"keys-14", title:"Frase de neón", genre:"Electrónica", bpm:112, diff:4, root:62, scale:PENT_MIN,
     prog:[0,0,3,5], motif:[0,2,3,2,4,3,2,1], harmony:false, finale:true,
     desc:"Patrón de secuenciador que gira sin parar. Precisión de máquina, dedos relajados."},
    {id:"keys-15", title:"Bajo y melodía", genre:"Funk", bpm:98, diff:4, root:60, scale:PENT_MIN,
     prog:[0,0,5,3], motif:[0,null,0,3,null,4,3,null], harmony:true, finale:false,
     desc:"El pulso grave marca el suelo y la melodía responde entre huecos. Todo es ritmo."},
    {id:"keys-16", title:"Ola suave", genre:"Ambient", bpm:72, diff:2, root:64, scale:PENT_MAJ,
     prog:[0,-4,5,0], motif:[4,null,3,null,2,null,1,null], harmony:true, finale:true,
     desc:"Notas largas que bajan como una ola. Ideal para calentar y escuchar el metrónomo."},
    {id:"keys-17", title:"Gancho de estadio", genre:"Rock", bpm:104, diff:3, root:62, scale:PENT_MAJ,
     prog:[0,7,5,7], motif:[2,null,2,4,null,4,3,2], harmony:true, finale:true,
     desc:"Un riff pensado para corearse: repetición con energía y cierre en alto."},
    {id:"keys-18", title:"Clave en teclas", genre:"Latin", bpm:100, diff:4, root:60, scale:MAJ,
     prog:[0,5,7,5], motif:[0,null,2,0,null,3,2,null], harmony:false, finale:true,
     desc:"Entradas desplazadas al estilo clave: el hueco antes de la nota es parte del patrón."},
    {id:"keys-19", title:"Corcheas de cristal", genre:"Pop", bpm:96, diff:3, root:64, scale:PENT_MAJ,
     prog:[0,5,7,5], motif:[4,3,2,3,4,null,3,2], harmony:false, finale:true,
     desc:"Arpegio luminoso de estribillo pop, corchea a corchea sin tropezar."},
    {id:"keys-20", title:"Ruta nocturna", genre:"Techno", bpm:118, diff:4, root:60, scale:PENT_MIN,
     prog:[0,0,0,3], motif:[0,0,2,0,3,2,0,1], harmony:false, finale:false,
     desc:"Hipnosis de club: el mismo motivo insiste y tu trabajo es no moverte ni un milisegundo."},
    {id:"keys-21", title:"Salto y respuesta", genre:"Hip-hop", bpm:90, diff:3, root:62, scale:PENT_MIN,
     prog:[0,3,5,3], motif:[0,null,4,null,3,null,2,1], harmony:true, finale:true,
     desc:"Frase corta con salto grande y respuesta baja, como un sample de piano en bucle."},
    {id:"keys-22", title:"Marea afrobeats", genre:"Afrobeats", bpm:102, diff:4, root:64, scale:PENT_MAJ,
     prog:[0,5,0,7], motif:[2,null,3,4,null,3,2,3], harmony:false, finale:true,
     desc:"Melodía que se balancea sobre el pulso, siempre un poco por delante sin adelantarse."},
    {id:"keys-23", title:"Persecución", genre:"Drum and bass", bpm:124, diff:5, root:62, scale:PENT_MIN,
     prog:[0,3,5,7], motif:[0,2,3,4,5,4,3,2], harmony:false, finale:true,
     desc:"Corcheas rápidas en subida constante. Si dudas, baja el BPM en Práctica y usa Auto BPM."},
    {id:"keys-24", title:"Cierre de gira", genre:"Pop", bpm:116, diff:5, root:60, scale:MAJ,
     prog:[0,7,5,7], motif:[4,2,4,6,7,6,4,2], harmony:true, finale:true,
     desc:"El arreglo final de Keys: melodía, armonía y cierre con acorde completo."}
  ];

  /* Pads generadas: patrones de 16 semicorcheas por instrumento, 4 compases
     con variación de cierre. K kick, S caja, H hat, O hat abierto, C clap,
     k/s/h/c segundas capas, T/M/L toms, P percusión, R shaker. */
  var PAD_CHAR = {K:12,S:13,H:14,O:6,C:15,k:8,s:9,h:10,c:11,T:2,M:4,L:5,P:1,p:7,R:0};
  function padsFromPattern(spec) {
    var notes = [];
    for (var bar = 0; bar < 4; bar++) {
      Object.keys(spec.pattern).forEach(function (ch) {
        var row = spec.pattern[ch];
        var dense = row.split("x").length - 1 > 12;
        for (var step = 0; step < 16; step++) {
          if (row[step] !== "x") continue;
          /* Construcción por capas: las secundarias entran en el compás 2
             y las filas a semicorcheas van a corcheas hasta el compás 3. */
          if (bar < 2 && "hRp".indexOf(ch) !== -1) continue;
          if (dense && bar < 2 && step % 2 === 1) continue;
          if (bar === 3 && spec.fill && step >= 12 && "KSHC".indexOf(ch) !== -1) continue;
          notes.push([bar * 4 + step * 0.25, PAD_CHAR[ch]]);
        }
      });
      if (bar === 3 && spec.fill) {
        spec.fill.split("").forEach(function (ch, i) {
          if (PAD_CHAR[ch] !== undefined) notes.push([12 + (12 + i) * 0.25, PAD_CHAR[ch]]);
        });
      }
      if (bar === 1 && spec.openEnd) notes.push([bar * 4 + 3.5, PAD_CHAR.O]);
    }
    return notes;
  }
  var PADS_EXTRA = [
    {id:"pads-13", title:"Cuatro al suelo", genre:"House", bpm:112, diff:3, openEnd:true,
     pattern:{K:"x...x...x...x...", H:"..x...x...x...x.", C:"....x.......x...", h:"x.x.x.x.x.x.x.x."},
     desc:"El groove house completo: kick en cada pulso, hat en contratiempo y clap en el 2 y el 4."},
    {id:"pads-14", title:"Pulso de almacén", genre:"Techno", bpm:118, diff:4, openEnd:true,
     pattern:{K:"x...x...x...x...", H:"..x...x...x...x.", O:"..............x.", P:"......x.......x."},
     desc:"Techno hipnótico: capas mínimas que se repiten y un hat abierto que respira al final."},
    {id:"pads-15", title:"Boom bap tranquilo", genre:"Hip-hop", bpm:84, diff:2, fill:"TMLS",
     pattern:{K:"x.....x.x.......", S:"....x.......x...", H:"x.x.x.x.x.x.x.x."},
     desc:"Kick con huecos y caja seca: el balanceo clásico del hip-hop, sin prisa."},
    {id:"pads-16", title:"Clave y cáscara", genre:"Latin", bpm:100, diff:4, fill:"TMML",
     pattern:{K:"x......x..x.....", C:"..x...x...x..x..", H:"x.x.x.x.x.x.x.x.", P:"....x.......x..."},
     desc:"La clave manda: clap y percusión se cruzan sobre el kick sin perder el 1."},
    {id:"pads-17", title:"Shaker en capas", genre:"Afrobeats", bpm:102, diff:3, openEnd:true,
     pattern:{K:"x..x....x..x....", S:"....x.......x...", R:"xxxxxxxxxxxxxxxx", H:"..x...x...x...x."},
     desc:"Shaker a semicorcheas sosteniendo un kick que se balancea. Constancia pura."},
    {id:"pads-18", title:"Ruptura clásica", genre:"Breakbeat", bpm:108, diff:4, fill:"TTMS",
     pattern:{K:"x.....x...x.....", S:"....x......x..x.", H:"x.x.x.xxx.x.x.x."},
     desc:"El break se rompe y se recompone: caja desplazada y hats con acentos irregulares."},
    {id:"pads-19", title:"Galope rockero", genre:"Rock", bpm:106, diff:3, fill:"TMLK",
     pattern:{K:"x...x...x...x...", S:"....x.......x...", H:"xxxxxxxxxxxxxxxx"},
     desc:"Hats a semicorcheas empujando un groove de rock directo, con fill de toms al cierre."},
    {id:"pads-20", title:"Bolsillo funk", genre:"Funk", bpm:96, diff:4, fill:"TMsS",
     pattern:{K:"x..x..x...x.....", S:"....x.......x...", s:"..x.....x..x....", H:"x.xxx.x.x.xxx.x."},
     desc:"Ghost notes y kick sincopado: tocar en el bolsillo es tocar justo donde duele."},
    {id:"pads-21", title:"Caja con eco", genre:"R&B", bpm:82, diff:2, openEnd:true,
     pattern:{K:"x.......x.......", S:"....x.......x...", H:"x...x...x...x...", P:"..........x....."},
     desc:"Espacio y aire: pocos golpes, todos importantes. Perfecto para afinar el oído."},
    {id:"pads-22", title:"Brisa ambient", genre:"Ambient", bpm:70, diff:1, openEnd:true,
     pattern:{K:"x...............", H:"....x.......x...", P:"........x......."},
     desc:"Un pulso casi flotante para empezar: escucha el silencio entre golpes."},
    {id:"pads-23", title:"Corriente rápida", genre:"Drum and bass", bpm:126, diff:5, fill:"TTMS",
     pattern:{K:"x.........x.....", S:"....x.......x...", H:"x.x.x.x.x.x.x.x.", h:"..x...x...x...x."},
     desc:"Dos capas de hats a toda velocidad sobre kick y caja desplazados. Respira y sigue."},
    {id:"pads-24", title:"Rutina de cierre", genre:"Electrónica", bpm:120, diff:5, fill:"TMLC",
     pattern:{K:"x...x...x...x...", S:"....x.......x...", C:"....x.......x...", H:"..x...x...x...x.", R:"x.x.x.x.x.x.x.x."},
     desc:"Todo el kit a la vez para cerrar el catálogo de Pads: club, capas y fill final."}
  ];

  var KEYS_HAND = [
    {id:"keys-1", title:"Una nota, un pulso", genre:"Pop", bpm:60, diff:1,
     desc:"Notas sueltas en cada pulso. Busca el verde sin prisa: Do, Mi, Sol y vuelta.",
     notes: lineC("C4 C4 E4 E4 G4 G4 E4 - F4 F4 E4 E4 D4 D4 C4 -")},
    {id:"keys-2", title:"Sube y baja la escala", genre:"Ambient", bpm:66, diff:1,
     desc:"La escala de Do mayor entera, subiendo y bajando. Dedos en orden, sin saltos.",
     notes: lineC("C4 D4 E4 F4 G4 A4 B4 C5 B4 A4 G4 F4 E4 D4 C4 -")},
    {id:"keys-3", title:"Saltos cortos", genre:"Rock", bpm:72, diff:2,
     desc:"Saltos de tercera y quinta. Mira la nota que viene, no la que suena.",
     notes: lineC("C4 G4 E4 G4 F4 A4 G4 E4 D4 F4 E4 G4 C5 G4 E4 C4")},
    {id:"keys-4", title:"Negras y corcheas", genre:"Funk", bpm:76, diff:2,
     desc:"Primero un pulso por nota y luego dos notas por pulso. El metrónomo manda.",
     notes: lineC("E4 G4 A4 G4 E4 D4 E4 -").concat(lineC("C4 D4 E4 G4 A4 G4 E4 D4 C4 - - -", 0.5, 8))},
    {id:"keys-5", title:"Primera melodía", genre:"Pop", bpm:80, diff:2,
     desc:"Una frase completa con principio y final. Tócala como si la cantaras.",
     notes: lineC("E4 G4 A4 G4 E4 D4 E4 - G4 A4 C5 A4 G4 E4 D4 C4")},
    {id:"keys-6", title:"Acordes de dos notas", genre:"R&B", bpm:84, diff:3,
     desc:"Dos notas a la vez: Do+Mi, Fa+La, Sol+Si. Las dos cuentan por separado.",
     notes: lineC("C4+E4 - - E4+G4 - - F4+A4 - - G4+B4 - - C4+E4 - - G4+B4 - - C5 - - -", 1)},
    {id:"keys-7", title:"Ritmo con silencios", genre:"Latin", bpm:88, diff:3,
     desc:"Los huecos también se tocan: espera tu entrada y no te adelantes al naranja.",
     notes: lineC("C4 - E4 - G4 - - E4 F4 - A4 - G4 - E4 - D4 - F4 - E4 - C4 -")},
    {id:"keys-8", title:"Escala con giro", genre:"Electrónica", bpm:92, diff:3,
     desc:"Corcheas con cambio de dirección. Mantén el combo sin acelerar.",
     notes: lineC("C4 D4 E4 F4 G4 F4 E4 D4 E4 F4 G4 A4 B4 A4 G4 F4 E4 D4 C4 - - - - -", 0.5)},
    {id:"keys-9", title:"Arpegios", genre:"Ambient", bpm:96, diff:4,
     desc:"Acordes desplegados nota a nota: Do, Fa y Sol en subida y bajada.",
     notes: lineC("C4 E4 G4 C5 G4 E4 C4 E4 F4 A4 C5 A4 F4 A4 G4 B4 D5 B4 G4 B4 C5 G4 E4 C4", 0.5)},
    {id:"keys-10", title:"Frase completa", genre:"R&B", bpm:100, diff:4,
     desc:"Melodía con acordes de apoyo al final de cada compás. Ya suena a canción.",
     notes: lineC("G4 A4 C5 A4 G4 E4 D4 E4").concat(lineC("F4+A4 - G4+B4 - C4+E4 - - -", 1, 8))
            .concat(lineC("A4 G4 E4 D4 E4 G4 A4 G4", 1, 16)).concat(lineC("C4+E4+G4 - - - - - - -", 1, 24))},
    {id:"keys-11", title:"Corcheas seguidas", genre:"Drum and bass", bpm:108, diff:5,
     desc:"Sin respirar: dos notas por pulso durante cuatro compases. Precisión antes que velocidad.",
     notes: repC(lineC("C4 E4 G4 E4 A4 G4 E4 D4 F4 A4 G4 E4 D4 E4 C4 D4", 0.5), 2, 8)},
    {id:"keys-12", title:"Final Ritmia — Keys", genre:"Electrónica", bpm:116, diff:5,
     desc:"Todo junto: arpegios, acordes y frase final hasta el Mi5. A por las tres estrellas.",
     notes: lineC("C4 E4 G4 C5 B4 G4 A4 F4 E4 G4 A4 C5 D5 C5 A4 G4", 0.5)
            .concat(lineC("F4+A4 - G4+B4 - C4+E4 - E4+G4 -", 1, 8))
            .concat(lineC("E5 D5 C5 A4 G4 A4 C5 -", 0.5, 16))
            .concat(lineC("C4+E4+G4 - - - - - - -", 1, 20))}
  ];
  var PADS_HAND = [
    {id:"pads-1", title:"Kick y caja", genre:"Hip-hop", bpm:60, diff:1,
     desc:"Lo básico del finger drumming: kick en el 1 y el 3, caja en el 2 y el 4. Pads de abajo, Z y X.",
     notes: repC(grooveC("K - S - K - S -", 1), 2, 8)},
    {id:"pads-2", title:"Añade el hat", genre:"House", bpm:66, diff:1,
     desc:"El hat cerrado (C) rellena los contratiempos entre kick y caja.",
     notes: repC(grooveC("K H S H K H S H", 0.5), 2, 4)},
    {id:"pads-3", title:"Cuatro por compás", genre:"House", bpm:72, diff:2,
     desc:"Kick en cada pulso, caja en el 2 y el 4, hat en los contratiempos. El groove de la casa.",
     notes: repC(grooveC("K+H H K+S H K+H H K+S H", 0.5), 2, 4)},
    {id:"pads-4", title:"Contratiempo", genre:"Funk", bpm:78, diff:2,
     desc:"El kick se cuela entre pulsos. Escucha el hueco y entra justo ahí.",
     notes: repC(grooveC("K - S K - K S -", 0.5), 4, 4)},
    {id:"pads-5", title:"Clap en el 2 y el 4", genre:"Hip-hop", bpm:84, diff:3,
     desc:"El clap (V) sustituye a la caja y luego suenan juntos. Dos dedos, mismo pulso.",
     notes: grooveC("K H C H K H C H K H S+C H K H S+C H", 0.5)
            .concat(grooveC("K H C H K H C H K H S+C H K+K H S+C H", 0.5, 8))},
    {id:"pads-6", title:"Hat abierto", genre:"Techno", bpm:88, diff:3,
     desc:"El hat abierto (E, fila de arriba) respira al final de cada compás.",
     notes: repC(grooveC("K+H H K+S H K+H H K+S O", 0.5), 4, 4)},
    {id:"pads-7", title:"Fill de toms", genre:"Rock", bpm:92, diff:3,
     desc:"Groove normal y al final bajas por los toms: agudo, medio y grave.",
     notes: grooveC("K+H H K+S H K+H H K+S H", 0.5)
            .concat(grooveC("K+H H K+S H T1 T2 T3 S", 0.5, 4))
            .concat(grooveC("K+H H K+S H K+H H K+S H", 0.5, 8))
            .concat(grooveC("K+H H K+S H T1 T1 T2 T3", 0.5, 12))},
    {id:"pads-8", title:"Caja fantasma", genre:"Funk", bpm:96, diff:4,
     desc:"Golpes suaves de la segunda caja (S) entre los principales. Sutil pero exacto.",
     notes: repC(grooveC("K+H H K+S s K+H s K+S H", 0.5), 4, 4)},
    {id:"pads-9", title:"Kick doble", genre:"Breakbeat", bpm:100, diff:4,
     desc:"Dos kicks seguidos antes de la caja. El segundo es el que cuesta: no lo adelantes.",
     notes: repC(grooveC("K H K+S H K K K+S H", 0.5), 4, 4)},
    {id:"pads-10", title:"Shaker a semicorcheas", genre:"Afrobeats", bpm:106, diff:4,
     desc:"El shaker (1) marca las cuatro subdivisiones del pulso sobre el groove.",
     notes: grooveC("K+SH SH SH SH S+SH SH SH SH K+SH SH SH SH S+SH SH SH SH", 0.25)
            .concat(grooveC("K+SH SH SH SH S+SH SH SH SH K+SH SH K+SH SH S+SH SH SH SH", 0.25, 4))},
    {id:"pads-11", title:"Groove completo", genre:"Latin", bpm:112, diff:5,
     desc:"Kick, caja, hats, clap y percusión a la vez. Todo el kit en juego.",
     notes: grooveC("K+H H K+S+C H K+H PE K+S H", 0.5)
            .concat(grooveC("K+H H K+S+C H K K K+S O", 0.5, 4))
            .concat(grooveC("K+H H K+S+C H K+H PE K+S H", 0.5, 8))
            .concat(grooveC("K+H H K+S+C H T1 T2 T3 S+C", 0.5, 12))},
    {id:"pads-12", title:"Final Ritmia — Pads", genre:"Drum and bass", bpm:118, diff:5,
     desc:"Rutina final: groove, contratiempos, fill de toms y cierre con todo. A por las tres estrellas.",
     notes: grooveC("K+H H K+S+C H K K K+S O", 0.5)
            .concat(grooveC("K+H s K+S H K+H PE K+S+C H", 0.5, 4))
            .concat(grooveC("K+H H K+S H T1 T2 T3 S", 0.5, 8))
            .concat(grooveC("K+H H K+S+C H K+H H K+S+C+C -", 0.5, 12))}
  ];

  var GENRES = ["Electrónica","Techno","House","Hip-hop","Drum and bass","Funk","Rock","Pop",
    "Ambient","Breakbeat","R&B","Afrobeats","Latin"];
  /* Arte original por género: degradado + motivo geométrico (sin assets externos). */
  var GENRE_ART = {
    "Electrónica": {a:"#123a4d", b:"#35d0a5", motif:"bars"},
    "Techno":      {a:"#1b1e2e", b:"#7c8cff", motif:"grid"},
    "House":       {a:"#3d2708", b:"#ff9f43", motif:"circles"},
    "Hip-hop":     {a:"#2e1a12", b:"#e0a458", motif:"blocks"},
    "Drum and bass":{a:"#12261c", b:"#57e389", motif:"diagonal"},
    "Funk":        {a:"#33122b", b:"#f28bb4", motif:"dots"},
    "Rock":        {a:"#2b1414", b:"#ff6b6b", motif:"spikes"},
    "Pop":         {a:"#2a1a3d", b:"#a78bfa", motif:"circles"},
    "Ambient":     {a:"#10222e", b:"#4cc9f0", motif:"wave"},
    "Breakbeat":   {a:"#26200e", b:"#ffd166", motif:"blocks"},
    "R&B":         {a:"#241233", b:"#c084fc", motif:"wave"},
    "Afrobeats":   {a:"#33230a", b:"#ffb703", motif:"dots"},
    "Latin":       {a:"#33160d", b:"#fb8500", motif:"diagonal"}
  };
  /* Duración de cada nota Keys en pulsos: si el dato trae duración real
     (MIDI, tap con mantenimiento) se respeta; si no, se deriva del hueco
     hasta el siguiente ataque: hueco grande = nota larga para mantener. */
  function deriveDurations(notes) {
    var onsets = [];
    notes.forEach(function (n) {
      if (onsets.indexOf(n[0]) === -1) onsets.push(n[0]);
    });
    onsets.sort(function (a, b) { return a - b; });
    return notes.map(function (n) {
      if (n[2] != null && isFinite(n[2]) && n[2] > 0) {
        return Math.max(0.2, Math.min(6, n[2]));
      }
      var idx = onsets.indexOf(n[0]);
      var gap = idx + 1 < onsets.length ? onsets[idx + 1] - n[0] : 2;
      if (gap >= 1.5) return Math.min(6, gap - 0.25);
      if (gap >= 1) return 0.85;
      return Math.max(0.2, gap * 0.85);
    });
  }
  function withDurations(notes) {
    var durations = deriveDurations(notes);
    return notes.map(function (n, i) {
      return [n[0], n[1], Math.round(durations[i] * 1000) / 1000];
    });
  }
  function finalizeLesson(l, mode) {
    l.mode = mode;
    l.notes.sort(function (a, b) { return a[0] - b[0] || a[1] - b[1]; });
    if (mode === "keys") l.notes = withDurations(l.notes);
    l.totalBeats = Math.ceil((l.notes[l.notes.length - 1][0] + 1) / 4) * 4;
    l.totalBars = l.totalBeats / 4;
    return l;
  }
  var KEYS_LESSONS = KEYS_HAND.concat(KEYS_EXTRA.map(function (s) {
    return {id:s.id, title:s.title, genre:s.genre, bpm:s.bpm, diff:s.diff, desc:s.desc,
            notes: keysFromMotif(s)};
  })).map(function (l) { return finalizeLesson(l, "keys"); });
  var PADS_LESSONS = PADS_HAND.concat(PADS_EXTRA.map(function (s) {
    return {id:s.id, title:s.title, genre:s.genre, bpm:s.bpm, diff:s.diff, desc:s.desc,
            notes: padsFromPattern(s)};
  })).map(function (l) { return finalizeLesson(l, "pads"); });
  var ALL_LESSONS = KEYS_LESSONS.concat(PADS_LESSONS);
  var LESSON_BY_ID = {};
  ALL_LESSONS.forEach(function (l) { LESSON_BY_ID[l.id] = l; });

  var COURSES = [
    {id:"curso-finger-drumming", title:"Técnica básica de finger drumming", mode:"pads", level:"Principiante",
     objective:"Dominar kick, caja, hat y clap con las dos manos hasta que el groove salga solo.",
     lessonIds:["pads-1","pads-2","pads-3","pads-5","pads-6","pads-8"]},
    {id:"curso-subdivisiones", title:"Subdivisiones rítmicas", mode:"keys+pads", level:"Principiante a intermedio",
     objective:"Sentir negras, corcheas, semicorcheas y contratiempos en piano y pads sin perder el pulso.",
     lessonIds:["keys-4","pads-2","keys-7","pads-4","keys-8","pads-10","keys-11"]},
    {id:"curso-coordinacion", title:"Coordinación de teclado y dos manos", mode:"keys", level:"Principiante a intermedio",
     objective:"Mover las dos manos por el teclado con saltos, acordes y frases sin mirar cada tecla.",
     lessonIds:["keys-1","keys-2","keys-3","keys-6","keys-7","keys-10"]},
    {id:"curso-patrones", title:"Patrones musicales: escalas y acordes", mode:"keys", level:"Intermedio",
     objective:"Convertir escalas y acordes en patrones musicales: melodías, arpegios y arreglos completos.",
     lessonIds:["keys-2","keys-5","keys-6","keys-9","keys-13","keys-12"]},
    {id:"curso-grooves", title:"Grooves de batería complejos por géneros", mode:"pads", level:"Intermedio a avanzado",
     objective:"Grooves con capas, ghost notes, kick doble y fills en house, funk, breakbeat, latin y drum and bass.",
     lessonIds:["pads-3","pads-4","pads-8","pads-9","pads-18","pads-12"]},
    {id:"curso-club", title:"Grooves de club: house y techno", mode:"pads", level:"Intermedio",
     objective:"Cuatro al suelo, hats en contratiempo y capas hipnóticas hasta sostener un groove de club entero.",
     lessonIds:["pads-2","pads-3","pads-13","pads-6","pads-14","pads-24"]},
    {id:"curso-melodias", title:"Melodías pop y R&B", mode:"keys", level:"Intermedio",
     objective:"Ganchos cantables y acordes con color: melodía clara sobre armonía cálida, frase a frase.",
     lessonIds:["keys-5","keys-6","keys-13","keys-19","keys-10","keys-24"]},
    {id:"curso-ritmos-mundo", title:"Ritmos del mundo: latin y afrobeats", mode:"keys+pads", level:"Intermedio a avanzado",
     objective:"Clave, shaker en capas y melodías que se balancean: el pulso compartido de dos tradiciones.",
     lessonIds:["pads-10","keys-7","pads-16","keys-18","pads-17","keys-22"]}
  ];

  /* Progreso guardado -> progreso seguro. Un localStorage corrupto o de una
     versión anterior nunca debe tumbar la web ni inventar estrellas/XP. */
  function normalizeProgress(saved, defaults) {
    var out = JSON.parse(JSON.stringify(defaults || {}));
    if (!saved || typeof saved !== "object" || Array.isArray(saved)) return out;
    function num(v, min, max, fallback) {
      var n = Number(v);
      return isFinite(n) ? Math.max(min, Math.min(max, n)) : fallback;
    }
    function obj(v) {
      return v && typeof v === "object" && !Array.isArray(v) ? v : {};
    }
    out.xp = Math.round(num(saved.xp, 0, 10000000, out.xp || 0));
    out.volume = Math.round(num(saved.volume, 0, 100, out.volume));
    out.musicVolume = Math.round(num(saved.musicVolume, 0, 100, out.musicVolume));
    out.dailyGoalMin = Math.round(num(saved.dailyGoalMin, 1, 120, out.dailyGoalMin || 5));
    out.mode = saved.mode === "pads" ? "pads" : "keys";
    out.playMode = saved.playMode === "practica" ? "practica" : "tocar";
    if (typeof saved.lessonId === "string") out.lessonId = saved.lessonId;
    if (typeof saved.theme === "string") out.theme = saved.theme;
    out.autoBpm = !!saved.autoBpm; out.waitMode = !!saved.waitMode;
    out.foldKeys = saved.foldKeys !== false;
    out.musicOn = saved.musicOn !== false;
    out.padFlip = !!saved.padFlip;
    out.metroSound = ["click", "wood", "bell", "electronic", "off"].indexOf(saved.metroSound) !== -1
      ? saved.metroSound : (saved.metronome === false ? "off" : out.metroSound);
    out.metroSubdiv = [1, 2, 3, 4].indexOf(Number(saved.metroSubdiv)) !== -1
      ? Number(saved.metroSubdiv) : 1;
    var loop = obj(saved.loop);
    out.loop = { enabled: !!loop.enabled,
      start: Math.round(num(loop.start, 1, 999, 1)),
      end: Math.round(num(loop.end, 1, 999, 2)) };
    if (out.loop.end < out.loop.start) out.loop.end = out.loop.start;
    out.days = cleanDays(saved.days);
    out.trophies = {};
    Object.keys(obj(saved.trophies)).forEach(function (k) {
      if (typeof saved.trophies[k] === "string") out.trophies[k] = saved.trophies[k];
    });
    out.lessons = {};
    Object.keys(obj(saved.lessons)).forEach(function (id) {
      var lp = saved.lessons[id];
      if (!lp || typeof lp !== "object" || Array.isArray(lp)) return;
      var clean = { stars: Math.round(num(lp.stars, 0, 3, 0)),
        best: Math.round(num(lp.best, 0, 10000000, 0)),
        xp: Math.round(num(lp.xp, 0, 10000000, 0)),
        plays: Math.round(num(lp.plays, 0, 1000000, 0)), steps: {} };
      Object.keys(obj(lp.steps)).forEach(function (sk) {
        var st = lp.steps[sk];
        if (!st || typeof st !== "object" || Array.isArray(st)) return;
        clean.steps[sk] = { stars: Math.round(num(st.stars, 0, 3, 0)),
          best: Math.round(num(st.best, 0, 10000000, 0)),
          xp: Math.round(num(st.xp, 0, 10000000, 0)),
          plays: Math.round(num(st.plays, 0, 1000000, 0)),
          practiced: Math.round(num(st.practiced, 0, 1000000, 0)),
          practiceXpDate: typeof st.practiceXpDate === "string" ? st.practiceXpDate : "" };
      });
      out.lessons[id] = clean;
    });
    out.stepByLesson = {};
    Object.keys(obj(saved.stepByLesson)).forEach(function (id) {
      var st = Math.round(Number(saved.stepByLesson[id]));
      if (st >= 1 && st <= 4) out.stepByLesson[id] = st;
    });
    out.practiceBpm = {};
    Object.keys(obj(saved.practiceBpm)).forEach(function (id) {
      var bpm = Number(saved.practiceBpm[id]);
      if (isFinite(bpm)) out.practiceBpm[id] = Math.round(Math.max(20, Math.min(300, bpm)));
    });
    out.padMap = {};
    Object.keys(obj(saved.padMap)).forEach(function (k) {
      var note = Number(k), pad = Number(saved.padMap[k]);
      if (note >= 0 && note <= 127 && pad >= 0 && pad <= 15) out.padMap[note] = Math.round(pad);
    });
    out.latencyOffsets = {};
    Object.keys(obj(saved.latencyOffsets)).forEach(function (k) {
      var v = Number(saved.latencyOffsets[k]);
      if (isFinite(v)) out.latencyOffsets[k] = Math.round(Math.max(-100, Math.min(250, v)));
    });
    out.deviceMaps = {};
    Object.keys(obj(saved.deviceMaps)).forEach(function (name) {
      var dm = saved.deviceMaps[name];
      if (!dm || typeof dm !== "object" || Array.isArray(dm)) return;
      var pads = {}, keys = {};
      Object.keys(obj(dm.pads)).forEach(function (k) {
        var note = Number(k), pad = Number(dm.pads[k]);
        if (note >= 0 && note <= 127 && pad >= 0 && pad <= 15) pads[note] = Math.round(pad);
      });
      Object.keys(obj(dm.keys)).forEach(function (k) {
        var note = Number(k), key = Number(dm.keys[k]);
        if (note >= 0 && note <= 127 && key >= 0 && key <= 127) keys[note] = Math.round(key);
      });
      out.deviceMaps[name] = { pads: pads, keys: keys,
        profileId: typeof dm.profileId === "string" ? dm.profileId : "",
        savedAt: typeof dm.savedAt === "string" ? dm.savedAt : "" };
    });
    var stats = obj(saved.stats);
    out.stats = { plays: Math.round(num(stats.plays, 0, 1000000, 0)),
      perfectNotes: Math.round(num(stats.perfectNotes, 0, 10000000, 0)),
      maxCombo: Math.round(num(stats.maxCombo, 0, 1000000, 0)),
      bestAccuracy: Math.round(num(stats.bestAccuracy, 0, 100, 0)) };
    out.onboarding = normalizeOnboarding(saved.onboarding);
    return out;
  }

  /* ============ v3: calibración de latencia ============ */
  function medianOf(list) {
    if (!list.length) return 0;
    var s = list.slice().sort(function (a, b) { return a - b; });
    var mid = Math.floor(s.length / 2);
    return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
  }
  /* Desfase medio sin outliers: mediana + rechazo por MAD (y suelo de 45 ms
     para no tirar toques válidos cuando la serie es muy regular). */
  function calibrationOffset(deltasMs) {
    var clean = (deltasMs || []).filter(function (d) { return isFinite(d) && Math.abs(d) <= 400; });
    if (!clean.length) return { offsetMs: 0, used: 0, rejected: 0, spreadMs: 0, reliable: false };
    var med = medianOf(clean);
    var mad = medianOf(clean.map(function (d) { return Math.abs(d - med); }));
    var limit = Math.max(45, mad * 3.5);
    var kept = clean.filter(function (d) { return Math.abs(d - med) <= limit; });
    if (kept.length < Math.ceil(clean.length / 2)) kept = clean;
    var mean = kept.reduce(function (s, d) { return s + d; }, 0) / kept.length;
    var spread = Math.sqrt(kept.reduce(function (s, d) {
      return s + (d - mean) * (d - mean);
    }, 0) / kept.length);
    return {
      offsetMs: Math.round(mean), used: kept.length,
      rejected: clean.length - kept.length,
      spreadMs: Math.round(spread),
      reliable: kept.length >= 6 && spread <= 45
    };
  }
  function correctedDelta(deltaMs, offsetMs) { return deltaMs - (offsetMs || 0); }
  function timingLabelEs(deltaMs) {
    var kind = classifyTiming(deltaMs);
    if (kind === "perfect") return "Perfecto";
    if (kind === "early") return "Adelantado";
    if (kind === "late") return "Tarde";
    return "Fuera de tiempo";
  }

  /* ============ v3: perfiles de dispositivos MIDI ============
     Asignación automática por nombre. padBase/padLayout describen cómo el
     controlador suele enviar sus pads en su preset de fábrica; si el usuario
     cambió el preset, el asistente guiado + learn lo corrigen y se guarda
     por dispositivo. kind: keys | pads | both. */
  var DEVICE_PROFILES = [
    { id: "akai-mpk", brand: "Akai", model: "MPK (mini/249/261)", match: ["mpk"], kind: "both", padBase: 36, padLayout: "chromatic" },
    { id: "akai-mpd", brand: "Akai", model: "MPD", match: ["mpd"], kind: "pads", padBase: 36, padLayout: "chromatic" },
    { id: "akai-mpc", brand: "Akai", model: "MPC", match: ["mpc"], kind: "pads", padLayout: "mpc" },
    { id: "akai-apc", brand: "Akai", model: "APC", match: ["apc"], kind: "pads", padBase: 36, padLayout: "chromatic" },
    { id: "novation-launchpad", brand: "Novation", model: "Launchpad", match: ["launchpad"], kind: "pads", padLayout: "launchpad" },
    { id: "novation-launchkey", brand: "Novation", model: "Launchkey", match: ["launchkey"], kind: "both", padBase: 36, padLayout: "chromatic" },
    { id: "novation-circuit", brand: "Novation", model: "Circuit", match: ["circuit"], kind: "pads", padLayout: "gm" },
    { id: "ni-maschine", brand: "Native Instruments", model: "Maschine", match: ["maschine"], kind: "pads", padBase: 36, padLayout: "chromatic" },
    { id: "ni-komplete", brand: "Native Instruments", model: "Komplete Kontrol", match: ["komplete"], kind: "keys" },
    { id: "arturia-minilab", brand: "Arturia", model: "MiniLab", match: ["minilab"], kind: "both", padBase: 36, padLayout: "chromatic" },
    { id: "arturia-beatstep", brand: "Arturia", model: "BeatStep", match: ["beatstep"], kind: "pads", padBase: 36, padLayout: "chromatic" },
    { id: "arturia-keylab", brand: "Arturia", model: "KeyLab", match: ["keylab"], kind: "both", padBase: 36, padLayout: "chromatic" },
    { id: "arturia-keystep", brand: "Arturia", model: "KeyStep", match: ["keystep"], kind: "keys" },
    { id: "korg-nanopad", brand: "Korg", model: "nanoPAD", match: ["nanopad", "nano pad"], kind: "pads", padBase: 36, padLayout: "chromatic" },
    { id: "korg-nanokey", brand: "Korg", model: "nanoKEY", match: ["nanokey", "nano key"], kind: "keys" },
    { id: "korg-microkey", brand: "Korg", model: "microKEY", match: ["microkey"], kind: "keys" },
    { id: "roland-keys", brand: "Roland", model: "teclado (A/RD/FP/JUNO)", match: ["roland"], kind: "keys" },
    { id: "yamaha-keys", brand: "Yamaha", model: "teclado/piano (P/PSR/CP/NP)", match: ["yamaha"], kind: "keys" },
    { id: "alesis-v", brand: "Alesis", model: "V25/V49/V61", match: ["alesis v", "v25", "v49", "v61"], kind: "both", padBase: 36, padLayout: "chromatic" },
    { id: "alesis", brand: "Alesis", model: "Q / SamplePad / Nitro", match: ["alesis"], kind: "both", padLayout: "gm" },
    { id: "maudio-oxygen", brand: "M-Audio", model: "Oxygen / Axiom / Code", match: ["oxygen", "axiom", "m-audio", "m audio"], kind: "both", padBase: 36, padLayout: "chromatic" },
    { id: "nektar-impact", brand: "Nektar", model: "Impact / Panorama / Aura", match: ["nektar", "impact lx", "panorama", "aura"], kind: "both", padBase: 36, padLayout: "chromatic" },
    { id: "casio", brand: "Casio", model: "teclado/piano", match: ["casio", "privia", "celviano"], kind: "keys" },
    { id: "generic-keys", brand: "Genérico", model: "teclado MIDI", match: ["keyboard", "piano", "keys", "keystation"], kind: "keys" },
    { id: "generic-pads", brand: "Genérico", model: "controlador de pads (GM)", match: ["pad", "drum", "trigger"], kind: "pads", padLayout: "gm" }
  ];
  function detectDeviceProfile(name) {
    var n = normalizeText(name || "");
    for (var i = 0; i < DEVICE_PROFILES.length; i++) {
      var p = DEVICE_PROFILES[i];
      for (var j = 0; j < p.match.length; j++) {
        if (n.indexOf(normalizeText(p.match[j])) !== -1) return p;
      }
    }
    return { id: "generic", brand: "Desconocido", model: name || "Dispositivo MIDI",
             kind: "both", padLayout: "gm", unknown: true };
  }
  /* Mapa GM de batería -> pads Ritmia (0..15, fila superior primero). */
  var GM_PAD_MAP = {35:8,36:12,37:13,38:13,39:15,40:9,41:5,42:14,43:5,44:10,
    45:4,46:6,47:4,48:2,49:3,50:2,51:0,52:7,53:0,54:1,55:7,56:1,57:3,59:6};
  function gmPadForNote(note) {
    if (GM_PAD_MAP[note] !== undefined) return GM_PAD_MAP[note];
    if (note >= 36 && note <= 51) {
      var rel = note - 36;
      return (3 - Math.floor(rel / 4)) * 4 + (rel % 4);
    }
    return null;
  }
  /* Nota MIDI -> padIndex según el layout del perfil. Los pads Ritmia van
     0..15 de arriba abajo; en el controlador la nota más baja suele ser el
     pad inferior izquierdo, así que se invierten las filas. */
  function buildPadMapForProfile(profile) {
    var map = {};
    if (!profile) return map;
    var layout = profile.padLayout || "gm";
    if (layout === "gm") {
      Object.keys(GM_PAD_MAP).forEach(function (k) { map[k] = GM_PAD_MAP[k]; });
      return map;
    }
    if (layout === "mpc") {
      /* Asignación clásica de pads MPC (banco A), de abajo a arriba. */
      var mpc = [37,36,42,82, 40,38,46,44, 48,47,45,43, 49,55,51,53];
      mpc.forEach(function (note, i) {
        var rowFromBottom = Math.floor(i / 4), col = i % 4;
        map[note] = (3 - rowFromBottom) * 4 + col;
      });
      return map;
    }
    if (layout === "launchpad") {
      /* Rejilla tipo Launchpad: nota = 11 + fila*10 + columna (fila 0 abajo).
         Se asigna el bloque inferior izquierdo 4x4 a los 16 pads. */
      for (var row = 0; row < 4; row++) for (var col = 0; col < 4; col++) {
        map[11 + row * 10 + col] = (3 - row) * 4 + col;
      }
      return map;
    }
    /* chromatic: 16 notas seguidas desde padBase, inferior izquierdo primero */
    var base = profile.padBase != null ? profile.padBase : 36;
    for (var i = 0; i < 16; i++) {
      var r = Math.floor(i / 4), c = i % 4;
      map[base + i] = (3 - r) * 4 + c;
    }
    return map;
  }
  /* Asistente de 4 toques para desconocidos: esquinas en orden
     [inferior-izq, inferior-der, superior-izq, superior-der]. */
  function deducePadMapFromCorners(corners) {
    if (!corners || corners.length !== 4 || corners.some(function (n) { return !isFinite(n); })) return null;
    var bl = corners[0], br = corners[1], tl = corners[2], tr = corners[3];
    var colStep = (br - bl) / 3, rowStep = (tl - bl) / 3;
    if (!Number.isInteger(colStep) || !Number.isInteger(rowStep)) return null;
    if (colStep === 0 || rowStep === 0) return null;
    if (Math.abs((bl + 3 * colStep + 3 * rowStep) - tr) > 0) return null;
    var map = {};
    for (var row = 0; row < 4; row++) for (var col = 0; col < 4; col++) {
      var note = bl + col * colStep + row * rowStep;
      if (note < 0 || note > 127) return null;
      map[note] = (3 - row) * 4 + col;
    }
    return { map: map, base: bl, colStep: colStep, rowStep: rowStep };
  }
  /* Pliega cualquier nota de teclado al rango del piano en pantalla (60-83)
     por octavas, para que un teclado de 25 teclas también juegue todo. */
  function foldMidiToRange(midi, low, high) {
    low = low == null ? 60 : low; high = high == null ? 83 : high;
    var m = Math.round(midi);
    while (m < low) m += 12;
    while (m > high) m -= 12;
    return m;
  }

  /* ============ v3: links Spotify / YouTube (sin ripear) ============
     Solo se detecta plataforma/ID y se construyen URLs oficiales de
     oEmbed e incrustación. Nada de descargar ni convertir audio. */
  function parseMediaLink(input) {
    var raw = String(input || "").trim();
    if (!raw) return null;
    var uri = /^spotify:(track|album|playlist|episode):([A-Za-z0-9]{10,})$/.exec(raw);
    if (uri) return spotifyLink(uri[1], uri[2]);
    var url;
    try { url = new URL(raw.indexOf("://") === -1 ? "https://" + raw : raw); }
    catch (e) { return null; }
    var host = url.hostname.replace(/^www\./, "").replace(/^m\./, "");
    var parts = url.pathname.split("/").filter(Boolean);
    if (host === "youtu.be" && parts[0]) return youtubeLink(parts[0]);
    if (host === "youtube.com" || host === "music.youtube.com" ||
        host === "youtube-nocookie.com") {
      var v = url.searchParams.get("v");
      if (v) return youtubeLink(v);
      if (["shorts", "live", "embed", "v"].indexOf(parts[0]) !== -1 && parts[1]) {
        return youtubeLink(parts[1]);
      }
      return null;
    }
    if (host === "open.spotify.com" || host === "play.spotify.com") {
      if (parts[0] && parts[0].indexOf("intl-") === 0) parts.shift();
      if (parts[0] === "embed") parts.shift();
      if (["track", "album", "playlist", "episode"].indexOf(parts[0]) !== -1 && parts[1]) {
        return spotifyLink(parts[0], parts[1]);
      }
      return null;
    }
    return null;
  }
  function youtubeLink(id) {
    if (!/^[A-Za-z0-9_-]{6,20}$/.test(id)) return null;
    var canonical = "https://www.youtube.com/watch?v=" + id;
    return { platform: "youtube", kind: "video", id: id, canonicalUrl: canonical,
      embedUrl: "https://www.youtube-nocookie.com/embed/" + id + "?enablejsapi=1&rel=0",
      oembedUrl: "https://www.youtube.com/oembed?url=" + encodeURIComponent(canonical) + "&format=json" };
  }
  function spotifyLink(kind, id) {
    if (!/^[A-Za-z0-9]{10,}$/.test(id)) return null;
    var canonical = "https://open.spotify.com/" + kind + "/" + id;
    return { platform: "spotify", kind: kind, id: id, canonicalUrl: canonical,
      embedUrl: "https://open.spotify.com/embed/" + kind + "/" + id + "?utm_source=generator",
      oembedUrl: "https://open.spotify.com/oembed?url=" + encodeURIComponent(canonical) };
  }

  /* ============ v3: parser MIDI (.mid) propio ============ */
  function parseMidiFile(bytes) {
    var data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    var pos = 0;
    function readStr(n) {
      var s = "";
      for (var i = 0; i < n; i++) s += String.fromCharCode(data[pos++]);
      return s;
    }
    function readU32() {
      var v = (data[pos] << 24) | (data[pos + 1] << 16) | (data[pos + 2] << 8) | data[pos + 3];
      pos += 4; return v >>> 0;
    }
    function readU16() { var v = (data[pos] << 8) | data[pos + 1]; pos += 2; return v; }
    function readVarLen(end) {
      var v = 0, b;
      do {
        if (pos >= end) throw new Error("Archivo MIDI truncado");
        b = data[pos++]; v = (v << 7) | (b & 0x7f);
      } while (b & 0x80);
      return v;
    }
    if (data.length < 14 || readStr(4) !== "MThd") throw new Error("No es un archivo MIDI (.mid) válido");
    var headerLen = readU32();
    var format = readU16(), trackCount = readU16(), division = readU16();
    pos += Math.max(0, headerLen - 6);
    if (division & 0x8000) throw new Error("MIDI con división SMPTE no soportado; exporta con PPQ");
    var ppq = division || 480;
    var tracks = [], tempos = [{ tick: 0, usPerQuarter: 500000 }];
    for (var t = 0; t < trackCount && pos + 8 <= data.length; t++) {
      var chunkType = readStr(4), chunkLen = readU32();
      var end = Math.min(data.length, pos + chunkLen);
      if (chunkType !== "MTrk") { pos = end; continue; }
      var tick = 0, running = 0, name = "";
      var notes = [], open = {}; /* canal:nota -> cola de {tick, velocity} */
      var channels = {};
      while (pos < end) {
        tick += readVarLen(end);
        if (pos >= end) break;
        var status = data[pos];
        if (status & 0x80) { pos++; if (status < 0xf0) running = status; }
        else status = running;
        if (status === 0xff) { /* meta */
          var metaType = data[pos++];
          var metaLen = readVarLen(end);
          var metaStart = pos;
          if (metaType === 0x51 && metaLen === 3) {
            tempos.push({ tick: tick, usPerQuarter:
              (data[pos] << 16) | (data[pos + 1] << 8) | data[pos + 2] });
          } else if ((metaType === 0x03 || metaType === 0x04) && !name) {
            name = readStr(metaLen).trim();
          }
          pos = Math.min(end, metaStart + metaLen);
          running = 0;
        } else if (status === 0xf0 || status === 0xf7) { /* sysex */
          var sysexLen = readVarLen(end);
          pos = Math.min(end, pos + sysexLen);
          running = 0;
        } else {
          var cmd = status & 0xf0, channel = status & 0x0f;
          var d1 = data[pos++], d2 = (cmd === 0xc0 || cmd === 0xd0) ? 0 : data[pos++];
          channels[channel] = true;
          var key = channel + ":" + d1;
          if (cmd === 0x90 && d2 > 0) {
            (open[key] = open[key] || []).push({ tick: tick, velocity: d2, channel: channel });
          } else if (cmd === 0x80 || (cmd === 0x90 && d2 === 0)) {
            var queue = open[key];
            if (queue && queue.length) {
              var started = queue.shift();
              notes.push({ tick: started.tick, midi: d1, velocity: started.velocity,
                           channel: channel, durTicks: Math.max(1, tick - started.tick) });
            }
          }
        }
      }
      Object.keys(open).forEach(function (k) {
        open[k].forEach(function (started) {
          notes.push({ tick: started.tick, midi: Number(k.split(":")[1]),
                       velocity: started.velocity, channel: started.channel,
                       durTicks: ppq / 2 });
        });
      });
      notes.sort(function (a, b) { return a.tick - b.tick || a.midi - b.midi; });
      var channelList = Object.keys(channels).map(Number);
      tracks.push({ name: name || ("Pista " + (tracks.length + 1)), notes: notes,
        channels: channelList, isDrums: channelList.indexOf(9) !== -1,
        noteCount: notes.length });
      pos = end;
    }
    tempos.sort(function (a, b) { return a.tick - b.tick; });
    var firstTempo = tempos.filter(function (x) { return x.tick === 0; }).pop() || tempos[0];
    return { format: format, ppq: ppq, tracks: tracks, tempos: tempos,
             bpm: Math.round(60000000 / firstTempo.usPerQuarter) };
  }
  function difficultyFromDensity(notesPerBeat, maxSimultaneous) {
    var score = notesPerBeat + Math.max(0, (maxSimultaneous || 1) - 1) * 0.35;
    if (score < 0.55) return 1;
    if (score < 1.05) return 2;
    if (score < 1.7) return 3;
    if (score < 2.6) return 4;
    return 5;
  }
  /* Pista MIDI -> chart jugable. density 0..1 adelgaza por rejilla y fuerza;
     Keys transpone por octavas al rango 60-83 (mediana), Pads usa mapa GM. */
  function midiChartFromTrack(parsed, trackIndex, opts) {
    opts = opts || {};
    var mode = opts.mode === "pads" ? "pads" : "keys";
    var density = opts.density == null ? 0.7 : Math.max(0, Math.min(1, opts.density));
    var track = parsed.tracks[trackIndex];
    if (!track) throw new Error("Pista no encontrada");
    var grid = density < 0.35 ? 1 : density < 0.6 ? 0.5 : 0.25;
    var maxSimul = density < 0.35 ? 1 : density < 0.65 ? 2 : 4;
    var bySlot = {};
    track.notes.forEach(function (n) {
      var beat = Math.round((n.tick / parsed.ppq) / grid) * grid;
      beat = Math.round(beat * 1000) / 1000;
      var value;
      if (mode === "pads") {
        value = gmPadForNote(n.midi);
        if (value === null) value = foldMidiToRange(n.midi, 0, 15);
      } else {
        value = foldMidiToRange(n.midi, 60, 83);
      }
      var slotKey = beat + ":" + value;
      if (!bySlot[slotKey] || bySlot[slotKey].velocity < n.velocity) {
        bySlot[slotKey] = { beat: beat, value: value, velocity: n.velocity,
          durBeats: Math.max(0.2, Math.min(6, n.durTicks / parsed.ppq)) };
      }
    });
    var slots = {};
    Object.keys(bySlot).forEach(function (k) {
      var n = bySlot[k];
      (slots[n.beat] = slots[n.beat] || []).push(n);
    });
    var notes = [];
    Object.keys(slots).forEach(function (beatKey) {
      var group = slots[beatKey].sort(function (a, b) { return b.velocity - a.velocity; });
      group.slice(0, maxSimul).forEach(function (n) {
        notes.push([n.beat, n.value, Math.round(n.durBeats * 1000) / 1000]);
      });
    });
    notes.sort(function (a, b) { return a[0] - b[0] || a[1] - b[1]; });
    /* Quita la cuenta atrás vacía: el chart empieza cerca del compás 1. */
    if (notes.length && notes[0][0] >= 4) {
      var shift = Math.floor(notes[0][0] / 4) * 4;
      notes = notes.map(function (n) { return [n[0] - shift, n[1], n[2]]; });
    }
    var totalBeats = notes.length
      ? Math.ceil((notes[notes.length - 1][0] + 1) / 4) * 4 : 16;
    var maxSimultaneous = 1, perBeat = {};
    notes.forEach(function (n) {
      perBeat[n[0]] = (perBeat[n[0]] || 0) + 1;
      maxSimultaneous = Math.max(maxSimultaneous, perBeat[n[0]]);
    });
    return { notes: notes, mode: mode, bpm: parsed.bpm, totalBeats: totalBeats,
      totalBars: totalBeats / 4,
      difficulty: difficultyFromDensity(notes.length / totalBeats, maxSimultaneous),
      sourceNotes: track.noteCount };
  }

  /* ============ v3: análisis de audio local (onsets/tempo/croma) ============
     Todo en el navegador del usuario: el archivo no sale de su equipo.
     El chart resultante es una aproximación automática, no una transcripción. */
  function fftMagnitudes(frame) {
    var n = frame.length, re = new Float64Array(n), im = new Float64Array(n);
    for (var i = 0; i < n; i++) {
      var j = 0, x = i;
      for (var b = 0; b < Math.log2(n); b++) { j = (j << 1) | (x & 1); x >>= 1; }
      re[j] = frame[i];
    }
    for (var size = 2; size <= n; size <<= 1) {
      var ang = -2 * Math.PI / size;
      for (var base = 0; base < n; base += size) {
        for (var k = 0; k < size / 2; k++) {
          var wr = Math.cos(ang * k), wi = Math.sin(ang * k);
          var a = base + k, c = base + k + size / 2;
          var tr = re[c] * wr - im[c] * wi, ti = re[c] * wi + im[c] * wr;
          re[c] = re[a] - tr; im[c] = im[a] - ti;
          re[a] += tr; im[a] += ti;
        }
      }
    }
    var mags = new Float64Array(n / 2);
    for (var m = 0; m < n / 2; m++) mags[m] = Math.sqrt(re[m] * re[m] + im[m] * im[m]);
    return mags;
  }
  function analyzeAudio(samples, sampleRate, opts) {
    opts = opts || {};
    var frameSize = 2048, hop = 512;
    var durationSec = samples.length / sampleRate;
    var frameCount = Math.max(0, Math.floor((samples.length - frameSize) / hop));
    if (!samples.length || frameCount < 4) {
      return { durationSec: Math.round(durationSec * 100) / 100, bpm: 100,
               sampleRate: sampleRate, onsets: [] };
    }
    var flux = new Float64Array(frameCount);
    var frames = []; /* solo resumen por frame, no el espectro entero */
    var prevMags = null;
    var windowFn = new Float64Array(frameSize);
    for (var w = 0; w < frameSize; w++) {
      windowFn[w] = 0.5 - 0.5 * Math.cos(2 * Math.PI * w / (frameSize - 1));
    }
    for (var f = 0; f < frameCount; f++) {
      var frame = new Float64Array(frameSize);
      var energy = 0;
      for (var i = 0; i < frameSize; i++) {
        var s = samples[f * hop + i] || 0;
        frame[i] = s * windowFn[i];
        energy += s * s;
      }
      var mags = fftMagnitudes(frame);
      var fsum = 0;
      if (prevMags) {
        for (var b = 1; b < mags.length; b++) {
          var diff = mags[b] - prevMags[b];
          if (diff > 0) fsum += diff;
        }
      }
      flux[f] = fsum;
      frames.push({ summary: summarizeSpectrum(mags, sampleRate, frameSize),
                    rms: Math.sqrt(energy / frameSize) });
      prevMags = mags;
    }
    /* Tempo por autocorrelación del flujo de onsets (50-180 BPM). */
    var hopSec = hop / sampleRate;
    var bestLag = 0, bestScore = -Infinity, lagScores = {};
    var minLag = Math.floor(60 / 180 / hopSec), maxLag = Math.ceil(60 / 50 / hopSec);
    var meanFlux = flux.reduce(function (s, v) { return s + v; }, 0) / Math.max(1, frameCount);
    for (var lag = minLag; lag <= maxLag && lag < frameCount; lag++) {
      var score = 0, count = 0;
      for (var t = 0; t + lag < frameCount; t++) {
        score += (flux[t] - meanFlux) * (flux[t + lag] - meanFlux);
        count++;
      }
      score = count ? score / count : 0;
      /* Ligera preferencia por tempos medios: evita octavas extremas. */
      var bpmAtLag = 60 / (lag * hopSec);
      score *= 1 - Math.abs(Math.log2(bpmAtLag / 110)) * 0.08;
      lagScores[lag] = score;
      if (score > bestScore) { bestScore = score; bestLag = lag; }
    }
    /* Corrección de octava: si el doble de tempo correlaciona casi igual,
       es el tempo real (el patrón se repite cada pulso, no cada dos). */
    while (bestLag > minLag * 2) {
      var halfLag = Math.round(bestLag / 2);
      var halfScore = Math.max(lagScores[halfLag - 1] || -Infinity,
        lagScores[halfLag] || -Infinity, lagScores[halfLag + 1] || -Infinity);
      if (halfScore >= bestScore * 0.82) { bestLag = halfLag; bestScore = halfScore; }
      else break;
    }
    var bpm = bestLag ? Math.round(60 / (bestLag * hopSec)) : 100;
    bpm = Math.max(50, Math.min(180, bpm));
    /* Onsets: picos de flujo sobre umbral adaptativo local. */
    var onsets = [];
    var minGapFrames = Math.max(4, Math.round(0.11 / hopSec));
    var lastOnsetFrame = -minGapFrames;
    for (var o = 2; o < frameCount - 2; o++) {
      var lo = Math.max(0, o - 40), hi = Math.min(frameCount, o + 40);
      var local = [];
      for (var q = lo; q < hi; q++) local.push(flux[q]);
      var threshold = medianOf(local) * 1.6 + 0.02;
      if (flux[o] > threshold && flux[o] >= flux[o - 1] && flux[o] >= flux[o + 1] &&
          o - lastOnsetFrame >= minGapFrames && frames[o].rms > 0.004) {
        lastOnsetFrame = o;
        onsets.push(describeOnset(frames[o].summary, o * hopSec, flux[o]));
      }
    }
    var maxStrength = onsets.reduce(function (s, x) { return Math.max(s, x.strength); }, 0) || 1;
    onsets.forEach(function (x) { x.strength = Math.round(x.strength / maxStrength * 1000) / 1000; });
    return { durationSec: Math.round(durationSec * 100) / 100, bpm: bpm,
             sampleRate: sampleRate, onsets: onsets };
  }
  function summarizeSpectrum(mags, sampleRate, frameSize) {
    var binHz = sampleRate / frameSize;
    var low = 0, mid = 0, high = 0, weighted = 0, total = 0;
    var chroma = new Array(12).fill(0);
    var peakBin = 1, peakMag = 0;
    for (var b = 1; b < mags.length; b++) {
      var freq = b * binHz, mag = mags[b];
      if (freq < 40 || freq > 12000) continue;
      total += mag; weighted += freq * mag;
      if (freq < 180) low += mag; else if (freq < 2500) mid += mag; else high += mag;
      if (freq >= 55 && freq <= 4200) {
        var midiFloat = 69 + 12 * Math.log2(freq / 440);
        var pc = ((Math.round(midiFloat) % 12) + 12) % 12;
        chroma[pc] += mag;
        if (mag > peakMag) { peakMag = mag; peakBin = b; }
      }
    }
    total = total || 1;
    var bestPc = 0;
    chroma.forEach(function (v, i) { if (v > chroma[bestPc]) bestPc = i; });
    var peakFreq = peakBin * binHz;
    var pitchMidi = foldMidiToRange(Math.round(69 + 12 * Math.log2(peakFreq / 440)), 60, 83);
    return { centroid: Math.round(weighted / total),
      low: Math.round(low / total * 1000) / 1000,
      mid: Math.round(mid / total * 1000) / 1000,
      high: Math.round(high / total * 1000) / 1000,
      pitchClass: bestPc, pitchMidi: pitchMidi };
  }
  function describeOnset(summary, time, strength) {
    return Object.assign({ time: Math.round(time * 1000) / 1000, strength: strength }, summary);
  }
  /* Análisis -> chart sincronizado con la reproducción (backing).
     density 0..1: rejilla + fuerza mínima. Pads clasifica por banda. */
  function chartFromAnalysis(analysis, opts) {
    opts = opts || {};
    var mode = opts.mode === "pads" ? "pads" : "keys";
    var density = opts.density == null ? 0.6 : Math.max(0, Math.min(1, opts.density));
    var bpm = opts.bpm || analysis.bpm || 100;
    var grid = density < 0.35 ? 1 : density < 0.65 ? 0.5 : 0.25;
    var minStrength = 0.55 - density * 0.45;
    var bySlot = {};
    (analysis.onsets || []).forEach(function (onset) {
      if (onset.strength < minStrength) return;
      var beat = Math.round((onset.time * bpm / 60) / grid) * grid;
      beat = Math.round(beat * 1000) / 1000;
      var value;
      if (mode === "keys") {
        value = onset.pitchMidi != null ? onset.pitchMidi : 60 + (onset.pitchClass || 0);
      } else if (onset.low >= 0.42) value = 12;          /* kick */
      else if (onset.high >= 0.45) value = onset.centroid > 6500 ? 6 : 14; /* hats */
      else if (onset.mid >= 0.5 && onset.centroid > 1600) value = 13;      /* caja */
      else if (onset.centroid < 500) value = 5;           /* tom grave */
      else if (onset.centroid < 1100) value = 4;          /* tom medio */
      else value = 15;                                     /* clap */
      var key = beat + ":" + value;
      if (!bySlot[key] || bySlot[key].strength < onset.strength) {
        bySlot[key] = { beat: beat, value: value, strength: onset.strength };
      }
    });
    var notes = Object.keys(bySlot).map(function (k) {
      return [bySlot[k].beat, bySlot[k].value];
    }).sort(function (a, b) { return a[0] - b[0] || a[1] - b[1]; });
    if (mode === "keys") notes = withDurations(notes);
    var totalBeats = Math.max(16, Math.ceil(((analysis.durationSec || 0) * bpm / 60) / 4) * 4);
    if (notes.length) {
      totalBeats = Math.max(totalBeats, Math.ceil((notes[notes.length - 1][0] + 1) / 4) * 4);
    }
    return { notes: notes, mode: mode, bpm: bpm, totalBeats: totalBeats,
      totalBars: totalBeats / 4,
      difficulty: difficultyFromDensity(notes.length / Math.max(1, totalBeats), 1) };
  }
  /* Tap recording: golpes grabados tocando encima -> chart propio. */
  function chartFromTapEvents(events, opts) {
    opts = opts || {};
    var bpm = opts.bpm || 100;
    var mode = opts.mode === "pads" ? "pads" : "keys";
    var grid = opts.grid || 0.25;
    var seen = {}, notes = [];
    (events || []).filter(function (ev) {
        return ev && isFinite(ev.time) && ev.time >= 0 && isFinite(ev.value);
      }).slice().sort(function (a, b) { return a.time - b.time; })
      .forEach(function (ev) {
        var beat = Math.round((ev.time * bpm / 60) / grid) * grid;
        beat = Math.round(beat * 1000) / 1000;
        var value = mode === "keys" ? foldMidiToRange(ev.value, 60, 83)
                                    : Math.max(0, Math.min(15, ev.value));
        var key = beat + ":" + value;
        if (seen[key]) return;
        seen[key] = true;
        var durBeats = ev.durationSec
          ? Math.max(0.2, Math.min(6, ev.durationSec * bpm / 60)) : null;
        notes.push(durBeats ? [beat, value, Math.round(durBeats * 1000) / 1000]
                            : [beat, value]);
      });
    notes.sort(function (a, b) { return a[0] - b[0] || a[1] - b[1]; });
    if (mode === "keys") notes = withDurations(notes);
    var totalBeats = notes.length
      ? Math.ceil((notes[notes.length - 1][0] + 1) / 4) * 4 : 16;
    return { notes: notes, mode: mode, bpm: bpm, totalBeats: totalBeats,
      totalBars: totalBeats / 4,
      difficulty: difficultyFromDensity(notes.length / totalBeats, 1) };
  }

  /* ============ v3: nada se mueve hasta t=0 ============
     La posición visual se congela en el inicio durante posición, vista
     previa y cuenta atrás; el movimiento empieza exactamente en t=0. */
  function frozenPos(posSec) {
    if (!isFinite(posSec)) return 0;
    return posSec < 0 ? 0 : posSec;
  }
  function keysNoteBottomY(noteTimeSec, posSec, hitY, leadSec) {
    var pos = frozenPos(posSec);
    return hitY - ((noteTimeSec - pos) / leadSec) * hitY;
  }
  function padsNoteX(noteTimeSec, posSec, playheadX, pxPerBeat, secPerBeat) {
    var pos = frozenPos(posSec);
    return playheadX + ((noteTimeSec - pos) / secPerBeat) * pxPerBeat;
  }

  /* ============ Música de acompañamiento: una canción por lección ============
     Cada lección Keys/Pads tiene su propia canción de fondo reconocible,
     no el mismo bucle por género. El género solo da el carácter de la
     batería (patrones de 16 pasos, propios, sin samples); la tonalidad,
     la progresión, el bajo y la melodía salen de una semilla determinista
     del id de la lección, así que la canción es distinta en cada lección
     y siempre la misma al volver a ella.

     Semilla: hash FNV-1a de 32 bits sobre el id (p. ej. "keys-7"):
     h = 0x811c9dc5; por cada carácter h ^= código; h *= 0x01000193
     (con Math.imul, aritmética de 32 bits). De la semilla se alimenta un
     PRNG mulberry32 para elegir progresión, bajo, melodía y adornos.

     Derechos: nada protegido ni grabaciones de terceros. Donde encaja
     (géneros melódicos) la melodía es un motivo de dominio público
     adaptado y transpuesto a la tonalidad de la lección:
       - «Oda a la Alegría», Beethoven, 1824: dominio público.
       - Canon en re, Pachelbel, c. 1694: dominio público (melodía y su
         progresión I–V–vi–iii–IV–I–IV–V de 8 compases).
       - «Estrellita dónde estás» («Ah! vous dirai-je maman»), melodía
         tradicional del s. XVIII: dominio público.
       - «Greensleeves», melodía tradicional inglesa (s. XVI): dominio
         público; aquí adaptada de 6/8 a 4/4.
     El resto de lecciones lleva melodía original generada por la semilla
     (frase con pregunta/respuesta y cierre en la tónica). Todo se
     sintetiza con WebAudio en el navegador: sin samples.

     En Keys la tonalidad se ajusta a las notas de la propia lección
     (mejor ajuste a escala mayor/menor natural, o su relativa) para que
     el acompañamiento no choque con tu piano, y la melodía va suave y
     por debajo del registro que tocas. En Pads la tonalidad es libre
     (de la semilla) y no suenan kick/caja/clap: hueco para tus golpes.
     Variación por paso: paso 1 arreglo simple (pulso, raíz, melodía a
     negras), paso 4 arreglo completo (batería entera, bajo, adornos y
     arpegio). Sincronizada con tempo y compases; pausa/salida la paran
     como hasta ahora (ver scheduleBacking en index.html). */
  var BACKING_PATTERNS = {
    "House":        {kick:[0,4,8,12], snare:[], clap:[4,12], hat:[2,6,10,14], openhat:[14],
                     bass:[0,10], roots:[0,0,-4,5], minor:true},
    "Techno":       {kick:[0,4,8,12], snare:[], clap:[], hat:[2,6,10,14], openhat:[],
                     bass:[2,6,10,14], roots:[0,0,0,3], minor:true},
    "Electrónica":  {kick:[0,8], snare:[4,12], clap:[], hat:[0,2,4,6,8,10,12,14], openhat:[14],
                     bass:[0,6,8,14], roots:[0,5,7,5], minor:false},
    "Hip-hop":      {kick:[0,7,10], snare:[4,12], clap:[], hat:[0,2,4,6,8,10,12,14], openhat:[],
                     bass:[0,10], roots:[0,0,3,5], minor:true},
    "Drum and bass":{kick:[0,10], snare:[4,12], clap:[], hat:[0,2,4,6,8,10,12,14], openhat:[6],
                     bass:[0,14], roots:[0,3,5,7], minor:true},
    "Funk":         {kick:[0,3,8,10], snare:[4,12], clap:[], hat:[0,2,4,6,8,10,12,14], openhat:[15],
                     bass:[0,3,6,10,12], roots:[0,0,5,3], minor:true},
    "Rock":         {kick:[0,8], snare:[4,12], clap:[], hat:[0,2,4,6,8,10,12,14], openhat:[],
                     bass:[0,4,8,12], roots:[0,7,5,7], minor:false},
    "Pop":          {kick:[0,8], snare:[4,12], clap:[12], hat:[2,6,10,14], openhat:[],
                     bass:[0,8], roots:[0,5,7,5], minor:false},
    "Ambient":      {kick:[0], snare:[], clap:[], hat:[8], openhat:[],
                     bass:[0], roots:[0,-4,5,0], minor:false},
    "Breakbeat":    {kick:[0,6,10], snare:[4,11,12], clap:[], hat:[0,2,4,6,8,10,12,14], openhat:[],
                     bass:[0,6,10], roots:[0,0,3,5], minor:true},
    "R&B":          {kick:[0,10], snare:[4,12], clap:[], hat:[0,4,8,12], openhat:[14],
                     bass:[0,10], roots:[0,5,7,5], minor:false},
    "Afrobeats":    {kick:[0,3,8,11], snare:[4,12], clap:[], hat:[0,2,4,6,8,10,12,14], openhat:[],
                     bass:[0,8], roots:[0,5,0,7], minor:false},
    "Latin":        {kick:[0,7,10], snare:[], clap:[3,6,10,12,14], hat:[0,2,4,6,8,10,12,14], openhat:[],
                     bass:[0,7,10], roots:[0,5,7,5], minor:false}
  };
  function backingPattern(genre) {
    return BACKING_PATTERNS[genre] || BACKING_PATTERNS["Pop"];
  }

  /* Hash FNV-1a de 32 bits: misma entrada, misma semilla, siempre. */
  function lessonSeed(lessonId) {
    var h = 0x811c9dc5, s = String(lessonId || "");
    for (var i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 0x01000193);
    }
    return h >>> 0;
  }
  /* PRNG mulberry32: rápido, determinista y suficiente para elegir notas. */
  function mulberry32(seed) {
    var a = seed >>> 0;
    return function () {
      a = (a + 0x6D2B79F5) >>> 0;
      var t = a;
      t = Math.imul(t ^ (t >>> 15), t | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  /* Motivos de dominio público (ver derechos arriba). notes:
     [paso absoluto de semicorchea desde el compás 1, semitonos desde la
     tónica, duración en pasos]. progression: raíces en semitonos desde
     la tónica y si cada acorde es menor. Adaptados al bucle de la
     lección (transposición y, en Greensleeves, compás 4/4). */
  var PUBLIC_DOMAIN_MOTIFS = [
    { name: "Oda a la Alegría (Beethoven, 1824)", minor: false,
      progression: { roots: [0, 5, 0, 7], minor: [false, false, false, false] },
      notes: [[0,4,4],[4,4,4],[8,5,4],[12,7,4], [16,7,4],[20,5,4],[24,4,4],[28,2,4],
              [32,0,4],[36,0,4],[40,2,4],[44,4,4], [48,4,6],[54,2,2],[56,2,8]] },
    { name: "Canon en re (Pachelbel, c. 1694)", minor: false,
      progression: { roots: [0, 7, 9, 4, 5, 0, 5, 7],
                     minor: [false, false, true, true, false, false, false, false] },
      notes: [[0,4,8],[8,2,8],[16,0,8],[24,-1,8],[32,-3,8],[40,-5,8],[48,-3,8],[56,-1,8],
              [64,0,8],[72,-1,8],[80,-3,8],[88,-5,8],[96,-7,8],[104,-8,8],[112,-7,8],[120,-10,8]] },
    { name: "Estrellita dónde estás (tradicional, s. XVIII)", minor: false,
      progression: { roots: [0, 5, 5, 0], minor: [false, false, false, false] },
      notes: [[0,0,4],[4,0,4],[8,7,4],[12,7,4], [16,9,4],[20,9,4],[24,7,8],
              [32,5,4],[36,5,4],[40,4,4],[44,4,4], [48,2,4],[52,2,4],[56,0,8]] },
    { name: "Greensleeves (tradicional inglesa, s. XVI)", minor: true,
      progression: { roots: [0, 8, 10, 4], minor: [true, false, false, false] },
      notes: [[0,0,4],[4,3,4],[8,5,4],[12,7,4], [16,8,8],[24,7,4],[28,5,4],
              [32,2,8],[40,-2,4],[44,0,4], [48,2,4],[52,3,4],[56,0,8]] }
  ];
  /* Géneros donde un motivo clásico reconocible encaja sin forzarlo. */
  var MOTIF_GENRES = { "Pop": 1, "Ambient": 1, "R&B": 1, "Rock": 1,
                       "Latin": 1, "Electrónica": 1 };

  var PROGRESSIONS = {
    major: [
      { roots: [0, 7, 9, 5], minor: [false, false, true, false] },  /* I V vi IV */
      { roots: [0, 9, 5, 7], minor: [false, true, false, false] },  /* I vi IV V */
      { roots: [9, 5, 0, 7], minor: [true, false, false, false] },  /* vi IV I V */
      { roots: [0, 5, 7, 5], minor: [false, false, false, false] }, /* I IV V IV */
      { roots: [2, 7, 0, 9], minor: [true, false, false, true] },   /* ii V I vi */
      { roots: [0, 4, 5, 7], minor: [false, true, false, false] }   /* I iii IV V */
    ],
    minor: [
      { roots: [0, 8, 3, 10], minor: [true, false, false, false] }, /* i VI III VII */
      { roots: [0, 5, 8, 7], minor: [true, true, false, false] },   /* i iv VI V */
      { roots: [0, 10, 8, 10], minor: [true, false, false, false] },/* i VII VI VII */
      { roots: [0, 5, 0, 7], minor: [true, true, true, false] },    /* i iv i V */
      { roots: [0, 3, 10, 7], minor: [true, false, false, false] }  /* i III VII V */
    ]
  };
  /* Plantillas de bajo por energía del género; la semilla elige una y
     luego varía intervalos (quinta/octava) y algún hueco por compás. */
  var BASS_TEMPLATES = {
    sparse: [[0], [0, 8], [0, 10], [0, 6]],
    mid: [[0, 8], [0, 6, 8], [0, 8, 10], [0, 4, 8, 12], [0, 3, 8, 10]],
    driving: [[0, 4, 8, 12], [0, 6, 8, 14], [2, 6, 10, 14], [0, 2, 8, 10], [0, 7, 8, 14]]
  };
  function bassEnergy(genre) {
    if (genre === "Ambient" || genre === "R&B") return "sparse";
    if (["House", "Techno", "Drum and bass", "Electrónica", "Breakbeat"].indexOf(genre) !== -1)
      return "driving";
    return "mid";
  }

  /* Tonalidad que mejor encaja con las notas de una lección Keys:
     escala mayor o menor natural con menos notas fuera (ponderado por
     duración). Devuelve {tonic: clase de altura 0-11, minor}. */
  function fitKeyForLesson(lesson) {
    var scales = [{ minor: false, steps: [0, 2, 4, 5, 7, 9, 11] },
                  { minor: true, steps: [0, 2, 3, 5, 7, 8, 10] }];
    var best = null;
    scales.forEach(function (sc) {
      for (var tonic = 0; tonic < 12; tonic++) {
        var out = 0, total = 0;
        lesson.notes.forEach(function (n) {
          var w = n[2] || 1, pc = ((n[1] - tonic) % 12 + 12) % 12;
          total += w;
          if (sc.steps.indexOf(pc) === -1) out += w;
        });
        var score = total ? out / total : 1;
        if (!best || score < best.score)
          best = { tonic: tonic, minor: sc.minor, score: score };
      }
    });
    return best;
  }

  /* Melodía original generada: frase de 4 compases a corcheas con
     pregunta/respuesta (el compás 3 retoma el ritmo del 1) y cierre en
     la tónica. En los pulsos fuertes la nota cae en tono del acorde. */
  function generatedMelody(rng, minor, progression, genre) {
    var scale = minor ? [0, 3, 5, 7, 10, 12, 15] : [0, 2, 4, 7, 9, 12, 14];
    var density = genre === "Ambient" ? 0.35 : genre === "R&B" ? 0.5 : 0.68;
    var notes = [], barRhythms = [], degree = 2 + Math.floor(rng() * 3);
    function chordTones(bar) {
      var root = progression.roots[bar % progression.roots.length];
      var third = progression.minor[bar % progression.roots.length] ? 3 : 4;
      return [root % 12, (root + third) % 12, (root + 7) % 12];
    }
    function snapToChord(bar, deg) {
      var tones = chordTones(bar), bestDeg = deg, bestDist = 99;
      scale.forEach(function (semi, i) {
        if (tones.indexOf(((semi % 12) + 12) % 12) === -1) return;
        if (Math.abs(i - deg) < bestDist) { bestDist = Math.abs(i - deg); bestDeg = i; }
      });
      return bestDeg;
    }
    for (var bar = 0; bar < 4; bar++) {
      var rhythm;
      if (bar === 2) rhythm = barRhythms[0].slice(); /* respuesta: mismo ritmo */
      else {
        rhythm = [];
        for (var slot = 0; slot < 8; slot++)
          if (slot === 0 || rng() < density) rhythm.push(slot * 2);
        if (bar === 3) rhythm = rhythm.filter(function (s) { return s < 8; });
      }
      barRhythms.push(rhythm);
      rhythm.forEach(function (step, i) {
        if (bar === 3 && i === rhythm.length - 1) return; /* el cierre va aparte */
        degree += Math.floor(rng() * 5) - 2;
        degree = Math.max(0, Math.min(scale.length - 1, degree));
        var deg = (step === 0 || step === 8) ? snapToChord(bar, degree) : degree;
        var next = rhythm[i + 1];
        notes.push({ bar: bar, step: step, semi: scale[deg],
                     durSteps: next !== undefined ? Math.min(4, next - step) : 4,
                     ornament: false });
      });
    }
    /* Cierre: tónica larga en la segunda mitad del compás 4. */
    notes.push({ bar: 3, step: 8, semi: 0, durSteps: 8, ornament: false });
    return notes;
  }

  var songCache = {};
  /* La canción de una lección: {seed, tonic, minor, motif, progression,
     bars, melody, bass, inversion, seventh, arpSteps, extraHat}.
     melody: [{bar, step, semi, durSteps, ornament}] con semi en
     semitonos desde la tónica. bass: [{bar, step, interval}] con
     interval en semitonos desde la raíz del acorde de ese compás. */
  function lessonSong(lessonId, genre, mode) {
    var cacheKey = lessonId + "|" + genre + "|" + mode;
    if (songCache[cacheKey]) return songCache[cacheKey];
    var seed = lessonSeed(lessonId), rng = mulberry32(seed);
    var pattern = backingPattern(genre);
    /* Motivo de dominio público en ~2 de cada 3 lecciones melódicas. */
    var motif = (MOTIF_GENRES[genre] && seed % 3 !== 2)
      ? PUBLIC_DOMAIN_MOTIFS[seed % PUBLIC_DOMAIN_MOTIFS.length] : null;
    var minor = motif ? motif.minor : rng() < (pattern.minor ? 0.75 : 0.3);
    var tonic;
    var lesson = LESSON_BY_ID[lessonId];
    if (mode === "keys" && lesson) {
      var fit = fitKeyForLesson(lesson);
      /* Misma colección de notas que la lección; si el modo elegido es
         el contrario, se usa la relativa mayor/menor. */
      tonic = fit.minor === minor ? fit.tonic
        : (fit.tonic + (minor ? 9 : 3)) % 12;
    } else {
      tonic = Math.floor(rng() * 12);
    }
    var progression = motif ? motif.progression
      : PROGRESSIONS[minor ? "minor" : "major"][
          Math.floor(rng() * PROGRESSIONS[minor ? "minor" : "major"].length)];
    var bars = progression.roots.length;

    var melody;
    if (motif) {
      melody = motif.notes.map(function (n) {
        return { bar: Math.floor(n[0] / 16), step: n[0] % 16, semi: n[1],
                 durSteps: n[2], ornament: false };
      });
      /* Dos notas de paso propias (solo paso 4): adaptación reconocible
         pero no idéntica entre lecciones con el mismo motivo. */
      var longNotes = melody.filter(function (n) { return n.durSteps >= 4; });
      for (var o = 0; o < 2 && longNotes.length; o++) {
        var host = longNotes[Math.floor(rng() * longNotes.length)];
        melody.push({ bar: host.bar, step: Math.min(14, host.step + host.durSteps - 2),
                      semi: host.semi + (rng() < 0.5 ? 2 : -2), durSteps: 2,
                      ornament: true });
      }
    } else {
      melody = generatedMelody(rng, minor, progression, genre);
    }

    var templates = BASS_TEMPLATES[bassEnergy(genre)];
    var bassSteps = templates[Math.floor(rng() * templates.length)];
    var bass = [];
    for (var bar = 0; bar < bars; bar++) {
      bassSteps.forEach(function (step, i) {
        if (step !== 0 && rng() < 0.15) return; /* hueco propio por compás */
        var interval = 0;
        if (step >= 10 && rng() < 0.35) interval = 7;       /* quinta */
        else if (i === bassSteps.length - 1 && step >= 8 && rng() < 0.25) interval = 12;
        bass.push({ bar: bar, step: step, interval: interval });
      });
      if (!bass.some(function (b) { return b.bar === bar; }))
        bass.push({ bar: bar, step: 0, interval: 0 });
    }

    var arpSteps = [2, 6, 10, 14].filter(function () { return rng() < 0.75; });
    if (arpSteps.length < 2) arpSteps = [2, 10];
    var song = {
      seed: seed, tonic: tonic, minor: minor,
      motif: motif ? motif.name : null,
      progression: progression, bars: bars, melody: melody, bass: bass,
      inversion: Math.floor(rng() * 3), seventh: rng() < 0.4,
      arpSteps: arpSteps,
      extraHat: [1, 3, 5, 9, 11, 13][Math.floor(rng() * 6)]
    };
    songCache[cacheKey] = song;
    return song;
  }

  /* Eventos de un compás: [{step:0-15, type, midi?, durSteps}].
     Con lessonId suena la canción de esa lección en el paso dado
     (1 simple -> 4 completo). Sin lessonId, el bucle por género de
     siempre (compatibilidad). */
  function backingEventsForBar(genre, mode, barIndex, lessonId, step) {
    var pattern = backingPattern(genre);
    var events = [];
    function addSteps(steps, type) {
      (steps || []).forEach(function (s) { events.push({ step: s, type: type }); });
    }
    if (!lessonId) {
      var root0 = pattern.roots[((barIndex % 4) + 4) % 4];
      if (mode === "pads") {
        addSteps(pattern.hat.filter(function (s) { return s % 4 === 2; }), "hat");
      } else {
        addSteps(pattern.kick, "kick"); addSteps(pattern.snare, "snare");
        addSteps(pattern.clap, "clap"); addSteps(pattern.hat, "hat");
        addSteps(pattern.openhat, "openhat");
      }
      pattern.bass.forEach(function (s) {
        events.push({ step: s, type: "bass", midi: 36 + root0, durSteps: 3 });
      });
      var third0 = pattern.minor ? 3 : 4;
      [0, third0, 7].forEach(function (interval) {
        events.push({ step: 0, type: "chord", midi: 57 + root0 + interval, durSteps: 16 });
      });
      return events.sort(function (a, b) { return a.step - b.step; });
    }

    var level = Math.max(1, Math.min(4, Math.round(step) || 4));
    var song = lessonSong(lessonId, genre, mode);
    var bar = ((barIndex % song.bars) + song.bars) % song.bars;
    var chordRoot = song.progression.roots[bar];
    var chordMinor = song.progression.minor[bar];
    var third = chordMinor ? 3 : 4;
    var chordPc = ((song.tonic + chordRoot) % 12 + 12) % 12;

    /* Batería del género, creciendo con el paso. En Pads nunca
       kick/caja/clap: solo hat suave en contratiempo. */
    if (mode === "pads") {
      if (level >= 2)
        addSteps(pattern.hat.filter(function (s) { return s % 4 === 2; }), "hat");
      else if (pattern.hat.indexOf(2) !== -1) addSteps([2], "hat");
    } else if (level === 1) {
      addSteps(pattern.kick.filter(function (s) { return s === 0; }), "kick");
    } else if (level === 2) {
      addSteps(pattern.kick, "kick"); addSteps(pattern.snare, "snare");
      addSteps(pattern.clap, "clap");
      addSteps(pattern.hat.filter(function (s) { return s % 4 === 2; }), "hat");
    } else {
      addSteps(pattern.kick, "kick"); addSteps(pattern.snare, "snare");
      addSteps(pattern.clap, "clap"); addSteps(pattern.hat, "hat");
      if (level >= 4) {
        addSteps(pattern.openhat, "openhat");
        if (pattern.hat.indexOf(song.extraHat) === -1)
          addSteps([song.extraHat], "hat"); /* golpe propio de la lección */
      }
    }

    /* Bajo de la canción sobre la raíz del acorde del compás. */
    song.bass.filter(function (b) { return b.bar === bar; }).forEach(function (b, i) {
      if (level === 1 && b.step !== 0) return;
      if (level === 2 && i > 1 && b.step % 8 !== 0) return;
      events.push({ step: b.step, type: "bass",
                    midi: 36 + ((chordPc + b.interval) % 12), durSteps: 3 });
    });

    /* Acorde en bloque (inversión propia; séptima solo en paso 4). */
    var chordBase = 48 + chordPc;
    var tones = [0, third, 7];
    for (var inv = 0; inv < song.inversion; inv++) tones.push(tones.shift() + 12);
    if (level === 1) tones = [0, 7];
    tones.forEach(function (interval) {
      events.push({ step: 0, type: "chord", midi: chordBase + interval, durSteps: 16 });
    });
    if (level >= 4 && song.seventh)
      events.push({ step: 0, type: "chord",
                    midi: chordBase + (chordMinor ? 10 : 11), durSteps: 16 });

    /* Melodía: en Keys suave y bajo tu registro; en Pads más presente. */
    var melodyBase = 53 + song.tonic;
    if (melodyBase > 59) melodyBase -= 12;
    if (mode === "pads") melodyBase += 7;
    song.melody.filter(function (n) { return n.bar === bar; }).forEach(function (n) {
      if (n.ornament && level < 4) return;
      if (level === 1 && n.step % 4 !== 0) return;
      if (level === 2 && n.step % 4 !== 0 && n.durSteps < 4) return;
      events.push({ step: n.step, type: "melody", midi: melodyBase + n.semi,
                    durSteps: n.durSteps });
    });

    /* Arpegio del acorde, solo en el arreglo completo (paso 4). */
    if (level >= 4) {
      var arpTones = [0, third, 7, 12];
      song.arpSteps.forEach(function (s, i) {
        events.push({ step: s, type: "arp",
                      midi: chordBase + 12 + arpTones[i % arpTones.length],
                      durSteps: 2 });
      });
    }
    return events.sort(function (a, b) { return a.step - b.step; });
  }

  /* Paso que toca en una lección: el primero sin completar (estrellas>=1);
     lección nueva = Paso 1; los 4 completos = Paso 4. stars: [s1,s2,s3,s4]. */
  function nextStepForStars(stars) {
    for (var i = 0; i < 4; i++) if (!((stars || [])[i] >= 1)) return i + 1;
    return 4;
  }

  /* ============ Reproductor/resultados/inicio (nivel de referencia) ============
     Identidad Ritmia propia: mismos datos reales, presentación nueva.
     Todo esto es puro y testeable sin DOM. */

  /* Sonido de cada pad 0..15 (mismo orden que la rejilla de la web/app).
     El timeline Pads lleva UN carril por sonido: Kick y Kick 2 comparten
     carril «Kick» y la mini-rejilla del carril marca qué pads lo tocan. */
  var PAD_SOUND_BY_INDEX = ["shaker","perc","tom","clap","tom","tom","openhat","perc",
    "kick","snare","hat","clap","kick","snare","hat","clap"];
  var PAD_SOUND_LABELS = {kick:"Kick", snare:"Caja", hat:"Hat", openhat:"Hat abierto",
    clap:"Clap", tom:"Toms", shaker:"Shaker", perc:"Percusión"};
  var PAD_SOUND_ORDER = ["openhat","hat","shaker","perc","clap","snare","tom","kick"];
  function padLanesFor(values) {
    var bySound = {};
    (values || []).forEach(function (v) {
      var pad = Math.round(Number(v));
      if (!(pad >= 0 && pad <= 15)) return;
      var sound = PAD_SOUND_BY_INDEX[pad];
      if (!bySound[sound]) bySound[sound] = [];
      if (bySound[sound].indexOf(pad) === -1) bySound[sound].push(pad);
    });
    var lanes = PAD_SOUND_ORDER.filter(function (s) { return bySound[s]; })
      .map(function (s) {
        return { sound: s, label: PAD_SOUND_LABELS[s],
                 pads: bySound[s].slice().sort(function (a, b) { return a - b; }) };
      });
    if (!lanes.length) {
      return ["hat","clap","snare","kick"].map(function (s) {
        return { sound: s, label: PAD_SOUND_LABELS[s],
                 pads: [PAD_SOUND_BY_INDEX.lastIndexOf(s)] };
      });
    }
    return lanes;
  }
  function laneIndexForPad(lanes, pad) {
    var sound = PAD_SOUND_BY_INDEX[pad];
    for (var i = 0; i < lanes.length; i++) if (lanes[i].sound === sound) return i;
    return lanes.length - 1;
  }

  /* Minimapa superior: un punto por nota con su estado y la ventana de
     lo que se ve en el timeline ahora mismo (fracciones 0..1). */
  function minimapDots(notes, totalBeats) {
    var total = Number(totalBeats) > 0 ? Number(totalBeats) : 16;
    return (notes || []).map(function (n) {
      var beat = n.beat != null ? n.beat : (n.originalBeat != null ? n.originalBeat : 0);
      var state = n.judged && n.result && n.result !== "preview" ? n.result : "pending";
      if (["perfect","early","late","miss","pending"].indexOf(state) === -1) state = "pending";
      return { x: Math.max(0, Math.min(1, beat / total)), state: state };
    });
  }
  function minimapWindow(posBeats, totalBeats, visibleBeats) {
    var total = Number(totalBeats) > 0 ? Number(totalBeats) : 16;
    var visible = Number(visibleBeats) > 0 ? Number(visibleBeats) : 8;
    var pos = Math.max(0, Number(posBeats) || 0);
    /* La ventana empieza un poco antes del playhead (lo ya tocado se ve). */
    var start = Math.max(0, Math.min(total - visible, pos - visible * 0.28));
    if (total <= visible) start = 0;
    return { start: start / total, end: Math.min(1, (start + visible) / total) };
  }

  /* Aviso de mitad: una sola vez por pasada, sin bloquear el juego. */
  function createHalfwayTracker(totalBeats) {
    var total = Number(totalBeats) || 0, shown = false;
    return {
      update: function (posBeats) {
        if (shown || total <= 0) return false;
        if (Number(posBeats) >= total / 2) { shown = true; return true; }
        return false;
      },
      reset: function (newTotal) {
        shown = false;
        if (newTotal != null) total = Number(newTotal) || 0;
      },
      get shown() { return shown; }
    };
  }

  function starsForAccuracy(accuracyPct) {
    var a = isFinite(accuracyPct) ? accuracyPct : 0;
    return a >= 90 ? 3 : a >= 70 ? 2 : a >= 45 ? 1 : 0;
  }

  /* Insignias de resultados por métricas reales de ESTA pasada.
     earned solo si el dato lo sostiene; el texto enseña el dato. */
  function resultBadges(metrics) {
    var m = metrics || {};
    var total = Math.max(0, Math.round(m.total || 0));
    var perfect = Math.max(0, Math.round(m.perfect || 0));
    var early = Math.max(0, Math.round(m.early || 0));
    var late = Math.max(0, Math.round(m.late || 0));
    var miss = Math.max(0, Math.round(m.miss || 0));
    var maxCombo = Math.max(0, Math.round(m.maxCombo || 0));
    var accuracy = isFinite(m.accuracy) ? m.accuracy : 0;
    var perfectPct = total ? Math.round(perfect / total * 100) : 0;
    return [
      { id: "preciso", name: "Preciso",
        earned: total > 0 && (accuracy >= 85 || perfectPct >= 60),
        detail: perfectPct + " % a tiempo" },
      { id: "constante", name: "Constante",
        earned: total >= 8 && miss === 0,
        detail: miss === 0 ? "sin fallos" : miss + (miss === 1 ? " fallo" : " fallos") },
      { id: "combo", name: "Combo",
        earned: maxCombo >= 16 || (total > 0 && maxCombo >= Math.ceil(total / 2) && maxCombo >= 8),
        detail: "combo máx. ×" + maxCombo },
      { id: "ritmo", name: "Ritmo",
        earned: total > 0 && accuracy >= 70 && Math.abs(early - late) <= 2,
        detail: early + " adelantadas · " + late + " tardes" }
    ];
  }
  function resultsBreakdown(counts) {
    var c = counts || {};
    var rows = [
      { id: "perfect", label: "A tiempo", value: Math.max(0, Math.round(c.perfect || 0)) },
      { id: "early", label: "Adelantado", value: Math.max(0, Math.round(c.early || 0)) },
      { id: "late", label: "Tarde", value: Math.max(0, Math.round(c.late || 0)) },
      { id: "miss", label: "Fallos", value: Math.max(0, Math.round(c.miss || 0)) }
    ];
    var total = rows.reduce(function (s, r) { return s + r.value; }, 0);
    rows.forEach(function (r) { r.pct = total ? Math.round(r.value / total * 100) : 0; });
    return { rows: rows, total: total };
  }

  function lessonDurationSec(lesson) {
    if (!lesson || !(lesson.bpm > 0)) return 0;
    return Math.round((lesson.totalBeats || 16) * 60 / lesson.bpm);
  }

  /* Onboarding de primera vez: nivel + intereses, saltable, y nunca
     bloquea a quien ya tiene progreso (perfil existente = no se enseña). */
  var ONBOARDING_LEVELS = ["principiante", "algo", "avanzado"];
  function normalizeOnboarding(saved) {
    var out = { done: false, skipped: false, level: "", instrument: "", genres: [] };
    if (!saved || typeof saved !== "object" || Array.isArray(saved)) return out;
    out.done = !!saved.done;
    out.skipped = !!saved.skipped;
    out.level = ONBOARDING_LEVELS.indexOf(saved.level) !== -1 ? saved.level : "";
    out.instrument = ["keys", "pads", "ambos"].indexOf(saved.instrument) !== -1
      ? saved.instrument : "";
    out.genres = Array.isArray(saved.genres)
      ? saved.genres.filter(function (g) { return GENRES.indexOf(g) !== -1; }).slice(0, 4)
      : [];
    return out;
  }
  function hasExistingProfile(progress) {
    if (!progress || typeof progress !== "object") return false;
    if ((Number(progress.xp) || 0) > 0) return true;
    var lessons = progress.lessons || {};
    var played = Object.keys(lessons).some(function (id) {
      var lp = lessons[id] || {};
      return (lp.plays || 0) > 0 || lessonStars(lp) > 0;
    });
    if (played) return true;
    return Object.keys(cleanDays(progress.days)).length > 0;
  }
  function shouldShowOnboarding(progress) {
    if (!progress || typeof progress !== "object") return true;
    if (normalizeOnboarding(progress.onboarding).done) return false;
    return !hasExistingProfile(progress);
  }
  function onboardingRecommendation(answers, lessons) {
    var a = normalizeOnboarding(Object.assign({ done: true }, answers || {}));
    var list = (lessons || ALL_LESSONS).slice();
    var maxDiff = a.level === "avanzado" ? 4 : a.level === "algo" ? 3 : 2;
    var scored = list.map(function (l) {
      var score = 0;
      if (a.instrument && a.instrument !== "ambos" && l.mode === a.instrument) score += 4;
      if (a.genres.indexOf(l.genre) !== -1) score += 3;
      if (l.diff <= maxDiff) score += 2 - Math.abs(maxDiff - l.diff) * 0.4;
      else score -= (l.diff - maxDiff) * 2;
      return { lesson: l, score: score };
    }).sort(function (x, y) { return y.score - x.score; });
    return scored.length ? scored[0].lesson.id : null;
  }

  /* Sesión de hoy: 3 tarjetas con papel distinto y datos reales.
     1) Seguir donde ibas (en curso sin dominar) o primera pendiente.
     2) De tus intereses (género/instrumento del onboarding) sin repetir.
     3) Reto: una de nivel alto aún sin 3 estrellas. */
  function todaySession(lessons, lessonsProgress, opts) {
    var list = (lessons || ALL_LESSONS).slice();
    var prog = lessonsProgress || {};
    var o = opts || {};
    var interests = Array.isArray(o.genres) ? o.genres : [];
    var picked = [], used = {};
    function take(lesson, role, reason) {
      if (!lesson || used[lesson.id]) return false;
      used[lesson.id] = true;
      picked.push({ lessonId: lesson.id, role: role, reason: reason });
      return true;
    }
    var inProgress = list.filter(function (l) {
      var lp = prog[l.id] || {};
      return (lp.plays || 0) > 0 && lessonStars(lp) < 3;
    }).sort(function (a, b) { return a.diff - b.diff; });
    var pending = list.filter(function (l) { return lessonStars(prog[l.id]) < 1; });
    take(inProgress[0] || pending[0] || list[0], "seguir",
      inProgress[0] ? "Sigue donde ibas" : "Tu siguiente lección");
    var interestPick = list.filter(function (l) {
      return !used[l.id] && lessonStars(prog[l.id]) < 3 &&
        (interests.indexOf(l.genre) !== -1 ||
         (o.instrument && o.instrument !== "ambos" && l.mode === o.instrument));
    }).sort(function (a, b) { return a.diff - b.diff; })[0];
    take(interestPick || pending.filter(function (l) { return !used[l.id]; })[0],
      "interes", interestPick ? "De tus intereses" : "Para descubrir");
    var challenge = list.filter(function (l) {
      return !used[l.id] && l.diff >= 4 && lessonStars(prog[l.id]) < 3;
    }).sort(function (a, b) { return b.diff - a.diff || b.bpm - a.bpm; })[0];
    take(challenge || list.filter(function (l) { return !used[l.id]; })
      .sort(function (a, b) { return b.diff - a.diff; })[0],
      "reto", "Reto del día");
    return picked.slice(0, 3);
  }
  function weeklyChallenge(days, goalMin, todayKey) {
    var week = weekStatus(days, goalMin, todayKey);
    var minutes = week.days.reduce(function (s, d) { return s + d.minutes; }, 0);
    return {
      metDays: week.metDays, needed: week.needed, achieved: week.achieved,
      minutes: Math.round(minutes * 10) / 10,
      pct: Math.min(100, Math.round(week.metDays / week.needed * 100)),
      label: week.achieved
        ? "Reto semanal cumplido: " + week.metDays + " días con objetivo."
        : "Cumple tu objetivo " + week.needed + " días esta semana (" +
          week.metDays + " de " + week.needed + ")."
    };
  }

  /* Ruta de curso: nodos en serpiente con estado real por lección. */
  function coursePath(course, lessonsProgress) {
    var prog = lessonsProgress || {};
    var nextId = nextRecommendedLesson(course, prog);
    return course.lessonIds.map(function (id, i) {
      var lp = prog[id] || {};
      var stars = lessonStars(lp);
      return {
        lessonId: id, index: i, stars: stars,
        state: stars >= 1 ? "done" : id === nextId ? "next" :
          (lp.plays || 0) > 0 ? "in-progress" : "pending",
        side: i % 2 === 0 ? "left" : "right"
      };
    });
  }
  /* Desglose de estrellas del catálogo para Estadísticas (barras). */
  function starBreakdown(lessons, lessonsProgress) {
    var prog = lessonsProgress || {};
    var counts = { 0: 0, 1: 0, 2: 0, 3: 0 }, totalStars = 0;
    (lessons || ALL_LESSONS).forEach(function (l) {
      var s = lessonStars(prog[l.id]);
      counts[s]++; totalStars += s;
    });
    var total = (lessons || ALL_LESSONS).length;
    return {
      rows: [3, 2, 1, 0].map(function (s) {
        return { stars: s, lessons: counts[s],
                 pct: total ? Math.round(counts[s] / total * 100) : 0 };
      }),
      totalStars: totalStars, maxStars: total * 3, totalLessons: total
    };
  }

  var api = {
    PERFECT_MS: PERFECT_MS, HIT_MS: HIT_MS,
    classifyTiming: classifyTiming, pointsFor: pointsFor,
    WRONG_PRESS_POINTS: WRONG_PRESS_POINTS, normalizeProgress: normalizeProgress,
    cleanDays: cleanDays, lessonStars: lessonStars,
    buildReview: buildReview, adviceFor: adviceFor,
    nextAutoBpm: nextAutoBpm, clampLoop: clampLoop, loopNotes: loopNotes,
    createWaitMode: createWaitMode,
    stepNotes: stepNotes, STEP_NAMES: STEP_NAMES, nextStepForStars: nextStepForStars,
    PAD_SOUND_BY_INDEX: PAD_SOUND_BY_INDEX, PAD_SOUND_LABELS: PAD_SOUND_LABELS,
    padLanesFor: padLanesFor, laneIndexForPad: laneIndexForPad,
    minimapDots: minimapDots, minimapWindow: minimapWindow,
    createHalfwayTracker: createHalfwayTracker, starsForAccuracy: starsForAccuracy,
    resultBadges: resultBadges, resultsBreakdown: resultsBreakdown,
    lessonDurationSec: lessonDurationSec,
    normalizeOnboarding: normalizeOnboarding, hasExistingProfile: hasExistingProfile,
    shouldShowOnboarding: shouldShowOnboarding,
    onboardingRecommendation: onboardingRecommendation,
    todaySession: todaySession, weeklyChallenge: weeklyChallenge,
    coursePath: coursePath, starBreakdown: starBreakdown,
    dateKey: dateKey, addPracticeTime: addPracticeTime, goalMet: goalMet,
    streak: streak, weekStatus: weekStatus, calendarMonth: calendarMonth,
    lessonDone: lessonDone, courseProgress: courseProgress,
    nextRecommendedLesson: nextRecommendedLesson,
    estimatedCourseMinutes: estimatedCourseMinutes,
    filterLessons: filterLessons, consistencyRank: consistencyRank, RANKS: RANKS,
    gradeFor: gradeFor, normalizeText: normalizeText, searchLessons: searchLessons,
    medianOf: medianOf, calibrationOffset: calibrationOffset,
    correctedDelta: correctedDelta, timingLabelEs: timingLabelEs,
    DEVICE_PROFILES: DEVICE_PROFILES, detectDeviceProfile: detectDeviceProfile,
    GM_PAD_MAP: GM_PAD_MAP, gmPadForNote: gmPadForNote,
    buildPadMapForProfile: buildPadMapForProfile,
    deducePadMapFromCorners: deducePadMapFromCorners,
    foldMidiToRange: foldMidiToRange,
    parseMediaLink: parseMediaLink,
    parseMidiFile: parseMidiFile, midiChartFromTrack: midiChartFromTrack,
    difficultyFromDensity: difficultyFromDensity,
    frozenPos: frozenPos, keysNoteBottomY: keysNoteBottomY, padsNoteX: padsNoteX,
    BACKING_PATTERNS: BACKING_PATTERNS, backingPattern: backingPattern,
    backingEventsForBar: backingEventsForBar,
    lessonSeed: lessonSeed, lessonSong: lessonSong,
    PUBLIC_DOMAIN_MOTIFS: PUBLIC_DOMAIN_MOTIFS,
    deriveDurations: deriveDurations, withDurations: withDurations,
    analyzeAudio: analyzeAudio, chartFromAnalysis: chartFromAnalysis,
    chartFromTapEvents: chartFromTapEvents,
    GENRES: GENRES, GENRE_ART: GENRE_ART, KEYS_LESSONS: KEYS_LESSONS,
    PADS_LESSONS: PADS_LESSONS, ALL_LESSONS: ALL_LESSONS,
    LESSON_BY_ID: LESSON_BY_ID, COURSES: COURSES
  };
  global.RitmiaLogic = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof window !== "undefined" ? window : globalThis);
