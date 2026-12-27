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
  function finalizeLesson(l, mode) {
    l.mode = mode;
    l.notes.sort(function (a, b) { return a[0] - b[0] || a[1] - b[1]; });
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
    filterLessons: filterLessons, consistencyRank: consistencyRank, RANKS: RANKS,
    gradeFor: gradeFor, normalizeText: normalizeText, searchLessons: searchLessons,
    GENRES: GENRES, GENRE_ART: GENRE_ART, KEYS_LESSONS: KEYS_LESSONS,
    PADS_LESSONS: PADS_LESSONS, ALL_LESSONS: ALL_LESSONS,
    LESSON_BY_ID: LESSON_BY_ID, COURSES: COURSES
  };
  global.RitmiaLogic = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof window !== "undefined" ? window : globalThis);
