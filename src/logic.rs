//! Lógica pura y testeable: revisión, Auto BPM, Set Loop, Wait Mode,
//! objetivo diario/semanal, pasos de lección, cursos y rangos.

use crate::lessons::{Event, Lesson, Mode};
use crate::scoring::{judge, Judgement};
use std::collections::HashMap;

// ---------- Revisión nota a nota ----------

#[derive(Clone, Debug)]
pub struct ReviewNote {
    pub beat: f32,
    pub bar: u32,
    pub target: u8,
    pub judgement: Judgement,
    /// Desviación en ms (negativo = temprano). None = fallo (no tocada).
    pub delta_ms: Option<f32>,
}

pub fn bar_of(beat: f32) -> u32 {
    (beat / 4.0).floor().max(0.0) as u32
}

pub fn classify_review(delta_ms: Option<f32>) -> Judgement {
    match delta_ms {
        Some(d) => judge(d),
        None => Judgement::Miss,
    }
}

/// Compases inconsistentes: precisión del compás < 70% o >= 2 fallos.
pub fn inconsistent_bars(notes: &[ReviewNote]) -> Vec<u32> {
    let mut by_bar: HashMap<u32, (u32, u32, u32)> = HashMap::new(); // (buenas, total, fallos)
    for n in notes {
        let e = by_bar.entry(n.bar).or_insert((0, 0, 0));
        e.1 += 1;
        match n.judgement {
            Judgement::Perfect => e.0 += 2,
            Judgement::Early | Judgement::Late => e.0 += 1,
            Judgement::Miss => e.2 += 1,
        }
    }
    let mut bars: Vec<u32> = by_bar
        .into_iter()
        .filter(|(_, (good, total, misses))| {
            *misses >= 2 || (*good as f32 / (*total as f32 * 2.0)) < 0.70
        })
        .map(|(bar, _)| bar)
        .collect();
    bars.sort_unstable();
    bars
}

/// Consejo «qué mejorar» derivado de los datos de la actuación.
pub fn advice(notes: &[ReviewNote], mode: Mode, wrong: u32) -> String {
    if notes.is_empty() {
        return "Toca una lección completa para recibir un consejo.".into();
    }
    let early = notes.iter().filter(|n| n.judgement == Judgement::Early).count();
    let late = notes.iter().filter(|n| n.judgement == Judgement::Late).count();
    let miss = notes.iter().filter(|n| n.judgement == Judgement::Miss).count();
    let perfect = notes.iter().filter(|n| n.judgement == Judgement::Perfect).count();
    let total = notes.len();
    if perfect as f32 / total as f32 >= 0.9 {
        return "Casi perfecto. Sube el tempo en Práctica o pasa a la siguiente lección.".into();
    }
    // Objetivo con más fallos.
    let mut fails_by_target: HashMap<u8, u32> = HashMap::new();
    for n in notes.iter().filter(|n| n.judgement == Judgement::Miss) {
        *fails_by_target.entry(n.target).or_insert(0) += 1;
    }
    let worst = fails_by_target.iter().max_by_key(|(_, c)| *c);
    let bars = inconsistent_bars(notes);
    let mut tips: Vec<String> = Vec::new();
    if late > early * 2 && late >= 3 {
        tips.push("Predominan las notas tardes (moradas): anticipa el golpe, piensa en el pulso anterior. Si te pasa siempre, sube el desfase de calibración en Ajustes.".into());
    } else if early > late * 2 && early >= 3 {
        tips.push("Predominan las notas adelantadas (naranjas): espera al pulso, no te lances. Practica con el metrónomo a corcheas.".into());
    }
    if let Some((target, count)) = worst {
        if *count >= 2 {
            let name = match mode {
                Mode::Keys => crate::lessons::note_name(*target),
                Mode::Pads => format!("pad {} ({})", target + 1, crate::lessons::pad_sound_name(*target)),
            };
            tips.push(format!("Se te escapa {name} ({count} fallos): aíslalo en Práctica con Set Loop."));
        }
    }
    if let Some(bar) = bars.first() {
        tips.push(format!(
            "El compás {} es el más inconsistente: usa «Practicar esta sección» en la revisión.",
            bar + 1
        ));
    }
    if wrong >= 3 {
        tips.push("Hubo notas equivocadas: baja el BPM en Práctica o activa Wait Mode para aprender la secuencia sin presión.".into());
    }
    if miss > total / 3 {
        tips.push("Muchos fallos: prueba el paso 1 de la lección o Wait Mode hasta memorizar el patrón.".into());
    }
    if tips.is_empty() {
        tips.push("Buen trabajo. Repite buscando más verdes: la constancia diaria sube tu rango Estrella Ritmia.".into());
    }
    tips.join(" ")
}

// ---------- Auto BPM ----------

#[derive(Clone, Copy, Debug)]
pub struct AutoBpm {
    pub current: f32,
    pub target: f32,
    pub enabled: bool,
}

impl AutoBpm {
    /// Empieza bajo (70% del objetivo, redondeado a 5) y sube de 10 en 10.
    pub fn new(target: f32) -> Self {
        // Objetivo saneado: el slider de Práctica llega a 200 BPM; un
        // chart a 240 o un bpm corrupto no debe dejar el Auto BPM
        // persiguiendo un objetivo inalcanzable.
        let target = if target.is_finite() { target.clamp(40.0, 200.0) } else { 80.0 };
        let start = ((target * 0.7) / 5.0).round() * 5.0;
        Self { current: start.max(40.0).min(target), target, enabled: true }
    }

    /// Al terminar una vuelta/sección: sube +10 solo con buena precisión
    /// (>= 80%) y nunca pasa del objetivo. Devuelve true si subió.
    pub fn on_section_end(&mut self, precision_pct: f32) -> bool {
        if !self.enabled || precision_pct < 80.0 || self.current >= self.target {
            return false;
        }
        self.current = (self.current + 10.0).min(self.target);
        true
    }

    pub fn reached_target(&self) -> bool {
        self.current >= self.target
    }
}

// ---------- Set Loop por compases ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopRange {
    pub start_bar: u32,
    pub end_bar: u32, // exclusivo
}

impl LoopRange {
    pub fn new(start_bar: u32, end_bar: u32) -> Self {
        let end = end_bar.max(start_bar + 1);
        Self { start_bar, end_bar: end }
    }
    pub fn start_beat(&self) -> f32 {
        self.start_bar as f32 * 4.0
    }
    pub fn end_beat(&self) -> f32 {
        self.end_bar as f32 * 4.0
    }
    pub fn contains_beat(&self, beat: f32) -> bool {
        beat >= self.start_beat() && beat < self.end_beat()
    }
    /// Si el tiempo alcanzó el fin, devuelve el beat al que saltar.
    pub fn wrap(&self, beats: f32) -> Option<f32> {
        if beats >= self.end_beat() {
            Some(self.start_beat())
        } else {
            None
        }
    }
}

// ---------- Wait Mode ----------

/// La secuencia espera en cada nota requerida hasta tocar la correcta.
#[derive(Clone, Debug)]
pub struct WaitMode {
    pub targets: Vec<u8>,
    pub index: usize,
}

impl WaitMode {
    pub fn new(targets: Vec<u8>) -> Self {
        Self { targets, index: 0 }
    }
    pub fn current_target(&self) -> Option<u8> {
        self.targets.get(self.index).copied()
    }
    pub fn finished(&self) -> bool {
        self.index >= self.targets.len()
    }
    /// Solo avanza con la nota correcta. Devuelve true si avanzó.
    pub fn on_input(&mut self, target: u8) -> bool {
        if self.current_target() == Some(target) {
            self.index += 1;
            true
        } else {
            false
        }
    }
}

// ---------- Objetivo diario / semanal / racha ----------

/// Minutos practicados en un día (mapa día->segundos).
pub fn minutes_on(practice_secs: &HashMap<String, u64>, day: i64) -> f32 {
    practice_secs.get(&day.to_string()).copied().unwrap_or(0) as f32 / 60.0
}

pub fn daily_goal_met(practice_secs: &HashMap<String, u64>, day: i64, goal_min: f32) -> bool {
    // Objetivo 0/negativo/NaN no cuenta como cumplido sin practicar.
    goal_min.is_finite() && goal_min > 0.0 && minutes_on(practice_secs, day) >= goal_min
}

/// Lunes de la semana que contiene `day` (días desde epoch; 1970-01-01 fue jueves).
pub fn week_start(day: i64) -> i64 {
    // weekday: 0=lunes .. 6=domingo. Epoch (jueves) => (0+3)%7=3.
    let weekday = (day + 3).rem_euclid(7);
    day - weekday
}

/// Días de esta semana con objetivo diario cumplido.
pub fn week_goal_days(practice_secs: &HashMap<String, u64>, day: i64, goal_min: f32) -> u32 {
    let start = week_start(day);
    // Solo hasta hoy: días futuros de la semana no cuentan aunque el
    // perfil traiga práctica «del futuro» (reloj cambiado).
    (start..=day).filter(|d| daily_goal_met(practice_secs, *d, goal_min)).count() as u32
}

/// Objetivo semanal: objetivo diario alcanzado en >= 3 días de la semana.
pub fn weekly_goal_met(practice_secs: &HashMap<String, u64>, day: i64, goal_min: f32) -> bool {
    week_goal_days(practice_secs, day, goal_min) >= 3
}

/// Racha de días consecutivos practicando (hoy o ayer como último día).
pub fn streak_from(practice_secs: &HashMap<String, u64>, today: i64) -> u32 {
    let mut day = if minutes_on(practice_secs, today) > 0.0 {
        today
    } else if minutes_on(practice_secs, today - 1) > 0.0 {
        today - 1
    } else {
        return 0;
    };
    let mut streak = 0;
    while minutes_on(practice_secs, day) > 0.0 {
        streak += 1;
        day -= 1;
    }
    streak
}

/// Fecha civil (año, mes, día) desde días desde epoch (algoritmo de Hinnant).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

pub fn days_in_month(y: i64, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (days_from_civil(ny, nm, 1) - days_from_civil(y, m, 1)) as u32
}

// ---------- Pasos progresivos de lección ----------

/// Rango de complejidad de un evento: 0 base (inicio de compás),
/// 1 pulsos, 2 corcheas/objetivos nuevos, 3 detalle completo.
fn event_rank(e: &Event, first_targets: &[u8], seen_beats: &mut Vec<f32>) -> u8 {
    let frac = e.beat.fract().abs();
    let mut rank = if (e.beat % 4.0).abs() < 0.001 {
        0
    } else if frac < 0.001 {
        1
    } else if (frac - 0.5).abs() < 0.001 {
        2
    } else {
        3
    };
    if !first_targets.contains(&e.target) {
        rank = rank.max(2);
    }
    // Notas simultáneas extra (acordes) entran en pasos avanzados.
    if seen_beats.iter().any(|b| (b - e.beat).abs() < 0.001) {
        rank = rank.max(2);
    } else {
        seen_beats.push(e.beat);
    }
    rank
}

/// 4 pasos crecientes y anidados: paso k incluye al anterior.
/// El paso 4 es la lección completa.
pub fn lesson_steps(events: &[Event]) -> Vec<Vec<Event>> {
    let mut first_targets: Vec<u8> = Vec::new();
    for e in events {
        if !first_targets.contains(&e.target) && first_targets.len() < 2 {
            first_targets.push(e.target);
        }
    }
    let mut seen: Vec<f32> = Vec::new();
    let mut ranks: Vec<u8> = events.iter().map(|e| event_rank(e, &first_targets, &mut seen)).collect();
    // Si ningún evento es «base» (chart que empieza en contratiempo con
    // objetivos nuevos), el Paso 1 quedaría vacío: se normaliza para que
    // el rango mínimo sea el Paso 1.
    if let Some(min) = ranks.iter().min().copied() {
        if min > 0 {
            for r in ranks.iter_mut() {
                *r -= min;
            }
        }
    }
    (0..4u8)
        .map(|step| {
            events
                .iter()
                .zip(&ranks)
                .filter(|(_, r)| **r <= step)
                .map(|(e, _)| *e)
                .collect::<Vec<Event>>()
        })
        .collect()
}

pub const STEP_NAMES: [&str; 4] = ["Paso 1 · Base", "Paso 2 · Añade", "Paso 3 · Casi completo", "Paso 4 · Completa"];

// ---------- Cursos ----------

// El catálogo de cursos vive en lessons.rs (8 cursos en v2); se
// re-exporta para que app.rs siga usando logic::COURSES / logic::Course.
pub use crate::lessons::{Course, COURSES};

#[derive(Clone, Debug, PartialEq)]
pub struct CourseProgress {
    pub completed: usize,
    pub total: usize,
    pub percent: f32,
    pub stars: u32,
    pub next_lesson_id: Option<&'static str>,
}

/// Progreso de un curso a partir de lecciones completadas y estrellas.
/// Completar una lección suelta en la biblioteca también cuenta aquí,
/// porque el progreso se deriva del perfil, no de dónde la jugaste.
pub fn course_progress(
    course: &Course,
    completed: &[String],
    stars: &HashMap<String, u8>,
) -> CourseProgress {
    let total = course.lesson_ids.len();
    let mut done = 0;
    let mut star_sum = 0u32;
    let mut next = None;
    for id in course.lesson_ids {
        let is_done = completed.iter().any(|c| c == id) || stars.get(*id).copied().unwrap_or(0) > 0;
        if is_done {
            done += 1;
        } else if next.is_none() {
            next = Some(*id);
        }
        star_sum += stars.get(*id).copied().unwrap_or(0).min(3) as u32;
    }
    CourseProgress {
        completed: done,
        total,
        percent: if total == 0 { 100.0 } else { done as f32 / total as f32 * 100.0 },
        stars: star_sum,
        next_lesson_id: next,
    }
}

/// Duración estimada del curso en minutos: tocar cada lección a su BPM
/// más unos 2 minutos de práctica por lección.
pub fn course_duration_min(course: &Course, lessons: &[Lesson]) -> f32 {
    course
        .lesson_ids
        .iter()
        .filter_map(|id| lessons.iter().find(|l| l.id == *id))
        .map(|l| l.total_beats() / l.bpm + 2.0)
        .sum()
}

// ---------- Rangos de constancia «Estrella Ritmia» ----------

pub struct Rank {
    pub name: &'static str,
    pub points_needed: u64,
    pub unlock: &'static str,
}

pub const RANKS: &[Rank] = &[
    Rank { name: "Semilla Ritmia", points_needed: 0, unlock: "Tema Teal y metrónomo Click" },
    Rank { name: "Constante Ritmia", points_needed: 60, unlock: "Tema Ámbar" },
    Rank { name: "Estrella Ritmia Bronce", points_needed: 180, unlock: "Metrónomo Madera y tema Azul" },
    Rank { name: "Estrella Ritmia Plata", points_needed: 400, unlock: "Tema Violeta" },
    Rank { name: "Estrella Ritmia Oro", points_needed: 800, unlock: "Metrónomo Shaker y tema Verde" },
    Rank { name: "Estrella Ritmia Diamante", points_needed: 1500, unlock: "Tema Rosa" },
];

/// Puntos de constancia: participación, no precisión.
pub fn consistency_points(total_practice_min: f32, lessons_completed: u32, active_days: u32) -> u64 {
    let mins = if total_practice_min.is_finite() && total_practice_min > 0.0 {
        total_practice_min as u64
    } else {
        0
    };
    mins + lessons_completed as u64 * 5 + active_days as u64 * 10
}

pub fn rank_index(points: u64) -> usize {
    RANKS.iter().rposition(|r| points >= r.points_needed).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_mode_no_avanza_sin_nota_correcta() {
        let mut w = WaitMode::new(vec![60, 64, 67]);
        assert!(!w.on_input(62));
        assert_eq!(w.current_target(), Some(60));
        assert!(w.on_input(60));
        assert!(!w.on_input(60));
        assert!(w.on_input(64));
        assert!(w.on_input(67));
        assert!(w.finished());
        assert!(!w.on_input(67));
    }

    #[test]
    fn auto_bpm_sube_de_10_en_10_solo_con_buena_precision() {
        let mut a = AutoBpm::new(100.0);
        assert_eq!(a.current, 70.0);
        assert!(!a.on_section_end(55.0)); // mala precisión: no sube
        assert_eq!(a.current, 70.0);
        assert!(a.on_section_end(85.0));
        assert_eq!(a.current, 80.0);
        assert!(a.on_section_end(90.0));
        assert!(a.on_section_end(90.0));
        assert_eq!(a.current, 100.0);
        assert!(a.reached_target());
        assert!(!a.on_section_end(100.0)); // se detiene en el objetivo
        assert_eq!(a.current, 100.0);
        let mut b = AutoBpm::new(120.0);
        b.enabled = false;
        assert!(!b.on_section_end(95.0));
    }

    #[test]
    fn loop_respeta_compases() {
        let l = LoopRange::new(1, 3); // compases 2 y 3 (índice 1..3)
        assert_eq!(l.start_beat(), 4.0);
        assert_eq!(l.end_beat(), 12.0);
        assert!(l.contains_beat(4.0));
        assert!(l.contains_beat(11.9));
        assert!(!l.contains_beat(3.9));
        assert!(!l.contains_beat(12.0));
        assert_eq!(l.wrap(11.0), None);
        assert_eq!(l.wrap(12.0), Some(4.0));
    }

    #[test]
    fn revision_clasifica() {
        assert_eq!(classify_review(Some(0.0)), Judgement::Perfect);
        assert_eq!(classify_review(Some(-90.0)), Judgement::Early);
        assert_eq!(classify_review(Some(90.0)), Judgement::Late);
        assert_eq!(classify_review(None), Judgement::Miss);
        let notes = vec![
            ReviewNote { beat: 0.0, bar: 0, target: 60, judgement: Judgement::Perfect, delta_ms: Some(5.0) },
            ReviewNote { beat: 4.0, bar: 1, target: 60, judgement: Judgement::Miss, delta_ms: None },
            ReviewNote { beat: 5.0, bar: 1, target: 62, judgement: Judgement::Miss, delta_ms: None },
        ];
        assert_eq!(inconsistent_bars(&notes), vec![1]);
    }

    #[test]
    fn objetivo_diario_semanal_y_racha_con_fechas_simuladas() {
        // 2026-12-21 es lunes (comprobado vía civil_from_days abajo).
        let monday = days_from_civil(2026, 12, 21);
        assert_eq!(civil_from_days(monday), (2026, 12, 21));
        assert_eq!(week_start(monday + 2), monday);
        let mut secs: HashMap<String, u64> = HashMap::new();
        secs.insert(monday.to_string(), 6 * 60); // lunes 6 min
        secs.insert((monday + 1).to_string(), 5 * 60); // martes 5 min
        secs.insert((monday + 3).to_string(), 3 * 60); // jueves 3 min (no llega)
        assert!(daily_goal_met(&secs, monday, 5.0));
        assert!(!daily_goal_met(&secs, monday + 3, 5.0));
        assert_eq!(week_goal_days(&secs, monday + 4, 5.0), 2);
        assert!(!weekly_goal_met(&secs, monday + 4, 5.0));
        secs.insert((monday + 4).to_string(), 7 * 60); // viernes: tercer día
        assert!(weekly_goal_met(&secs, monday + 4, 5.0));
        // Racha: lunes, martes, (miércoles nada), jueves, viernes.
        assert_eq!(streak_from(&secs, monday + 4), 2);
        assert_eq!(streak_from(&secs, monday + 1), 2);
        assert_eq!(streak_from(&secs, monday + 10), 0);
    }

    #[test]
    fn pasos_crecientes_y_anidados() {
        let events: Vec<Event> = (0..16)
            .map(|i| Event { beat: i as f32 * 0.5, target: 60 + (i % 5) as u8 })
            .collect();
        let steps = lesson_steps(&events);
        assert_eq!(steps.len(), 4);
        for w in steps.windows(2) {
            assert!(w[0].len() <= w[1].len(), "cada paso incluye al menos lo del anterior");
            for e in &w[0] {
                assert!(w[1].iter().any(|x| x.beat == e.beat && x.target == e.target), "anidados");
            }
        }
        assert_eq!(steps[3].len(), events.len(), "paso 4 = lección completa");
        assert!(steps[0].len() < events.len(), "paso 1 es subconjunto propio");
        assert!(!steps[0].is_empty());
    }

    #[test]
    fn progreso_de_curso() {
        let course = &COURSES[0];
        let mut stars: HashMap<String, u8> = HashMap::new();
        stars.insert("pads-01".into(), 3);
        // Completada suelta en biblioteca (cuenta igual para el curso).
        let completed = vec!["pads-02".to_string()];
        let p = course_progress(course, &completed, &stars);
        assert_eq!(p.completed, 2);
        assert_eq!(p.total, 5);
        assert!((p.percent - 40.0).abs() < 0.01);
        assert_eq!(p.stars, 3);
        assert_eq!(p.next_lesson_id, Some("pads-03"));
        // Sin nada: la siguiente es la primera.
        let p0 = course_progress(course, &[], &HashMap::new());
        assert_eq!(p0.next_lesson_id, Some("pads-01"));
        assert_eq!(p0.percent, 0.0);
    }

    #[test]
    fn duracion_de_curso_suma() {
        let lessons = crate::lessons::all_lessons();
        let course = &COURSES[0];
        let expected: f32 = course
            .lesson_ids
            .iter()
            .map(|id| {
                let l = lessons.iter().find(|l| l.id == *id).unwrap();
                l.total_beats() / l.bpm + 2.0
            })
            .sum();
        assert!((course_duration_min(course, &lessons) - expected).abs() < 0.001);
        assert!(expected > 10.0);
    }

    #[test]
    fn pasos_nunca_vacios_aunque_empiece_en_contratiempo() {
        // Chart sin ningún evento en tiempo fuerte: antes Paso 1-3 vacíos.
        let events = vec![
            Event { beat: 0.25, target: 60 },
            Event { beat: 0.75, target: 64 },
            Event { beat: 1.25, target: 67 },
        ];
        let steps = lesson_steps(&events);
        assert!(!steps[0].is_empty(), "paso 1 vacío: {steps:?}");
        assert_eq!(steps[3].len(), 3);
    }

    #[test]
    fn objetivo_cero_no_se_cumple_sin_practicar() {
        let secs: HashMap<String, u64> = HashMap::new();
        assert!(!daily_goal_met(&secs, 20000, 0.0));
        assert!(!daily_goal_met(&secs, 20000, f32::NAN));
        // Práctica futura no completa la semana de hoy.
        let monday = days_from_civil(2026, 12, 21);
        let mut future: HashMap<String, u64> = HashMap::new();
        for i in 1..=3 {
            future.insert((monday + i).to_string(), 600);
        }
        assert_eq!(week_goal_days(&future, monday, 5.0), 0);
    }

    #[test]
    fn auto_bpm_objetivo_saneado() {
        assert_eq!(AutoBpm::new(240.0).target, 200.0);
        assert_eq!(AutoBpm::new(f32::NAN).target, 80.0);
        assert!(AutoBpm::new(30.0).current <= 40.0);
    }

    #[test]
    fn rangos_por_constancia() {
        assert_eq!(rank_index(0), 0);
        assert_eq!(rank_index(59), 0);
        assert_eq!(rank_index(60), 1);
        assert_eq!(rank_index(10_000), RANKS.len() - 1);
        assert_eq!(consistency_points(30.0, 4, 2), 30 + 20 + 20);
    }
}
