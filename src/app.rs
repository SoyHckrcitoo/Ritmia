//! Interfaz y lógica de juego de Ritmia (egui/eframe, glow/OpenGL).
//!
//! v2: rediseño premium con identidad propia — sidebar con iconos dibujados
//! por código, arte original por género (gradientes/formas), reproductor
//! inmersivo con juicios flotantes y partículas baratas para gráfica
//! integrada. Toda la funcionalidad v1 se conserva (Keys/Pads, MIDI+learn,
//! Tocar/Práctica, Auto BPM, Set Loop, Wait Mode, metrónomo, revisión,
//! cursos, pasos, géneros, objetivo diario/racha, XP/trofeos).

use crate::audio::{self, AudioEngine, BackingKind};
use crate::device::{self, Confidence, DetectedDevice, DeviceAssignment};
use crate::latency::{self, CalibrationEstimate, TapSession};
use crate::lessons::{self, Lesson, Mode};
use crate::logic::{self, AutoBpm, LoopRange, ReviewNote};
use crate::midi::MidiEngine;
use crate::profile::{self, Profile, ACHIEVEMENTS};
use crate::scoring::{self, Judgement};
use crate::songs::{
    self, AudioAnalysis, Chart, ChartDifficulty, ChartEvent, LinkPlatform, MidiFile, OEmbedInfo,
    ParsedLink, SongEntry, SongLibrary, SongMode, SongOrigin, TapRecorder, WavData,
};
use crate::update::{self, Release, UpdateMsg};
use eframe::egui;
use egui::{Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, Vec2};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

pub const BG: Color32 = Color32::from_rgb(10, 10, 11);
pub const PANEL: Color32 = Color32::from_rgb(23, 23, 25);
pub const PANEL2: Color32 = Color32::from_rgb(35, 35, 38);
pub const TEXT: Color32 = Color32::from_rgb(238, 240, 244);
pub const MUTED: Color32 = Color32::from_rgb(154, 154, 158);
/// Borde sutil de tarjetas y separadores.
pub const LINE: Color32 = Color32::from_rgb(52, 52, 56);
/// Fondo de la barra lateral.
pub const SIDEBAR: Color32 = Color32::from_rgb(14, 14, 15);
pub const TEAL: Color32 = Color32::from_rgb(45, 212, 191);
pub const BLUE: Color32 = Color32::from_rgb(56, 150, 240);
pub const ORANGE: Color32 = Color32::from_rgb(249, 115, 22);
pub const PURPLE: Color32 = Color32::from_rgb(167, 139, 250);
pub const GREEN: Color32 = Color32::from_rgb(74, 222, 90);
pub const RED: Color32 = Color32::from_rgb(239, 68, 68);

/// Temas desbloqueables por rango de constancia: (nombre, rango mínimo, color).
pub const THEMES: &[(&str, usize, Color32)] = &[
    ("Teal", 0, TEAL),
    ("Ámbar", 1, ORANGE),
    ("Azul", 2, Color32::from_rgb(96, 165, 250)),
    ("Violeta", 3, PURPLE),
    ("Verde", 4, GREEN),
    ("Rosa", 5, Color32::from_rgb(244, 114, 182)),
];

static ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x2dd4bf);
pub fn accent() -> Color32 {
    let v = ACCENT.load(std::sync::atomic::Ordering::Relaxed);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
pub fn set_theme(idx: u8) {
    let c = THEMES.get(idx as usize).map(|t| t.2).unwrap_or(TEAL);
    let v = ((c.r() as u32) << 16) | ((c.g() as u32) << 8) | c.b() as u32;
    ACCENT.store(v, std::sync::atomic::Ordering::Relaxed);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Onboarding,
    Home,
    Lessons(Mode),
    Game,
    Results,
    Settings,
    Achievements,
    Courses,
    CourseDetail,
    Songs,
    Review,
    Calendar,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlayMode {
    Tocar,
    Practica,
}

impl PlayMode {
    pub fn label(self) -> &'static str {
        match self {
            PlayMode::Tocar => "Tocar",
            PlayMode::Practica => "Práctica",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// «Escucha y posición»: ver qué teclas/pads se usan antes de tocar.
    Position,
    Preview,
    PreviewDone,
    Playing, // incluye cuenta atrás (beats < 0)
    Paused,
}

#[derive(Clone, Copy, PartialEq)]
enum EventState {
    Pending,
    Hit(Judgement),
    Missed,
    Previewed,
}

/// Juicio flotante animado sobre la línea de golpeo (Perfecto/Adelantado/…).
#[derive(Clone)]
struct Popup {
    text: String,
    color: Color32,
    at: Instant,
    target: u8,
    big: bool,
}

/// Explosión de partículas/onda al acertar (o fallar) una nota.
#[derive(Clone, Copy)]
struct Burst {
    target: u8,
    color: Color32,
    at: Instant,
    seed: u32,
}

struct Game {
    lesson: Lesson,
    display_title: String,
    play_mode: PlayMode,
    step: u8,
    deltas: Vec<Option<f32>>,
    /// Duración derivada de cada evento en pulsos (Keys: longitud de la
    /// nota-línea; lessons::Event no trae duración, ver derive_durations).
    durations: Vec<f32>,
    /// Notas largas en mantenimiento: (índice, objetivo, pulso final, juicio inicial).
    active_holds: Vec<(usize, u8, f32, Judgement)>,
    /// Eventos cuyo mantenimiento se soltó antes de tiempo.
    hold_failed: Vec<bool>,
    hold_failures: u32,
    /// Cursor de programación de la música de fondo (pulso absoluto).
    music_cursor: f32,
    music_sounding: bool,
    wait_mode: bool,
    waiting: bool,
    used_wait: bool,
    auto_bpm: AutoBpm,
    auto_reached: bool,
    loop_range: Option<LoopRange>,
    section_snapshot: (u32, u32, u32, u32, u32),
    phase: Phase,
    paused_from: Phase,
    origin: Instant,
    offset_beats: f32,
    frozen_beats: f32,
    tempo_pct: f32,
    loop_on: bool,
    states: Vec<EventState>,
    score: u32,
    combo: u32,
    max_combo: u32,
    perfect: u32,
    early: u32,
    late: u32,
    miss: u32,
    wrong: u32,
    loops: u32,
    total_expected: u32,
    last_beat_int: i32,
    flash: Option<(u8, Judgement, Instant)>,
    feedback: Option<(String, Color32, Instant)>,
    popups: Vec<Popup>,
    bursts: Vec<Burst>,
    /// Solo demo de captura: congela el tiempo de la partida.
    frozen_demo: bool,
    /// Tras la pantalla de posición, arrancar en vista previa (escuchar).
    start_preview: bool,
    combo_at: Option<Instant>,
    burst_seed: u32,
    /// Terminó llegando al final (no con «Terminar» a mitad).
    natural_finish: bool,
    /// Combo máximo de toda la sesión (los contadores se reinician por vuelta).
    session_max_combo: u32,
    /// Aviso de mitad de lección ya mostrado en esta vuelta (una sola vez).
    half_shown: bool,
    /// Instante en que se cruzó la mitad (para el toast no bloqueante).
    half_at: Option<Instant>,
    /// Animación breve por evento al juzgarse (escala/destello o sacudida).
    note_anim: Vec<Option<(Instant, Judgement)>>,
}

/// Duración de cada evento Keys en pulsos, derivada sin tocar lessons.rs
/// (su `Event` no trae duración): hasta la siguiente nota (o la siguiente
/// del mismo objetivo), recortada según el paso. En los pasos 1–2 las
/// notas son cortas (sin mantenimiento); en el 3–4 aparecen notas largas
/// de verdad que hay que mantener. Límite: es una derivación del patrón,
/// no la duración «de partitura» de cada lección.
fn derive_durations(lesson: &Lesson, step: u8) -> Vec<f32> {
    if lesson.mode != Mode::Keys {
        return vec![0.5; lesson.events.len()];
    }
    let cap = match step {
        1 => 0.5,
        2 => 0.9,
        3 => 1.8,
        _ => 3.6,
    };
    // O(n) con escaneo inverso (antes O(n^2): un chart importado grande
    // congelaba el arranque en equipos modestos). Eventos ordenados por
    // pulso (Game::new los ordena); la duración llega hasta la siguiente
    // nota distinta, sin pasar de la siguiente del mismo objetivo.
    let n = lesson.events.len();
    let mut durations = vec![0.35f32; n];
    let mut next_any = f32::INFINITY;
    let mut next_same: HashMap<u8, f32> = HashMap::new();
    for i in (0..n).rev() {
        let e = &lesson.events[i];
        let gap = (next_any - e.beat)
            .min(next_same.get(&e.target).copied().unwrap_or(f32::INFINITY) - e.beat);
        let gap = if gap.is_finite() && gap > 0.0 { gap } else { 2.0 };
        durations[i] = (gap * 0.9).clamp(0.35, cap);
        // El grupo de eventos en este pulso ve como «siguiente» el pulso
        // posterior, no el suyo: solo se actualiza al bajar de pulso.
        if i == 0 || lesson.events[i - 1].beat < e.beat - 0.001 {
            next_any = e.beat;
        }
        next_same.insert(e.target, e.beat);
    }
    durations
}

/// Paso que toca en una lección según las estrellas de cada paso:
/// el primer paso sin completar (nueva = Paso 1); si están los 4, el 4.
fn next_step_for_stars(step_stars: [u8; 4]) -> u8 {
    for (i, stars) in step_stars.iter().enumerate() {
        if *stars == 0 {
            return (i + 1) as u8;
        }
    }
    4
}

/// Posición dibujada para un pulso real: constante (inicial) antes del
/// inicio y avanzando desde el inicio en adelante, continua en el arranque.
fn display_beats_for(beats: f32, start_beat: f32) -> f32 {
    beats.max(start_beat)
}

/// Una nota se considera larga (hay que mantenerla) desde este umbral.
const LONG_NOTE_BEATS: f32 = 0.85;

impl Game {
    fn new(mut lesson: Lesson, preview: bool, play_mode: PlayMode, step: u8, loop_range: Option<LoopRange>) -> Self {
        let step = step.clamp(1, 4);
        if !lesson.bpm.is_finite() || lesson.bpm <= 0.0 {
            lesson.bpm = 80.0;
        }
        lesson.bpm = lesson.bpm.clamp(30.0, 240.0);
        // Orden por pulso: Wait Mode, revisión y escucha asumen secuencia.
        lesson
            .events
            .sort_by(|a, b| a.beat.partial_cmp(&b.beat).unwrap_or(std::cmp::Ordering::Equal));
        // Set Loop dentro de la lección: un rango fuera (p. ej. activar
        // Set Loop tras el final) dejaba una sección vacía en bucle eterno.
        let loop_range = loop_range.and_then(|lr| {
            if lesson.events.is_empty() {
                return None;
            }
            let total_bars = ((lesson.total_beats() / 4.0).ceil() as u32).max(1);
            let start = lr.start_bar.min(total_bars - 1);
            let end = lr.end_bar.clamp(start + 1, total_bars);
            let range = LoopRange::new(start, end);
            if lesson.events.iter().any(|e| range.contains_beat(e.beat)) {
                Some(range)
            } else {
                // Sección recortada sin notas: la última con notas.
                let last_bar = lesson
                    .events
                    .iter()
                    .map(|e| logic::bar_of(e.beat))
                    .max()
                    .unwrap_or(0);
                Some(LoopRange::new(last_bar, last_bar + 1))
            }
        });
        let n = lesson.events.len();
        let auto_bpm = AutoBpm::new(lesson.bpm);
        let start_beat = loop_range.map(|l| l.start_beat()).unwrap_or(0.0);
        let mut states = vec![EventState::Pending; n];
        let mut total_expected = n as u32;
        if let Some(lr) = loop_range {
            total_expected = 0;
            for (i, e) in lesson.events.iter().enumerate() {
                if lr.contains_beat(e.beat) {
                    total_expected += 1;
                } else {
                    states[i] = EventState::Previewed;
                }
            }
        }
        let base_bpm = lesson.bpm;
        let display_title = if step < 4 {
            format!("{} · {}", lesson.title, logic::STEP_NAMES[(step - 1) as usize])
        } else {
            lesson.title.to_string()
        };
        Self {
            loop_on: lesson.drill,
            display_title,
            play_mode,
            step,
            deltas: vec![None; n],
            durations: derive_durations(&lesson, step),
            active_holds: Vec::new(),
            hold_failed: vec![false; n],
            hold_failures: 0,
            music_cursor: start_beat - 0.001,
            music_sounding: false,
            wait_mode: false,
            waiting: false,
            used_wait: false,
            auto_bpm,
            auto_reached: false,
            loop_range,
            section_snapshot: (0, 0, 0, 0, 0),
            lesson,
            phase: if preview { Phase::Preview } else { Phase::Playing },
            paused_from: Phase::Playing,
            origin: Instant::now(),
            offset_beats: start_beat + if preview { -2.0 } else { -4.0 },
            frozen_beats: 0.0,
            tempo_pct: if play_mode == PlayMode::Practica {
                // Auto BPM empieza bajo.
                auto_bpm.current / base_bpm * 100.0
            } else {
                100.0
            },
            states,
            score: 0,
            combo: 0,
            max_combo: 0,
            perfect: 0,
            early: 0,
            late: 0,
            miss: 0,
            wrong: 0,
            loops: 0,
            total_expected,
            last_beat_int: i32::MIN,
            flash: None,
            feedback: None,
            popups: Vec::new(),
            bursts: Vec::new(),
            frozen_demo: false,
            start_preview: false,
            combo_at: None,
            burst_seed: 0x9e37_79b9,
            natural_finish: false,
            session_max_combo: 0,
            half_shown: false,
            half_at: None,
            note_anim: vec![None; n],
        }
    }

    fn push_popup(&mut self, text: String, color: Color32, target: u8, big: bool) {
        self.popups.retain(|p| p.at.elapsed() < Duration::from_millis(950));
        if self.popups.len() > 6 {
            self.popups.remove(0);
        }
        self.popups.push(Popup { text, color, at: Instant::now(), target, big });
    }

    fn push_burst(&mut self, target: u8, color: Color32) {
        self.burst_seed = self.burst_seed.wrapping_mul(1664525).wrapping_add(1013904223);
        self.bursts.retain(|b| b.at.elapsed() < Duration::from_millis(600));
        if self.bursts.len() > 24 {
            self.bursts.remove(0);
        }
        self.bursts.push(Burst { target, color, at: Instant::now(), seed: self.burst_seed });
    }

    fn beats_per_sec(&self) -> f32 {
        self.lesson.bpm * (self.tempo_pct / 100.0) / 60.0
    }

    fn ms_per_beat(&self) -> f32 {
        60_000.0 / (self.lesson.bpm * (self.tempo_pct / 100.0))
    }

    fn beats_at(&self, at: Instant) -> f32 {
        if self.frozen_demo {
            return self.frozen_beats;
        }
        if self.phase == Phase::Paused
            || self.phase == Phase::PreviewDone
            || self.phase == Phase::Position
            || self.waiting
        {
            return self.frozen_beats;
        }
        self.offset_beats + at.duration_since(self.origin).as_secs_f32() * self.beats_per_sec()
    }

    fn beats_now(&self) -> f32 {
        self.beats_at(Instant::now())
    }

    /// Pulso que se DIBUJA: nada se mueve hasta que empieza el tiempo de
    /// la canción. En posición, vista previa y cuenta atrás la escena
    /// está quieta en su posición inicial; en t=0 (o al empezar el bucle)
    /// el movimiento arranca exactamente ahí, sin salto ni deriva.
    fn display_beats(&self) -> f32 {
        display_beats_for(self.beats_now(), self.start_beat())
    }

    fn start_beat(&self) -> f32 {
        self.loop_range.map(|l| l.start_beat()).unwrap_or(0.0)
    }

    fn restart(&mut self, preview: bool) {
        self.restart_mode(preview, self.play_mode);
    }

    /// Reinicia; si cambia Tocar<->Práctica el tempo vuelve al de ese modo
    /// (antes Práctica a 70% seguía a 70% al pasar a Tocar, y al revés
    /// Práctica arrancaba al 100% saltándose el Auto BPM).
    fn restart_mode(&mut self, preview: bool, play_mode: PlayMode) {
        let tempo = self.tempo_pct;
        let mode_changed = play_mode != self.play_mode;
        let loop_on = self.loop_on;
        let wait_mode = self.wait_mode;
        let auto = self.auto_bpm;
        *self = Game::new(self.lesson.clone(), preview, play_mode, self.step, self.loop_range);
        if !mode_changed {
            self.tempo_pct = tempo;
        }
        self.loop_on = loop_on || self.lesson.drill;
        self.wait_mode = wait_mode;
        self.auto_bpm = auto;
    }

    fn current_bpm(&self) -> f32 {
        self.lesson.bpm * self.tempo_pct / 100.0
    }

    fn set_bpm(&mut self, bpm: f32) {
        let pct = bpm.clamp(40.0, 200.0) / self.lesson.bpm * 100.0;
        let now_beats = self.beats_now();
        self.tempo_pct = pct;
        if self.phase != Phase::Paused && !self.waiting {
            self.offset_beats = now_beats;
            self.origin = Instant::now();
        } else {
            self.frozen_beats = now_beats;
        }
    }

    fn total_bars(&self) -> u32 {
        ((self.lesson.total_beats() / 4.0).ceil() as u32).max(1)
    }

    /// Precisión de la sección/vuelta actual (para Auto BPM).
    fn section_precision(&self) -> f32 {
        let (p, e, l, m, w) = self.section_snapshot;
        scoring::precision(
            self.perfect - p,
            self.early - e,
            self.late - l,
            self.miss - m,
            self.wrong - w,
        )
    }

    fn reset_section(&mut self) {
        self.section_snapshot = (self.perfect, self.early, self.late, self.miss, self.wrong);
    }

    /// En vista previa o en pausa desde la vista previa.
    fn is_preview_context(&self) -> bool {
        matches!(self.phase, Phase::Preview | Phase::PreviewDone)
            || (self.phase == Phase::Paused && self.paused_from == Phase::Preview)
    }

    fn pause(&mut self) {
        if self.phase == Phase::Playing || self.phase == Phase::Preview {
            self.frozen_beats = self.beats_now();
            self.paused_from = self.phase;
            self.phase = Phase::Paused;
        }
    }

    fn resume(&mut self) {
        if self.phase == Phase::Paused {
            self.offset_beats = self.frozen_beats;
            self.origin = Instant::now();
            self.phase = self.paused_from;
            self.last_beat_int = i32::MIN;
        }
    }

    fn set_tempo(&mut self, pct: f32) {
        let now_beats = self.beats_now();
        self.tempo_pct = pct.clamp(25.0, 220.0);
        if self.phase != Phase::Paused && !self.waiting {
            self.offset_beats = now_beats;
            self.origin = Instant::now();
        } else {
            self.frozen_beats = now_beats;
        }
    }

    fn precision(&self) -> f32 {
        scoring::precision(self.perfect, self.early, self.late, self.miss, self.wrong)
    }

    /// Pulso de mitad de la sección en curso (bucle o lección entera).
    fn half_beat(&self) -> f32 {
        let start = self.start_beat();
        let end = self
            .loop_range
            .map(|l| l.end_beat())
            .unwrap_or_else(|| self.lesson.total_beats());
        start + (end - start) / 2.0
    }

    /// Marca el cruce de la mitad una sola vez por vuelta. Devuelve true
    /// solo en el frame en que se cruza (para enseñar el aviso breve).
    /// Secciones cortas (<8 pulsos) no avisan: sería ruido.
    fn check_half(&mut self, beats: f32) -> bool {
        if self.half_shown || self.phase != Phase::Playing {
            return false;
        }
        let start = self.start_beat();
        let end = self
            .loop_range
            .map(|l| l.end_beat())
            .unwrap_or_else(|| self.lesson.total_beats());
        if end - start < 8.0 || beats < self.half_beat() || beats >= end {
            return false;
        }
        self.half_shown = true;
        self.half_at = Some(Instant::now());
        true
    }
}

pub struct Results {
    lesson_id: String,
    title: String,
    mode: Mode,
    score: u32,
    precision: f32,
    stars: u8,
    perfect: u32,
    early: u32,
    late: u32,
    miss: u32,
    wrong: u32,
    hold_failures: u32,
    max_combo: u32,
    xp_gained: u64,
    new_achievements: Vec<String>,
    review: Vec<ReviewNote>,
    advice: String,
    play_mode: PlayMode,
    step: u8,
    unlock_msg: Option<String>,
    /// Llegó al final de la lección entera (cuenta para progreso).
    completed_run: bool,
    /// Recompensa breve antes de los resultados (trofeo nuevo,
    /// protección de racha o hito de racha): (icono, título, texto).
    reward: Option<(&'static str, String, String)>,
    /// Racha tras la partida (insignia Constante).
    streak: u32,
    /// Notas juzgadas / esperadas (insignia Constante).
    judged: u32,
}

enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Working(String),
    Error(String),
}

/// De dónde viene un golpe: cada fuente tiene su offset de calibración.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputSource {
    Midi,
    KeyboardMouse,
}

// ---------- calibración de latencia ----------

#[derive(Clone, Copy, PartialEq, Eq)]
enum CalibPhase {
    Intro,
    Listening,
    Review,
    Verify,
    Done,
}

/// Asistente de calibración: clic regular, tocas al ritmo, se mide el
/// desfase (mediana + descarte de outliers), ajuste fino y verificación
/// inmediata antes de guardar el offset por dispositivo/teclado.
struct Calibration {
    /// Some(nombre) = dispositivo MIDI; None = teclado/ratón.
    source_device: Option<String>,
    phase: CalibPhase,
    session: TapSession,
    started: Option<Instant>,
    last_click_beat: i32,
    estimate: Option<CalibrationEstimate>,
    proposed_ms: f32,
    verify_session: TapSession,
    verify_started: Option<Instant>,
    verify_last_click: i32,
    /// (delta ya corregido, juicio) de cada toque de verificación.
    verify_results: Vec<(f32, Judgement)>,
    saved_ms: Option<f32>,
    message: Option<String>,
}

const CALIB_INTERVAL_MS: f32 = 600.0; // 100 BPM, cómodo para tocar al clic
const CALIB_COUNT_IN: u32 = 4;
const CALIB_TARGET_TAPS: usize = 10;

impl Calibration {
    fn new(source_device: Option<String>) -> Self {
        Self {
            source_device,
            phase: CalibPhase::Intro,
            session: TapSession::new(CALIB_INTERVAL_MS, CALIB_COUNT_IN),
            started: None,
            last_click_beat: i32::MIN,
            estimate: None,
            proposed_ms: 0.0,
            verify_session: TapSession::new(CALIB_INTERVAL_MS, CALIB_COUNT_IN),
            verify_started: None,
            verify_last_click: i32::MIN,
            verify_results: Vec::new(),
            saved_ms: None,
            message: None,
        }
    }

    fn source_label(&self) -> String {
        match &self.source_device {
            Some(name) => format!("tu instrumento ({name})"),
            None => "el teclado o el ratón".into(),
        }
    }
}

// ---------- configuración guiada de dispositivo ----------

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupTarget {
    Pad(u8),
    /// Nota esperada en pantalla; el golpe físico fija la transposición.
    Key(u8),
}

struct WizardState {
    mode: Mode,
    taps: Vec<u8>,
}

/// Patrón sonando en la pantalla de posición (para iluminar al ritmo).
struct ListenState {
    started: Instant,
    bpm: f32,
    mode: Mode,
    events: Vec<(f32, u8)>,
    next: usize,
    current: Option<(u8, Instant)>,
}

/// Configuración guiada paso a paso al conectar un dispositivo:
/// 1) detectado, 2) comprobar en directo, 3) corregir (learn), 4) guardar.
struct DeviceSetup {
    device_name: String,
    detected: DetectedDevice,
    /// Copia de trabajo: solo se guarda al pulsar «Guardar».
    assignment: DeviceAssignment,
    step: u8,
    learn_target: Option<SetupTarget>,
    wizard: Option<WizardState>,
    tested_pads: HashSet<u8>,
    tested_notes: HashSet<u8>,
    saved: bool,
    message: Option<String>,
}

// ---------- «Mis canciones»: estado de UI ----------

/// Importación en curso de confirmación (aún sin guardar).
enum PendingImport {
    Midi {
        src: std::path::PathBuf,
        title: String,
        midi: MidiFile,
        track: usize,
        mode: SongMode,
        difficulty: ChartDifficulty,
    },
    Audio {
        src: std::path::PathBuf,
        title: String,
        wav: std::sync::Arc<WavData>,
        mode: SongMode,
        difficulty: ChartDifficulty,
        sensitivity: f32,
        analysis: Option<AudioAnalysis>,
        error: Option<String>,
        /// Parámetros cambiados desde el último análisis.
        dirty: bool,
    },
}

/// Borrador de enlace Spotify/YouTube antes de guardarlo.
struct LinkDraft {
    link: ParsedLink,
    title: String,
    author: String,
    mode: SongMode,
    bpm: f32,
    offset_ms: f32,
    /// Canción ya importada de la que copiar el chart (opcional).
    associate: Option<String>,
}

/// Trabajo en segundo plano de «Mis canciones» (importar, analizar, oEmbed).
enum SongJob {
    Import(Result<PendingImport, String>),
    Analyze(Result<AudioAnalysis, String>),
    OEmbed {
        link: ParsedLink,
        result: Result<OEmbedInfo, String>,
    },
}

/// Contra qué suena la grabación a golpes.
#[derive(Clone)]
enum TapSource {
    Metronome,
    AudioFile { path: String, offset_secs: f32 },
    Link { url: String },
}

/// Grabación a golpes en curso (tap recording).
struct TapUi {
    /// Canción a la que se le pone el chart; None = canción nueva.
    target_id: Option<String>,
    title: String,
    mode: SongMode,
    bpm: f32,
    offset_ms: f32,
    recorder: TapRecorder,
    started: Option<Instant>,
    source: TapSource,
    last_click_beat: i32,
    quantize: bool,
}

/// Qué suena de fondo al jugar una canción importada.
#[derive(Clone)]
enum PlaybackKind {
    /// El propio archivo, sincronizado con el chart.
    Audio {
        samples: std::sync::Arc<Vec<f32>>,
        sample_rate: u32,
        offset_secs: f32,
    },
    /// Reproductor oficial en el navegador: aquí, silencio.
    Link { url: String },
    /// Base generada suave (MIDI).
    Generated,
}

struct SongPlayback {
    entry_id: String,
    kind: PlaybackKind,
    /// El archivo está sonando ahora mismo.
    sample_playing: bool,
    last_beats: f32,
    last_tempo_pct: f32,
}

struct SongsUi {
    library: SongLibrary,
    import_path: String,
    link_input: String,
    pending: Option<PendingImport>,
    link_draft: Option<LinkDraft>,
    job_rx: Option<Receiver<SongJob>>,
    /// Selector nativo de archivos abierto (en otro hilo: la UI no se
    /// congela mientras el sistema enseña su ventana). Ok(None) = canceló.
    picker_rx: Option<Receiver<Result<Option<std::path::PathBuf>, String>>>,
    busy: Option<String>,
    error: Option<String>,
    notice: Option<String>,
    rename_id: Option<String>,
    rename_text: String,
    delete_id: Option<String>,
    tap: Option<TapUi>,
}

impl SongsUi {
    fn load() -> Self {
        Self {
            library: SongLibrary::load(),
            import_path: String::new(),
            link_input: String::new(),
            pending: None,
            link_draft: None,
            job_rx: None,
            picker_rx: None,
            busy: None,
            error: None,
            notice: None,
            rename_id: None,
            rename_text: String::new(),
            delete_id: None,
            tap: None,
        }
    }
}

pub struct RitmiaApp {
    screen: Screen,
    profile: Profile,
    audio: AudioEngine,
    midi: MidiEngine,
    lessons: Vec<Lesson>,
    game: Option<Game>,
    results: Option<Results>,
    learn_pad: Option<u8>,
    held_notes: HashSet<u8>,
    /// Nota que disparó cada tecla del ordenador (para soltar la misma
    /// aunque cambie la octava o el espejo de pads mientras se mantiene).
    kb_held: HashMap<Key, u8>,
    /// Tecla del piano mantenida con el ratón (para notas largas).
    mouse_held_note: Option<u8>,
    held_pads: HashSet<u8>,
    octave_base: u8, // nota base de la fila A-K (48 = Do3)
    update_state: UpdateState,
    update_rx: Option<Receiver<UpdateMsg>>,
    banner_dismissed: bool,
    demo: bool,
    status_msg: Option<String>,
    filter_genre: Option<&'static str>,
    filter_diff: u8,
    /// Paso elegido a mano por lección (solo esta sesión); si no hay
    /// elección manual, cada lección empieza en su paso siguiente.
    manual_steps: HashMap<String, u8>,
    selected_course: Option<&'static str>,
    last_tick: Instant,
    practice_accum: f32,
    // --- estado de UI v2 ---
    /// Buscador de la biblioteca.
    search: String,
    /// Filtro de modo de la biblioteca (None = Keys y Pads).
    lib_mode: Option<Mode>,
    /// Modal «Conectar instrumento» abierto.
    show_instrument: bool,
    /// Última nota MIDI recibida (nota, velocidad, instante) para la prueba en directo.
    last_midi: Option<(u8, u8, Instant)>,
    /// Historial corto de notas MIDI para la prueba en directo.
    midi_history: Vec<(u8, u8)>,
    /// Instante del último cambio de pantalla (transición suave).
    nav_at: Instant,
    /// FPS suavizados (media exponencial) para Ajustes/juego.
    fps_ema: f32,
    frame_count: u64,
    /// Asistente de calibración de latencia abierto (modal).
    calibration: Option<Calibration>,
    /// Reproducción del patrón en «Escucha y posición».
    listen: Option<ListenState>,
    /// Configuración guiada de dispositivo abierta (modal).
    device_setup: Option<DeviceSetup>,
    /// «Mis canciones»: biblioteca, importación, enlaces y tap recording.
    songs: SongsUi,
    /// Fondo de la canción importada que se está jugando (si hay).
    song_playback: Option<SongPlayback>,
    /// Saltar la pantalla de posición en el próximo arranque (enlaces).
    suppress_position: bool,
    /// La ventana tuvo foco alguna vez (para autopausar solo al perderlo,
    /// no en entornos donde el foco nunca llega, p. ej. capturas demo).
    was_focused: bool,
    /// Guardado de perfil diferido (sliders no escriben a disco por frame).
    profile_dirty: bool,
    last_profile_save: Instant,
    /// Cuándo se entró en resultados (animación de estrellas/puntuación).
    results_at: Instant,
    /// La pantalla breve de recompensa ya se vio/cerró.
    reward_dismissed: bool,
    // --- onboarding de primera vez ---
    onboarding_step: u8,
    onboarding_level: Option<&'static str>,
    onboarding_interests: HashSet<&'static str>,
    onboarding_touched: HashSet<u8>,
}

fn demo_review() -> Vec<ReviewNote> {
    let data: [(f32, u8, Option<f32>); 14] = [
        (0.0, 60, Some(8.0)), (1.0, 64, Some(-22.0)), (2.0, 67, Some(41.0)), (3.0, 64, Some(12.0)),
        (4.0, 65, Some(88.0)), (5.0, 64, Some(96.0)), (6.0, 62, None), (7.0, 60, Some(74.0)),
        (8.0, 60, Some(-64.0)), (9.0, 64, Some(-18.0)), (10.0, 67, Some(9.0)), (11.0, 69, Some(31.0)),
        (12.0, 67, Some(52.0)), (13.0, 64, Some(-9.0)),
    ];
    data.iter()
        .map(|(beat, target, delta)| ReviewNote {
            beat: *beat,
            bar: logic::bar_of(*beat),
            target: *target,
            judgement: logic::classify_review(*delta),
            delta_ms: *delta,
        })
        .collect()
}

impl RitmiaApp {
    pub fn new() -> Self {
        let profile = Profile::load();
        let mut audio = AudioEngine::new(profile.settings.volume, profile.settings.muted);
        audio.set_music_volume(if profile.settings.music_enabled {
            profile.settings.music_volume
        } else {
            0.0
        });
        let mut midi = MidiEngine::new();
        midi.auto_connect(profile.settings.midi_port.as_deref());
        profile::log_line(&format!(
            "arranque Ritmia {} | {} | {}",
            update::CURRENT_VERSION,
            audio.status,
            midi.status
        ));
        let demo_env = std::env::var("RITMIA_DEMO").unwrap_or_default();
        let demo = !demo_env.is_empty();
        let mut app = Self {
            screen: Screen::Home,
            profile,
            audio,
            midi,
            lessons: lessons::all_lessons(),
            game: None,
            results: None,
            learn_pad: None,
            held_notes: HashSet::new(),
            kb_held: HashMap::new(),
            mouse_held_note: None,
            held_pads: HashSet::new(),
            octave_base: 48,
            update_state: UpdateState::Idle,
            update_rx: if demo { None } else { Some(update::spawn_check()) },
            banner_dismissed: false,
            demo,
            status_msg: None,
            filter_genre: None,
            filter_diff: 0,
            manual_steps: HashMap::new(),
            selected_course: None,
            last_tick: Instant::now(),
            practice_accum: 0.0,
            search: String::new(),
            lib_mode: None,
            show_instrument: false,
            last_midi: None,
            midi_history: Vec::new(),
            nav_at: Instant::now(),
            fps_ema: 60.0,
            frame_count: 0,
            calibration: None,
            listen: None,
            device_setup: None,
            songs: SongsUi::load(),
            song_playback: None,
            suppress_position: false,
            was_focused: false,
            profile_dirty: false,
            last_profile_save: Instant::now() - Duration::from_secs(10),
            results_at: Instant::now() - Duration::from_secs(10),
            reward_dismissed: true,
            onboarding_step: 0,
            onboarding_level: None,
            onboarding_interests: HashSet::new(),
            onboarding_touched: HashSet::new(),
        };
        {
            let rank = logic::rank_index(logic::consistency_points(
                app.profile.total_practice_min(),
                app.profile.lessons_completed,
                app.profile.active_days(),
            ));
            if THEMES
                .get(app.profile.theme as usize)
                .map(|t| t.1 > rank)
                .unwrap_or(true)
            {
                app.profile.theme = 0;
            }
            let sound_rank = [0usize, 2, 0, 4]
                .get(app.profile.settings.metronome_sound as usize)
                .copied()
                .unwrap_or(0);
            if sound_rank > rank {
                app.profile.settings.metronome_sound = 0;
            }
        }
        set_theme(app.profile.theme);
        if let Some(name) = app.midi.connected.clone() {
            // Dispositivo nuevo sin confirmar: propone la configuración guiada.
            let confirmed = app
                .profile
                .device_maps
                .get(&name)
                .map(|a| a.confirmed)
                .unwrap_or(false);
            app.apply_connected_device(&name, !confirmed && !demo);
        }
        if demo {
            app.seed_demo_profile();
            app.apply_demo(&demo_env);
        } else if app.profile.needs_onboarding() {
            // Primera vez de verdad: bienvenida saltable. Un perfil con
            // progreso nunca pasa por aquí (needs_onboarding lo protege).
            app.screen = Screen::Onboarding;
        }
        app
    }

    /// Datos de ejemplo SOLO para capturas demo (RITMIA_DEMO): nunca se guardan
    /// porque en demo `save_profile` no escribe.
    fn seed_demo_profile(&mut self) {
        let today = profile::today();
        let p = &mut self.profile;
        p.xp = 1_240;
        p.lessons_completed = 9;
        p.streak = 4;
        p.last_day = today;
        p.current_course = Some("curso-finger-drumming".into());
        for (id, stars) in [
            ("keys-01", 3u8), ("keys-02", 3), ("keys-03", 2), ("keys-06", 2),
            ("pads-01", 3), ("pads-02", 3), ("pads-03", 2), ("pads-05", 1),
        ] {
            p.stars.insert(id.into(), stars);
            if !p.completed_lessons.iter().any(|c| c == id) {
                p.completed_lessons.push(id.into());
            }
            p.best_score.insert(id.into(), 4_200 + stars as u32 * 1_300);
            for step in 1..=4u8 {
                let s = if step <= stars + 1 { stars } else { stars.saturating_sub(1) };
                if s > 0 {
                    p.step_stars.insert(format!("{id}#{step}"), s);
                }
            }
        }
        for (back, mins) in [(0i64, 4u64), (1, 7), (2, 6), (3, 5), (5, 9), (6, 5), (8, 8), (10, 6), (12, 10)] {
            p.practice_secs.insert((today - back).to_string(), mins * 60);
        }
        for a in ["primera", "keys", "pads", "tres-estrellas", "cinco", "racha-3", "objetivo-diario"] {
            if !p.achievements.iter().any(|x| x == a) {
                p.achievements.push(a.into());
            }
        }
    }

    /// Biblioteca de ejemplo SOLO para capturas demo (nunca se guarda:
    /// en demo `save_songs` no escribe).
    fn seed_demo_songs(&mut self, with_import: bool) {
        let chart = |mode: SongMode, bpm: f32, targets: &[u8], bars: usize| {
            let mut events = Vec::new();
            for bar in 0..bars {
                for (i, t) in targets.iter().enumerate() {
                    events.push(ChartEvent {
                        beat: bar as f32 * 4.0 + i as f32 * (4.0 / targets.len() as f32),
                        target: *t,
                        velocity: 100,
                        duration_beats: 0.4,
                    });
                }
            }
            Chart::new(mode, bpm, 4, events)
        };
        let mut audio = SongEntry::new("Mi tema drill (propio)", SongOrigin::ArchivoAudio, SongMode::Pads, 128.0);
        audio.path = Some("mi-tema-drill.mp3".into());
        audio.chart = Some(chart(SongMode::Pads, 128.0, &[12, 14, 13, 14, 12, 14, 15, 14], 12));
        audio.offset_ms = 240.0;
        let mut midi = SongEntry::new("Melodía del faro (MIDI)", SongOrigin::ArchivoMidi, SongMode::Keys, 96.0);
        midi.path = Some("melodia-faro.mid".into());
        midi.chart = Some(chart(SongMode::Keys, 96.0, &[60, 64, 67, 64, 65, 64, 62, 60], 8));
        let mut spotify = SongEntry::new("Canción de Spotify (enlace)", SongOrigin::LinkSpotify, SongMode::Pads, 122.0);
        spotify.url = Some("https://open.spotify.com/track/0000000000000000000000".into());
        spotify.author = Some("Artista de ejemplo".into());
        spotify.chart = Some(chart(SongMode::Pads, 122.0, &[12, 14, 13, 14], 16));
        let mut youtube = SongEntry::new("Vídeo de YouTube (sin chart aún)", SongOrigin::LinkYouTube, SongMode::Keys, 110.0);
        youtube.url = Some("https://www.youtube.com/watch?v=00000000000".into());
        youtube.author = Some("Canal de ejemplo".into());
        self.songs.library.entries = vec![audio, midi, spotify, youtube];
        self.songs.notice = Some("Biblioteca de ejemplo para la captura (no se guarda).".into());
        if with_import {
            // Panel de importación MIDI de ejemplo, sin tocar disco.
            let mut notes = Vec::new();
            for i in 0..64u32 {
                notes.push(songs::MidiNote {
                    beat: i as f32 * 0.5,
                    seconds: i as f32 * 0.25,
                    note: [36u8, 42, 38, 42][(i % 4) as usize],
                    velocity: 100,
                    channel: 9,
                    duration_beats: 0.2,
                });
            }
            let midi_file = MidiFile {
                format: 1,
                ticks_per_beat: 480,
                bpm: 120.0,
                time_signature: (4, 4),
                tracks: vec![
                    songs::MidiTrackInfo {
                        index: 0,
                        name: "Batería".into(),
                        channels: vec![9],
                        notes: notes.clone(),
                        min_note: Some(36),
                        max_note: Some(42),
                        is_percussion: true,
                    },
                    songs::MidiTrackInfo {
                        index: 1,
                        name: "Melodía".into(),
                        channels: vec![0],
                        notes: notes
                            .iter()
                            .map(|n| songs::MidiNote { note: 60 + (n.beat as u8 % 8), channel: 0, ..*n })
                            .collect(),
                        min_note: Some(60),
                        max_note: Some(67),
                        is_percussion: false,
                    },
                ],
                duration_beats: 32.0,
                duration_secs: 16.0,
            };
            self.songs.pending = Some(PendingImport::Midi {
                src: std::path::PathBuf::from("mi-tema.mid"),
                title: "Mi tema".into(),
                midi: midi_file,
                track: 0,
                mode: SongMode::Pads,
                difficulty: ChartDifficulty::Normal,
            });
        }
        self.screen = Screen::Songs;
    }

    fn apply_demo(&mut self, what: &str) {
        match what {
            "keys" | "pads" => {
                let id = if what == "keys" { "keys-06" } else { "pads-10" };
                if let Some(lesson) = self.lessons.iter().find(|l| l.id == id).cloned() {
                    let mut g = Game::new(lesson, false, PlayMode::Tocar, 4, None);
                    let target_beat = if what == "keys" { 4.2 } else { 4.6 };
                    g.offset_beats = target_beat;
                    g.origin = Instant::now();
                    for (i, e) in g.lesson.events.iter().enumerate() {
                        if e.beat < target_beat - 0.4 {
                            // Juicios variados: se ve el recolor por tipo
                            // (verde/naranja/morado/rojo) y el minimapa.
                            match i % 7 {
                                3 => {
                                    g.states[i] = EventState::Hit(Judgement::Early);
                                    g.early += 1;
                                    g.score += 100;
                                }
                                5 => {
                                    g.states[i] = EventState::Hit(Judgement::Late);
                                    g.late += 1;
                                    g.score += 100;
                                }
                                6 => {
                                    g.states[i] = EventState::Missed;
                                    g.miss += 1;
                                }
                                _ => {
                                    g.states[i] = EventState::Hit(Judgement::Perfect);
                                    g.perfect += 1;
                                    g.score += 300;
                                }
                            }
                            g.combo += 1;
                        }
                    }
                    g.max_combo = g.combo;
                    g.frozen_demo = true;
                    g.frozen_beats = target_beat;
                    g.flash = Some((g.lesson.events[0].target, Judgement::Perfect, Instant::now()));
                    let demo_target = g.lesson.events[4].target;
                    g.combo_at = Some(Instant::now());
                    g.push_popup("¡Perfecto!".into(), GREEN, demo_target, true);
                    g.push_burst(demo_target, GREEN);
                    self.game = Some(g);
                    self.screen = Screen::Game;
                }
            }
            "results" => {
                self.results = Some(Results {
                    lesson_id: "keys-06".into(),
                    title: "Melodía del faro".into(),
                    mode: Mode::Keys,
                    score: 8640,
                    precision: 93.0,
                    stars: 3,
                    perfect: 28,
                    early: 2,
                    late: 1,
                    miss: 1,
                    wrong: 0,
                    hold_failures: 1,
                    max_combo: 24,
                    xp_gained: 507,
                    new_achievements: vec!["Perfección".into(), "Combo x20".into()],
                    review: demo_review(),
                    advice: "Predominan las notas tardes (moradas): anticipa el golpe. El compás 3 es el más inconsistente: usa «Practicar esta sección».".into(),
                    play_mode: PlayMode::Tocar,
                    step: 4,
                    unlock_msg: None,
                    completed_run: true,
                    reward: None,
                    streak: 4,
                    judged: 32,
                });
                // Captura con la animación ya asentada (estrellas encendidas).
                self.results_at = Instant::now() - Duration::from_millis(2400);
                self.reward_dismissed = true;
                self.screen = Screen::Results;
            }
            "revision" => {
                self.apply_demo("results");
                self.screen = Screen::Review;
            }
            "practica" => {
                if let Some(lesson) = self.lessons.iter().find(|l| l.id == "pads-09").cloned() {
                    let mut g = Game::new(lesson, false, PlayMode::Practica, 4, Some(LoopRange::new(0, 2)));
                    g.offset_beats = 3.3;
                    g.origin = Instant::now();
                    for (i, e) in g.lesson.events.iter().enumerate() {
                        if e.beat < 2.9 && g.states[i] == EventState::Pending {
                            g.states[i] = EventState::Hit(Judgement::Perfect);
                            g.deltas[i] = Some(12.0);
                            g.perfect += 1;
                            g.combo += 1;
                            g.score += 300;
                        }
                    }
                    g.max_combo = g.combo;
                    g.frozen_demo = true;
                    g.frozen_beats = 3.3;
                    self.game = Some(g);
                    self.screen = Screen::Game;
                }
            }
            "cursos" => self.screen = Screen::Courses,
            "curso" => {
                self.selected_course = Some("curso-finger-drumming");
                self.screen = Screen::CourseDetail;
            }
            "instrumento" | "asignacion" => {
                // Demo: un MPK Mini conectado y detectado (sin hardware real).
                self.screen = Screen::Home;
                self.midi.ports = vec!["MPK mini mk3".into()];
                self.midi.connected = Some("MPK mini mk3".into());
                self.midi.status = "MIDI conectado: MPK mini mk3".into();
                let det = device::detect("MPK mini mk3");
                self.profile.device_maps.insert("MPK mini mk3".into(), det.assignment);
                self.profile.settings.set_device_offset("MPK mini mk3", 38.0);
                self.last_midi = Some((36, 112, Instant::now()));
                self.midi_history = vec![(60, 88), (62, 92), (64, 96), (36, 112)];
                self.held_notes.insert(64);
                self.held_pads.insert(12);
                if what == "asignacion" {
                    self.open_device_setup("MPK mini mk3");
                    if let Some(setup) = &mut self.device_setup {
                        setup.step = 2;
                        setup.tested_pads = [12u8, 13, 14, 8].into_iter().collect();
                        setup.tested_notes = [60u8, 64, 67].into_iter().collect();
                    }
                } else {
                    self.show_instrument = true;
                }
            }
            "largas" => {
                if let Some(lesson) = self.lessons.iter().find(|l| l.id == "keys-17").cloned() {
                    let mut g = Game::new(lesson, false, PlayMode::Tocar, 4, None);
                    // Congelado a mitad de un acorde largo mantenido.
                    g.offset_beats = 2.7;
                    g.origin = Instant::now();
                    for (i, e) in g.lesson.events.iter().enumerate() {
                        if e.beat < 2.0 {
                            g.states[i] = EventState::Hit(Judgement::Perfect);
                            g.perfect += 1;
                            g.score += 300;
                        } else if (e.beat - 2.0).abs() < 0.01 {
                            g.states[i] = EventState::Hit(Judgement::Perfect);
                            g.perfect += 1;
                            g.combo += 1;
                            g.score += 300;
                            g.active_holds.push((
                                i,
                                e.target,
                                e.beat + g.durations[i],
                                Judgement::Perfect,
                            ));
                            self.held_notes.insert(e.target);
                        }
                    }
                    g.max_combo = g.combo;
                    g.frozen_demo = true;
                    g.frozen_beats = 2.7;
                    let demo_target = g.lesson.events[4].target;
                    g.combo_at = Some(Instant::now());
                    g.push_popup("Mantén…".into(), GREEN, demo_target, true);
                    self.game = Some(g);
                    self.screen = Screen::Game;
                }
            }
            "posicion-pads" | "posicion-keys" => {
                let id = if what == "posicion-pads" { "pads-01" } else { "keys-06" };
                if let Some(lesson) = self.lessons.iter().find(|l| l.id == id).cloned() {
                    let mut g = Game::new(lesson, false, PlayMode::Tocar, 2, None);
                    // Paso 2 de verdad: solo los eventos de ese paso.
                    let steps = logic::lesson_steps(&g.lesson.events);
                    g.lesson.events = steps[1].clone();
                    g.durations = derive_durations(&g.lesson, 2);
                    g.phase = Phase::Position;
                    g.frozen_beats = -4.0;
                    self.game = Some(g);
                    self.screen = Screen::Game;
                }
            }
            "calibracion" => {
                self.screen = Screen::Home;
                self.midi.ports = vec!["MPK mini mk3".into()];
                self.midi.connected = Some("MPK mini mk3".into());
                let mut cal = Calibration::new(Some("MPK mini mk3".into()));
                cal.phase = CalibPhase::Verify;
                cal.estimate = Some(CalibrationEstimate {
                    offset_ms: 38.0,
                    used: 9,
                    discarded: 1,
                    spread_ms: 7.0,
                });
                cal.proposed_ms = 38.0;
                cal.verify_results = vec![
                    (4.0, Judgement::Perfect),
                    (-12.0, Judgement::Perfect),
                    (63.0, Judgement::Late),
                    (9.0, Judgement::Perfect),
                    (-58.0, Judgement::Early),
                    (2.0, Judgement::Perfect),
                ];
                self.calibration = Some(cal);
            }
            "pausa" => {
                self.apply_demo("keys");
                if let Some(g) = &mut self.game {
                    g.pause();
                }
            }
            "progreso" => {
                // Datos de ejemplo solo para la captura demo.
                let today = profile::today();
                for (back, mins) in [(0i64, 4u64), (1, 7), (2, 6), (4, 9), (5, 5), (7, 8), (9, 6), (12, 10)] {
                    self.profile.practice_secs.insert((today - back).to_string(), mins * 60);
                }
                self.profile.xp = 640;
                self.profile.lessons_completed = 9;
                self.screen = Screen::Calendar;
            }
            "lessons" | "biblioteca" => {
                self.lib_mode = None;
                self.screen = Screen::Lessons(Mode::Keys);
            }
            "keys-list" => {
                self.lib_mode = Some(Mode::Keys);
                self.screen = Screen::Lessons(Mode::Keys);
            }
            "pads-list" => {
                self.lib_mode = Some(Mode::Pads);
                self.screen = Screen::Lessons(Mode::Pads);
            }
            "songs" => self.seed_demo_songs(false),
            "songs-import" => self.seed_demo_songs(true),
            "settings" | "ajustes" => self.screen = Screen::Settings,
            "logros" | "trofeos" => self.screen = Screen::Achievements,
            "resultados" => self.apply_demo("results"),
            "cuenta-atras" | "countdown" => {
                if let Some(lesson) = self.lessons.iter().find(|l| l.id == "pads-09").cloned() {
                    let mut g = Game::new(lesson, false, PlayMode::Tocar, 4, None);
                    // Congelado en el 3 de la cuenta atrás: todo quieto.
                    g.frozen_demo = true;
                    g.frozen_beats = -2.35;
                    g.offset_beats = -2.35;
                    self.game = Some(g);
                    self.screen = Screen::Game;
                }
            }
            "onboarding" => {
                self.onboarding_step = 0;
                self.onboarding_level = Some("principiante");
                self.onboarding_interests = ["funk", "hip-hop"].into_iter().collect();
                self.onboarding_touched = [12u8, 13, 14].into_iter().collect();
                self.screen = Screen::Onboarding;
            }
            "recompensa" => {
                self.apply_demo("results");
                if let Some(r) = &mut self.results {
                    r.reward = Some((
                        "flame",
                        "¡Protección de racha!".into(),
                        "Reto semanal cumplido: guardas 1 protección para un día sin tocar.".into(),
                    ));
                }
                self.results_at = Instant::now();
                self.reward_dismissed = false;
            }
            "mitad" => {
                self.apply_demo("pads");
                if let Some(g) = &mut self.game {
                    g.half_at = Some(Instant::now() + Duration::from_secs(2));
                    g.half_shown = true;
                }
            }
            "celebracion" => {
                self.apply_demo("results");
                // A mitad de la animación: estrellas encendiéndose.
                self.results_at = Instant::now() - Duration::from_millis(1500);
            }
            "onboarding-2" | "onboarding-3" | "onboarding-4" => {
                self.apply_demo("onboarding");
                self.onboarding_step = what
                    .rsplit('-')
                    .next()
                    .and_then(|n| n.parse::<u8>().ok())
                    .map(|n| n.saturating_sub(1))
                    .unwrap_or(0);
            }
            "inicio" | "home" => self.screen = Screen::Home,
            _ => self.screen = Screen::Home,
        }
    }

    /// Cambia de pantalla reiniciando la transición suave.
    fn go(&mut self, screen: Screen) {
        if self.screen != screen {
            self.screen = screen;
            self.nav_at = Instant::now();
        }
    }

    /// Estrellas por paso de una lección, en orden Paso 1..4.
    fn step_stars_for(&self, lesson_id: &str) -> [u8; 4] {
        let mut out = [0u8; 4];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self
                .profile
                .step_stars
                .get(&format!("{}#{}", lesson_id, i + 1))
                .copied()
                .unwrap_or(0);
        }
        out
    }

    /// Paso con el que arranca una lección: la elección manual de esta
    /// sesión si la hay; si no, su primer paso sin completar.
    fn step_for(&self, lesson_id: &str) -> u8 {
        self.manual_steps
            .get(lesson_id)
            .copied()
            .unwrap_or_else(|| next_step_for_stars(self.step_stars_for(lesson_id)))
            .clamp(1, 4)
    }

    fn apply_music_volume(&mut self) {
        self.audio.set_music_volume(if self.profile.settings.music_enabled {
            self.profile.settings.music_volume
        } else {
            0.0
        });
        if !self.profile.settings.music_enabled {
            self.audio.clear_music();
        }
    }

    fn save_profile(&mut self) {
        if self.demo {
            return;
        }
        // Máximo una escritura cada 350 ms: arrastrar un slider en
        // Ajustes escribía el JSON entero en cada frame.
        if self.last_profile_save.elapsed() >= Duration::from_millis(350) {
            self.profile.save();
            self.last_profile_save = Instant::now();
            self.profile_dirty = false;
        } else {
            self.profile_dirty = true;
        }
    }

    fn flush_profile_save(&mut self) {
        if self.profile_dirty
            && self.last_profile_save.elapsed() >= Duration::from_millis(350)
        {
            self.save_profile();
        }
    }

    fn start_lesson(&mut self, mut lesson: Lesson, preview: bool, play_mode: PlayMode, step: u8, loop_range: Option<LoopRange>) {
        let step = step.clamp(1, 4);
        if step < 4 {
            let steps = logic::lesson_steps(&lesson.events);
            lesson.events = steps[(step - 1) as usize].clone();
        }
        let mut game = Game::new(lesson, preview, play_mode, step, loop_range);
        // Enlaces: sin pantalla de posición, para que la cuenta atrás
        // coincida con dar al play en el navegador.
        let suppress = std::mem::take(&mut self.suppress_position);
        if self.profile.settings.show_position_screen && !self.demo && !suppress {
            game.start_preview = preview;
            game.phase = Phase::Position;
            game.frozen_beats = -4.0;
        }
        self.audio.clear_music();
        self.audio.stop_sample();
        self.game = Some(game);
        self.listen = None;
        self.mouse_held_note = None;
        self.screen = Screen::Game;
        self.nav_at = Instant::now();
        self.show_instrument = false;
        self.held_notes.clear();
        self.held_pads.clear();
    }

    /// Entrada tocada (MIDI, teclado o ratón). target = nota MIDI o pad.
    /// `at` es el instante real del golpe (timestamp MIDI / tecla), no el
    /// del repintado, y el juicio aplica el offset de esa fuente.
    fn handle_input(&mut self, mode: Mode, target: u8, velocity: u8, at: Instant, source: InputSource) {
        match mode {
            Mode::Keys => {
                self.audio.piano(target, velocity);
                self.held_notes.insert(target);
            }
            Mode::Pads => {
                self.audio.drum(target, velocity);
                self.held_pads.insert(target);
            }
        }
        let offset_ms = match source {
            InputSource::Midi => self
                .profile
                .settings
                .offset_for_device(self.midi.connected.as_deref()),
            InputSource::KeyboardMouse => self.profile.settings.offset_for_keyboard(),
        };
        if let Some(g) = &mut self.game {
            if g.lesson.mode != mode {
                return;
            }
            if g.phase != Phase::Playing {
                g.flash = Some((target, Judgement::Perfect, Instant::now()));
                return;
            }
            let beats = g.beats_at(at);
            // Cuenta atrás (también la de una sección que empieza en el
            // compás N): tocar ahí no puntúa ni cuenta como fallo.
            let end_beat = g
                .loop_range
                .map(|l| l.end_beat())
                .unwrap_or_else(|| g.lesson.total_beats());
            if beats < g.start_beat() || beats > end_beat + 1.0 {
                g.flash = Some((target, Judgement::Perfect, Instant::now()));
                return;
            }
            if g.wait_mode {
                // Wait Mode: la secuencia espera en la nota requerida.
                let earliest = g
                    .lesson
                    .events
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| g.states[*i] == EventState::Pending)
                    .map(|(_, e)| e.beat)
                    .fold(f32::INFINITY, f32::min);
                if !earliest.is_finite() {
                    return;
                }
                if !g.waiting {
                    g.feedback = Some(("Wait Mode: espera a que la nota llegue a la línea".into(), MUTED, Instant::now()));
                    return;
                }
                let hit_idx = g.lesson.events.iter().enumerate().position(|(i, e)| {
                    g.states[i] == EventState::Pending && (e.beat - earliest).abs() < 0.001 && e.target == target
                });
                match hit_idx {
                    Some(i) => {
                        g.states[i] = EventState::Hit(Judgement::Perfect);
                        g.note_anim[i] = Some((Instant::now(), Judgement::Perfect));
                        g.deltas[i] = Some(0.0);
                        g.perfect += 1;
                        g.combo += 1;
                        g.max_combo = g.max_combo.max(g.combo);
                        g.score += 100;
                        g.flash = Some((target, Judgement::Perfect, Instant::now()));
                        g.combo_at = Some(Instant::now());
                        g.push_popup("¡Perfecto!".into(), GREEN, target, false);
                        g.push_burst(target, GREEN);
                        g.feedback = Some(("¡Correcta! Sigue".into(), GREEN, Instant::now()));
                        let more_at_beat = g.lesson.events.iter().enumerate().any(|(j, e)| {
                            g.states[j] == EventState::Pending && (e.beat - earliest).abs() < 0.001
                        });
                        if !more_at_beat {
                            g.waiting = false;
                            g.offset_beats = earliest;
                            g.origin = Instant::now();
                            g.last_beat_int = i32::MIN;
                        }
                    }
                    None => {
                        let needed = g
                            .lesson
                            .events
                            .iter()
                            .enumerate()
                            .find(|(i, e)| g.states[*i] == EventState::Pending && (e.beat - earliest).abs() < 0.001)
                            .map(|(_, e)| match g.lesson.mode {
                                Mode::Keys => lessons::note_name(e.target),
                                Mode::Pads => format!("pad {} ({})", e.target + 1, lessons::pad_sound_name(e.target)),
                            })
                            .unwrap_or_default();
                        g.flash = Some((target, Judgement::Miss, Instant::now()));
                        g.feedback = Some((format!("Wait Mode: toca {needed}"), ORANGE, Instant::now()));
                    }
                }
                return;
            }
            // Evento pendiente más cercano con ese objetivo.
            let mut best: Option<(usize, f32)> = None;
            for (i, e) in g.lesson.events.iter().enumerate() {
                if e.target == target && g.states[i] == EventState::Pending {
                    let delta_ms = latency::corrected_delta(
                        (beats - e.beat) * g.ms_per_beat(),
                        offset_ms,
                    );
                    if best.map(|(_, d)| delta_ms.abs() < d.abs()).unwrap_or(true) {
                        best = Some((i, delta_ms));
                    }
                }
            }
            match best {
                Some((i, delta_ms)) if scoring::judge(delta_ms) != Judgement::Miss => {
                    // delta_ms ya viene corregido con el offset de la fuente.
                    let j = scoring::judge_with_offset(delta_ms + offset_ms, offset_ms);
                    g.states[i] = EventState::Hit(j);
                    g.note_anim[i] = Some((Instant::now(), j));
                    g.deltas[i] = Some(delta_ms);
                    g.combo += 1;
                    g.max_combo = g.max_combo.max(g.combo);
                    g.score += scoring::points(j) + (g.combo.min(20) * 5);
                    let (label, color) = match j {
                        Judgement::Perfect => {
                            g.perfect += 1;
                            ("¡Perfecto!", GREEN)
                        }
                        Judgement::Early => {
                            g.early += 1;
                            ("Adelantado", ORANGE)
                        }
                        Judgement::Late => {
                            g.late += 1;
                            ("Tarde", PURPLE)
                        }
                        Judgement::Miss => unreachable!(),
                    };
                    g.flash = Some((target, j, Instant::now()));
                    g.combo_at = Some(Instant::now());
                    // Nota larga: hay que mantenerla hasta que la línea
                    // termine de cruzar (juicio de suelta en release_input).
                    if g.lesson.mode == Mode::Keys && g.durations[i] >= LONG_NOTE_BEATS {
                        g.active_holds.retain(|(_, t, _, _)| *t != target);
                        g.active_holds.push((
                            i,
                            target,
                            g.lesson.events[i].beat + g.durations[i],
                            j,
                        ));
                    }
                    let big = j == Judgement::Perfect || g.combo % 10 == 0;
                    g.push_popup(format!("{label}  {delta_ms:+.0} ms"), color, target, big);
                    g.push_burst(target, color);
                    if g.combo > 0 && g.combo % 20 == 0 {
                        g.push_popup(format!("¡Combo x{}!", g.combo), ORANGE, target, true);
                    }
                    g.feedback = Some((format!("{label} ({delta_ms:+.0} ms)"), color, Instant::now()));
                }
                _ => {
                    g.wrong += 1;
                    g.combo = 0;
                    g.flash = Some((target, Judgement::Miss, Instant::now()));
                    g.push_popup("Fallo".into(), RED, target, false);
                    g.push_burst(target, RED);
                    g.feedback = Some(("Fallo: nota equivocada o fuera de tiempo".into(), RED, Instant::now()));
                }
            }
        }
    }

    /// Soltar una tecla/pad. En Keys, si había una nota larga en
    /// mantenimiento, se juzga la suelta: soltar antes de tiempo es un
    /// fallo parcial (pierde la mitad de los puntos del inicio, el combo
    /// se reduce a la mitad en vez de romperse y cuenta en resultados y
    /// revisión); mantener hasta el final da un bonus.
    fn release_input(&mut self, mode: Mode, target: u8, at: Instant) {
        match mode {
            Mode::Keys => {
                self.held_notes.remove(&target);
            }
            Mode::Pads => {
                self.held_pads.remove(&target);
                return;
            }
        }
        if let Some(g) = &mut self.game {
            if g.phase == Phase::Paused {
                // Soltar en pausa no regala ni cancela el mantenimiento:
                // al reanudar, advance_game comprueba si sigue agarrada.
                return;
            }
            if g.phase != Phase::Playing {
                g.active_holds.retain(|(_, t, _, _)| *t != target);
                return;
            }
            let Some(pos) = g.active_holds.iter().position(|(_, t, _, _)| *t == target) else {
                return;
            };
            let (idx, _, end_beat, start_judgement) = g.active_holds.remove(pos);
            let beats = g.beats_at(at);
            // Tolerancia de suelta: 0,15 pulsos o 120 ms, lo mayor.
            let tolerance = (120.0 / g.ms_per_beat()).max(0.15);
            if beats >= end_beat - tolerance {
                g.score += 50;
                if g.durations[idx] >= 1.5 {
                    g.push_popup("¡Mantenida! +50".into(), GREEN, target, false);
                }
                g.feedback = Some(("Nota larga mantenida hasta el final".into(), GREEN, Instant::now()));
            } else {
                g.hold_failures += 1;
                g.hold_failed[idx] = true;
                let penalty = scoring::points(start_judgement) / 2;
                g.score = g.score.saturating_sub(penalty);
                g.combo /= 2;
                if start_judgement == Judgement::Perfect {
                    g.perfect = g.perfect.saturating_sub(1);
                    g.late += 1;
                }
                g.flash = Some((target, Judgement::Late, Instant::now()));
                g.push_popup("Suelta antes de tiempo".into(), ORANGE, target, false);
                g.feedback = Some((
                    "Fallo de mantenimiento: mantén la tecla hasta que la línea termine".into(),
                    ORANGE,
                    Instant::now(),
                ));
            }
        }
    }

    /// Asignación del dispositivo conectado (guardada o detectada).
    fn current_assignment(&self) -> Option<DeviceAssignment> {
        let name = self.midi.connected.as_ref()?;
        if let Some(saved) = self.profile.device_maps.get(name) {
            return Some(saved.clone());
        }
        let det = device::detect(name);
        if det.confidence != Confidence::Unknown {
            Some(det.assignment)
        } else {
            None
        }
    }

    /// Al conectar: detecta el modelo, aplica su asignación automática
    /// (guardada por dispositivo) y, si es nuevo, propone la configuración
    /// guiada paso a paso.
    fn apply_connected_device(&mut self, name: &str, open_setup: bool) {
        let det = device::detect(name);
        if !self.profile.device_maps.contains_key(name)
            && det.confidence != Confidence::Unknown
        {
            self.profile
                .device_maps
                .insert(name.to_string(), det.assignment.clone());
            self.save_profile();
        }
        if let Some(assignment) = self.current_assignment() {
            if let Some(low) = assignment.key_low {
                // La fila A–K arranca en la octava grave del instrumento.
                let base = (low as i32).clamp(36, 60);
                self.octave_base = (base - base.rem_euclid(12)) as u8;
            }
            self.status_msg = Some(format!(
                "Detectado: {} · {} · {} pads asignados. Desfase {:.0} ms.",
                assignment.model,
                det.kind.label(),
                assignment.assigned_pads(),
                self.profile.settings.offset_for_device(Some(name))
            ));
        } else {
            self.status_msg = Some(
                "Dispositivo no reconocido: usa el asistente guiado para asignarlo en 4 toques."
                    .into(),
            );
        }
        if open_setup {
            self.open_device_setup(name);
        }
    }

    fn open_device_setup(&mut self, name: &str) {
        let detected = device::detect(name);
        let assignment = self
            .profile
            .device_maps
            .get(name)
            .cloned()
            .unwrap_or_else(|| detected.assignment.clone());
        self.device_setup = Some(DeviceSetup {
            device_name: name.to_string(),
            detected,
            assignment,
            step: 1,
            learn_target: None,
            wizard: None,
            tested_pads: HashSet::new(),
            tested_notes: HashSet::new(),
            saved: false,
            message: None,
        });
        self.show_instrument = false;
    }

    fn start_calibration(&mut self, source_device: Option<String>) {
        self.calibration = Some(Calibration::new(source_device));
        self.show_instrument = false;
    }

    /// Un toque dentro del asistente de calibración (MIDI o teclado/ratón).
    fn calib_tap(&mut self, at: Instant) {
        let mut finish_listening = false;
        if let Some(cal) = &mut self.calibration {
            match cal.phase {
                CalibPhase::Listening => {
                    if let Some(started) = cal.started {
                        let t_ms = at.duration_since(started).as_secs_f32() * 1000.0;
                        if cal.session.tap(t_ms).is_some() {
                            self.audio.piano(72, 64);
                            if cal.session.taps() >= CALIB_TARGET_TAPS {
                                finish_listening = true;
                            }
                        }
                    }
                }
                CalibPhase::Verify => {
                    if let Some(started) = cal.verify_started {
                        let t_ms = at.duration_since(started).as_secs_f32() * 1000.0;
                        if let Some(raw) = cal.verify_session.tap(t_ms) {
                            let (corrected, judgement) =
                                latency::verify_judgement(raw, cal.proposed_ms);
                            cal.verify_results.push((corrected, judgement));
                            self.audio.piano(72, 64);
                        }
                    }
                }
                _ => {}
            }
        }
        if finish_listening {
            self.calib_finish_listening();
        }
    }

    fn calib_finish_listening(&mut self) {
        if let Some(cal) = &mut self.calibration {
            match cal.session.estimate() {
                Some(est) => {
                    cal.proposed_ms = est.offset_ms;
                    cal.estimate = Some(est);
                    cal.phase = CalibPhase::Review;
                    cal.message = None;
                }
                None => {
                    cal.phase = CalibPhase::Intro;
                    cal.message = Some(
                        "No han llegado suficientes toques válidos. Inténtalo otra vez tocando justo con cada clic."
                            .into(),
                    );
                }
            }
        }
    }

    /// Reloj del asistente: clics regulares y fin de la escucha por tiempo.
    fn calib_tick(&mut self, ctx: &egui::Context) {
        let mut clicks: Vec<bool> = Vec::new();
        let mut finish = false;
        if let Some(cal) = &mut self.calibration {
            let (started, last_click, active) = match cal.phase {
                CalibPhase::Listening => (cal.started, &mut cal.last_click_beat, true),
                CalibPhase::Verify => (cal.verify_started, &mut cal.verify_last_click, true),
                _ => (None, &mut cal.last_click_beat, false),
            };
            if active {
                if let Some(started) = started {
                    let elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
                    let beat = (elapsed_ms / CALIB_INTERVAL_MS).floor() as i32;
                    let max_beat = CALIB_COUNT_IN as i32 + CALIB_TARGET_TAPS as i32 + 3;
                    if beat > *last_click && beat <= max_beat {
                        for b in (*last_click + 1)..=beat {
                            if b >= 0 {
                                clicks.push(b.rem_euclid(4) == 0);
                            }
                        }
                        *last_click = beat;
                    }
                    if cal.phase == CalibPhase::Listening
                        && elapsed_ms > (CALIB_COUNT_IN as f32 + 14.0) * CALIB_INTERVAL_MS
                    {
                        finish = true;
                    }
                    ctx.request_repaint();
                }
            }
        }
        let kind = self.profile.settings.metronome_sound;
        for accent_click in clicks {
            self.audio.click_kind(accent_click, kind);
        }
        if finish {
            self.calib_finish_listening();
        }
    }

    fn poll_midi(&mut self) {
        while let Ok(ev) = self.midi.rx.try_recv() {
            let device_name = self.midi.connected.clone();
            if !ev.on {
                let transpose = self
                    .current_assignment()
                    .map(|a| a.transpose)
                    .unwrap_or(0);
                let note = (ev.note as i16 + transpose as i16).clamp(0, 127) as u8;
                self.held_notes.remove(&ev.note);
                self.held_notes.remove(&note);
                self.release_input(Mode::Keys, note, ev.at);
                if let Some(pad) =
                    self.profile.pad_for_device_note(device_name.as_deref(), ev.note)
                {
                    self.release_input(Mode::Pads, pad, ev.at);
                }
                continue;
            }
            // Prueba en directo del modal de instrumento.
            self.last_midi = Some((ev.note, ev.velocity, Instant::now()));
            self.midi_history.push((ev.note, ev.velocity));
            if self.midi_history.len() > 8 {
                self.midi_history.remove(0);
            }
            self.held_notes.insert(ev.note);
            if let Some(pad) = self.profile.pad_for_device_note(device_name.as_deref(), ev.note) {
                self.held_pads.insert(pad);
            }

            // 1) Calibración: cualquier golpe cuenta como toque al clic.
            if self.calibration.is_some() {
                self.calib_tap(ev.at);
                continue;
            }

            // 2) Configuración guiada: asistente, learn y comprobación.
            if self.device_setup.is_some() {
                self.setup_midi_note(ev.note, ev.velocity);
                continue;
            }

            // 2b) Grabación a golpes en «Mis canciones»: el MIDI graba.
            if self.screen == Screen::Songs
                && self
                    .songs
                    .tap
                    .as_ref()
                    .map(|t| t.started.is_some())
                    .unwrap_or(false)
            {
                let tap_mode = self.songs.tap.as_ref().unwrap().mode.to_mode();
                match tap_mode {
                    Mode::Keys => {
                        let transpose = self
                            .current_assignment()
                            .map(|a| a.transpose)
                            .unwrap_or(0);
                        let note =
                            (ev.note as i16 + transpose as i16).clamp(0, 127) as u8;
                        self.tap_hit(Mode::Keys, note, ev.velocity, ev.at);
                    }
                    Mode::Pads => {
                        let pad = self
                            .profile
                            .pad_for_device_note(device_name.as_deref(), ev.note)
                            .or_else(|| {
                                if ev.channel == 9 {
                                    device::pad_for_gm_note(ev.note)
                                } else {
                                    None
                                }
                            });
                        if let Some(pad) = pad {
                            self.tap_hit(Mode::Pads, pad, ev.velocity, ev.at);
                        }
                    }
                }
                continue;
            }

            // 3) Learn manual de Ajustes (ajuste fino).
            if let Some(pad) = self.learn_pad.take() {
                for p in self.profile.pad_map.iter_mut() {
                    if *p == Some(ev.note) {
                        *p = None;
                    }
                }
                self.profile.pad_map[pad as usize] = Some(ev.note);
                if let Some(name) = &device_name {
                    let entry = self
                        .profile
                        .device_maps
                        .entry(name.clone())
                        .or_insert_with(|| device::detect(name).assignment);
                    entry.learn_pad(pad, ev.note);
                }
                self.save_profile();
                self.status_msg = Some(format!(
                    "Pad {} asignado a la nota MIDI {} ({})",
                    pad + 1,
                    ev.note,
                    lessons::note_name(ev.note)
                ));
                self.audio.drum(pad, ev.velocity);
                continue;
            }

            // 4) Juego o prueba libre. Keys aplica la transposición guardada.
            let transpose = self
                .current_assignment()
                .map(|a| a.transpose)
                .unwrap_or(0);
            let note = (ev.note as i16 + transpose as i16).clamp(0, 127) as u8;
            match self.screen {
                Screen::Game => {
                    if let Some(g) = &self.game {
                        match g.lesson.mode {
                            Mode::Keys => self.handle_input(
                                Mode::Keys,
                                note,
                                ev.velocity,
                                ev.at,
                                InputSource::Midi,
                            ),
                            Mode::Pads => {
                                if let Some(pad) = self
                                    .profile
                                    .pad_for_device_note(device_name.as_deref(), ev.note)
                                {
                                    self.handle_input(
                                        Mode::Pads,
                                        pad,
                                        ev.velocity,
                                        ev.at,
                                        InputSource::Midi,
                                    );
                                } else if ev.channel == 9 {
                                    // Percusión General MIDI sin asignar.
                                    if let Some(pad) = device::pad_for_gm_note(ev.note) {
                                        self.handle_input(
                                            Mode::Pads,
                                            pad,
                                            ev.velocity,
                                            ev.at,
                                            InputSource::Midi,
                                        );
                                    }
                                } else {
                                    self.status_msg = Some(format!(
                                        "Nota MIDI {} sin pad asignado: abre «Configuración guiada» en Instrumento.",
                                        ev.note
                                    ));
                                }
                            }
                        }
                    }
                }
                _ => {
                    // Fuera de juego, el MIDI suena como piano (para probar).
                    self.audio.piano(note, ev.velocity);
                }
            }
        }
    }

    /// Nota física dentro de la configuración guiada.
    fn setup_midi_note(&mut self, note: u8, velocity: u8) {
        let mut sound_pad: Option<u8> = None;
        let mut sound_note: Option<u8> = None;
        if let Some(setup) = &mut self.device_setup {
            setup.tested_notes.insert(note);
            if let Some(pad) = setup.assignment.pad_for_note(note) {
                setup.tested_pads.insert(pad);
                sound_pad = Some(pad);
            }
            // Asistente guiado (desconocidos): 4 toques indicados en orden.
            if let Some(wizard) = &mut setup.wizard {
                wizard.taps.push(note);
                sound_note = Some(note);
                if wizard.taps.len() >= 4 {
                    let taps: [u8; 4] = [
                        wizard.taps[0],
                        wizard.taps[1],
                        wizard.taps[2],
                        wizard.taps[3],
                    ];
                    let mode = wizard.mode;
                    setup.wizard = None;
                    match mode {
                        Mode::Pads => {
                            let (map, desc) = device::deduce_pad_map(taps);
                            setup.assignment.pad_map = map;
                            setup.assignment.layout = desc.clone();
                            setup.message = Some(format!("Asistente: {desc}. Comprueba que coincide."));
                        }
                        Mode::Keys => {
                            let (lo, hi, transpose, desc) = device::deduce_keys(taps);
                            setup.assignment.key_low = lo;
                            setup.assignment.key_high = hi;
                            setup.assignment.transpose = transpose;
                            setup.message = Some(format!("Asistente: {desc}. Comprueba que coincide."));
                        }
                    }
                    setup.step = 2;
                }
            } else if let Some(target) = setup.learn_target.take() {
                match target {
                    SetupTarget::Pad(pad) => {
                        setup.assignment.learn_pad(pad, note);
                        setup.tested_pads.insert(pad);
                        sound_pad = Some(pad);
                        setup.message = Some(format!(
                            "Pad {} asignado a la nota MIDI {} ({}).",
                            pad + 1,
                            note,
                            lessons::note_name(note)
                        ));
                    }
                    SetupTarget::Key(expected) => {
                        let transpose =
                            (expected as i16 - note as i16).clamp(-24, 24) as i8;
                        setup.assignment.transpose = transpose;
                        setup.message = Some(format!(
                            "Tecla {} corregida: tu instrumento envía {} y se transpone {:+} semitonos.",
                            lessons::note_name(expected),
                            lessons::note_name(note),
                            transpose
                        ));
                        sound_note = Some(expected);
                    }
                }
            } else if sound_pad.is_none() {
                sound_note = Some(
                    (note as i16 + setup.assignment.transpose as i16).clamp(0, 127) as u8,
                );
            }
        }
        if let Some(pad) = sound_pad {
            self.held_pads.insert(pad);
            self.audio.drum(pad, velocity);
        } else if let Some(n) = sound_note {
            self.audio.piano(n, velocity);
        }
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        let mut msgs = Vec::new();
        if let Some(rx) = &self.update_rx {
            while let Ok(m) = rx.try_recv() {
                msgs.push(m);
            }
        }
        for m in msgs {
            match m {
                UpdateMsg::Checking => self.update_state = UpdateState::Checking,
                UpdateMsg::UpToDate => self.update_state = UpdateState::UpToDate,
                UpdateMsg::Available(rel) => {
                    self.update_state = UpdateState::Available(rel);
                    self.banner_dismissed = false;
                }
                UpdateMsg::Progress(s) => self.update_state = UpdateState::Working(s),
                UpdateMsg::Error(e) => self.update_state = UpdateState::Error(e),
                UpdateMsg::Installing => {
                    self.update_state = UpdateState::Working("Instalando y reiniciando…".into());
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn advance_game(&mut self) {
        // Una nota no se marca fallada hasta que ni con la latencia
        // calibrada podría llegar el golpe que la acierta.
        let offset_allowance_ms = self
            .profile
            .settings
            .offset_for_device(self.midi.connected.as_deref())
            .max(self.profile.settings.offset_for_keyboard())
            .max(0.0);
        let metronome_on = self.profile.settings.metronome;
        let subdiv = self.profile.settings.metronome_subdiv.max(1) as f32;
        let metro_kind = self.profile.settings.metronome_sound;
        let mut finish = false;
        let mut clicks: Vec<bool> = Vec::new();
        let mut preview_sounds: Vec<(Mode, u8)> = Vec::new();
        // Música de fondo programada: (kind, velocidad, dur_secs, retardo_secs)
        let mut music_events: Vec<(BackingKind, u8, f32, f32)> = Vec::new();
        let mut stop_music = false;
        let music_enabled = self.profile.settings.music_enabled;
        // Fondo de «Mis canciones»: archivo sincronizado, enlace (silencio
        // aquí, suena el reproductor oficial) o base generada (MIDI).
        let playback_kind = self.song_playback.as_ref().map(|p| p.kind.clone());
        let held_notes = self.held_notes.clone();
        let suppress_preview = matches!(
            playback_kind,
            Some(PlaybackKind::Audio { .. }) | Some(PlaybackKind::Link { .. })
        );
        if let Some(g) = &mut self.game {
            if g.frozen_demo {
                return;
            }
            if g.phase == Phase::Paused
                || g.phase == Phase::PreviewDone
                || g.phase == Phase::Position
                || g.waiting
            {
                // Pausa / Wait Mode / posición: la música se para con el
                // tiempo y el cursor vuelve al punto congelado para
                // reanudar sincronizada (en Wait Mode no suena base).
                if g.music_sounding {
                    stop_music = true;
                    g.music_sounding = false;
                }
                g.music_cursor = g.display_beats();
                if stop_music {
                    self.audio.clear_music();
                }
                // El archivo importado también se para con el tiempo;
                // al reanudar arranca desde el pulso actual.
                if let Some(p) = &mut self.song_playback {
                    if p.sample_playing {
                        self.audio.stop_sample();
                        p.sample_playing = false;
                    }
                }
                return;
            }
            // La música no empieza hasta que empieza el tiempo (t=0 tras
            // la cuenta atrás), igual que el movimiento. Al reiniciar o
            // dar la vuelta al bucle, se para y se reprograma desde el inicio.
            {
                let beats_now = g.beats_now();
                let start = g.start_beat();
                if beats_now < start {
                    if g.music_sounding {
                        stop_music = true;
                        g.music_sounding = false;
                    }
                    g.music_cursor = start - 0.001;
                    if let Some(p) = &mut self.song_playback {
                        if p.sample_playing {
                            self.audio.stop_sample();
                            p.sample_playing = false;
                        }
                        p.last_beats = beats_now;
                    }
                } else if matches!(g.phase, Phase::Playing | Phase::Preview)
                    && matches!(playback_kind, Some(PlaybackKind::Audio { .. }))
                {
                    // Archivo importado: arranca en t=0 tras la cuenta
                    // atrás (posición = offset + pulso × segundos/pulso),
                    // se para en pausa y al reanudar sigue desde el pulso
                    // actual; bucle o cambio de tempo lo recolocan.
                    if let Some(PlaybackKind::Audio { samples, sample_rate, offset_secs }) =
                        &playback_kind
                    {
                        if !music_enabled {
                            if let Some(p) = &mut self.song_playback {
                                if p.sample_playing {
                                    self.audio.stop_sample();
                                    p.sample_playing = false;
                                }
                            }
                        } else if let Some(p) = &mut self.song_playback {
                            let jump_back = beats_now < p.last_beats - 0.75;
                            let tempo_changed = (g.tempo_pct - p.last_tempo_pct).abs() > 0.5;
                            if !p.sample_playing || jump_back || tempo_changed {
                                let file_secs = offset_secs
                                    + beats_now.max(0.0) * 60.0 / g.lesson.bpm.max(1.0);
                                self.audio.play_sample(
                                    samples.clone(),
                                    *sample_rate,
                                    file_secs,
                                    0.0,
                                    g.tempo_pct / 100.0,
                                );
                                p.sample_playing = true;
                                p.last_tempo_pct = g.tempo_pct;
                            }
                        }
                    }
                    if let Some(p) = &mut self.song_playback {
                        p.last_beats = beats_now;
                    }
                    g.music_sounding = music_enabled;
                } else if matches!(playback_kind, Some(PlaybackKind::Link { .. })) {
                    // Enlace: suena el reproductor oficial en el navegador;
                    // aquí no se genera base que lo tape ni lo duplique.
                    if g.music_sounding {
                        stop_music = true;
                        g.music_sounding = false;
                    }
                    g.music_cursor = beats_now;
                } else if music_enabled
                    && matches!(g.phase, Phase::Playing | Phase::Preview)
                {
                    if beats_now < g.music_cursor - 1.0 {
                        // Salto atrás (bucle): reprogramar desde el inicio.
                        stop_music = true;
                        g.music_cursor = start - 0.001;
                    }
                    if beats_now - g.music_cursor > 2.0 {
                        // Lag/suspensión: la base atrasada se salta, no
                        // suena toda de golpe al volver.
                        stop_music = true;
                        g.music_cursor = beats_now - 0.001;
                    }
                    let bps = g.beats_per_sec().max(0.1);
                    let lookahead = 0.12 * bps; // 120 ms de antelación
                    let horizon = beats_now + lookahead;
                    let end_beat = g
                        .loop_range
                        .map(|l| l.end_beat())
                        .unwrap_or_else(|| g.lesson.total_beats());
                    let first_bar = (g.music_cursor / 4.0).floor().max(0.0) as u32;
                    let last_bar = (horizon / 4.0).floor().max(0.0) as u32;
                    for bar in first_bar..=last_bar {
                        for ev in audio::backing_pattern_lesson(
                            g.lesson.id,
                            g.lesson.genre,
                            g.lesson.mode == Mode::Pads,
                            bar,
                            g.step,
                        ) {
                            let at = bar as f32 * 4.0 + ev.offset;
                            if at > g.music_cursor && at <= horizon && at < end_beat {
                                let delay = ((at - beats_now) / bps).max(0.0);
                                music_events.push((
                                    ev.kind,
                                    ev.velocity,
                                    ev.dur_beats / bps,
                                    delay,
                                ));
                            }
                        }
                    }
                    if horizon > g.music_cursor {
                        g.music_cursor = horizon;
                    }
                    g.music_sounding = true;
                }
            }
            let beats = g.beats_now();
            // Metrónomo con subdivisiones: click al cruzar cada subdivisión.
            let sub_int = (beats * subdiv).floor() as i32;
            if g.last_beat_int == i32::MIN {
                g.last_beat_int = sub_int;
            } else if sub_int > g.last_beat_int {
                // Tras un lag/suspensión no se disparan decenas de clics
                // atrasados de golpe: solo el actual.
                let from = if sub_int - g.last_beat_int > 8 {
                    sub_int
                } else {
                    g.last_beat_int + 1
                };
                for b in from..=sub_int {
                    if metronome_on && beats >= -4.0 {
                        let on_beat = (b as f32 / subdiv).fract().abs() < 0.001;
                        let beat_num = (b as f32 / subdiv).round() as i32;
                        clicks.push(on_beat && beat_num.rem_euclid(4) == 0);
                    }
                }
                g.last_beat_int = sub_int;
            }
            let end_beat = g.loop_range.map(|l| l.end_beat()).unwrap_or_else(|| g.lesson.total_beats());
            if g.phase == Phase::Preview {
                for (i, e) in g.lesson.events.iter().enumerate() {
                    if g.states[i] == EventState::Pending && beats >= e.beat {
                        g.states[i] = EventState::Previewed;
                        // Con archivo/enlace ya suena la canción: no
                        // dupliques sus notas con el sintetizador.
                        if !suppress_preview {
                            preview_sounds.push((g.lesson.mode, e.target));
                        }
                    }
                }
                if beats > end_beat {
                    g.frozen_beats = beats;
                    g.phase = Phase::PreviewDone;
                }
            } else if g.phase == Phase::Playing && beats >= 0.0 {
                if g.wait_mode {
                    // Wait Mode: congela el tiempo en la nota requerida.
                    let earliest = g
                        .lesson
                        .events
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| g.states[*i] == EventState::Pending)
                        .map(|(_, e)| e.beat)
                        .fold(f32::INFINITY, f32::min);
                    if earliest.is_finite() && beats >= earliest {
                        g.waiting = true;
                        g.used_wait = true;
                        g.frozen_beats = earliest;
                        g.feedback = Some(("Wait Mode: toca la nota de la línea".into(), accent(), Instant::now()));
                    }
                } else {
                    // Fallos: notas que pasaron la ventana.
                    let window_beats =
                        (scoring::WINDOW_MS + offset_allowance_ms) / g.ms_per_beat();
                    let mut missed_targets: Vec<u8> = Vec::new();
                    for (i, e) in g.lesson.events.iter().enumerate() {
                        if g.states[i] == EventState::Pending && beats > e.beat + window_beats {
                            g.states[i] = EventState::Missed;
                            g.note_anim[i] = Some((Instant::now(), Judgement::Miss));
                            g.miss += 1;
                            g.combo = 0;
                            missed_targets.push(e.target);
                            g.feedback = Some(("Fallo: se te pasó una nota".into(), RED, Instant::now()));
                        }
                    }
                    for target in missed_targets {
                        g.push_popup("Fallo".into(), RED, target, false);
                    }
                }
                // Mitad de la lección: aviso breve no bloqueante, una
                // sola vez por vuelta, sin parar la música ni el tiempo.
                g.check_half(beats);
                // Nota larga cuya tecla ya no está agarrada (soltada en
                // pausa): fallo de mantenimiento al reanudar, no bonus.
                let tolerance = (120.0 / g.ms_per_beat()).max(0.15);
                let mut dropped_holds: Vec<(usize, u8, Judgement)> = Vec::new();
                g.active_holds.retain(|(idx, target, end_beat, j)| {
                    if beats < *end_beat - tolerance && !held_notes.contains(target) {
                        dropped_holds.push((*idx, *target, *j));
                        false
                    } else {
                        true
                    }
                });
                for (idx, target, start_judgement) in dropped_holds {
                    g.hold_failures += 1;
                    g.hold_failed[idx] = true;
                    g.score = g.score.saturating_sub(scoring::points(start_judgement) / 2);
                    g.combo /= 2;
                    if start_judgement == Judgement::Perfect {
                        g.perfect = g.perfect.saturating_sub(1);
                        g.late += 1;
                    }
                    g.flash = Some((target, Judgement::Late, Instant::now()));
                    g.push_popup("Suelta antes de tiempo".into(), ORANGE, target, false);
                }
                // Notas largas mantenidas hasta el final: bonus y fuera.
                let mut completed_holds: Vec<(usize, u8)> = Vec::new();
                g.active_holds.retain(|(idx, target, end_beat, _)| {
                    if beats >= *end_beat {
                        completed_holds.push((*idx, *target));
                        false
                    } else {
                        true
                    }
                });
                for (idx, target) in completed_holds {
                    g.score += 50;
                    if g.durations[idx] >= 1.5 {
                        g.push_popup("¡Mantenida! +50".into(), GREEN, target, false);
                    }
                }
                let no_pending = !g.states.iter().any(|st| *st == EventState::Pending);
                if g.total_expected == 0 && beats >= g.start_beat() {
                    // Sección sin notas: terminar, no dar vueltas eternas.
                    finish = true;
                } else if beats > end_beat || (g.wait_mode && no_pending) {
                    // Fin de sección/vuelta: Auto BPM decide si sube.
                    let section_precision = g.section_precision();
                    let mut auto_msg: Option<String> = None;
                    if g.play_mode == PlayMode::Practica && g.auto_bpm.enabled {
                        let before = g.auto_bpm.current;
                        if g.auto_bpm.on_section_end(section_precision) {
                            let now_bpm = g.auto_bpm.current;
                            g.set_bpm(now_bpm);
                            if g.auto_bpm.reached_target() {
                                g.auto_reached = true;
                                auto_msg = Some(format!("Auto BPM: ¡objetivo alcanzado! {now_bpm:.0} BPM"));
                            } else {
                                auto_msg = Some(format!("Auto BPM: {before:.0} → {now_bpm:.0} BPM (precisión {section_precision:.0}%)"));
                            }
                        } else if !g.auto_bpm.reached_target() {
                            auto_msg = Some(format!(
                                "Auto BPM se queda en {:.0} BPM (precisión {section_precision:.0}%, necesitas 80%)",
                                g.auto_bpm.current
                            ));
                        }
                    }
                    let keep_looping = g.loop_range.is_some()
                        || g.loop_on
                        || (g.play_mode == PlayMode::Practica && g.auto_bpm.enabled && !g.auto_bpm.reached_target());
                    if keep_looping {
                        g.loops += 1;
                        // Contadores por vuelta: resultados y revisión
                        // hablan de la última vuelta, no de la suma de
                        // todas (antes precisión acumulada vs revisión
                        // de la última vuelta no cuadraban).
                        g.session_max_combo = g.session_max_combo.max(g.max_combo);
                        g.score = 0;
                        g.combo = 0;
                        g.max_combo = 0;
                        g.perfect = 0;
                        g.early = 0;
                        g.late = 0;
                        g.miss = 0;
                        g.wrong = 0;
                        g.hold_failures = 0;
                        g.half_shown = false;
                        g.half_at = None;
                        g.note_anim = vec![None; g.lesson.events.len()];
                        g.hold_failed = vec![false; g.lesson.events.len()];
                        g.active_holds.clear();
                        g.reset_section();
                        if let Some(lr) = g.loop_range {
                            let mut expected = 0u32;
                            for (i, e) in g.lesson.events.iter().enumerate() {
                                if lr.contains_beat(e.beat) {
                                    g.states[i] = EventState::Pending;
                                    g.deltas[i] = None;
                                    expected += 1;
                                }
                            }
                            g.total_expected = expected;
                            // Cuenta atrás breve también en sección: antes
                            // saltaba al inicio sin respiro.
                            g.offset_beats = lr.start_beat() - 2.0;
                        } else {
                            g.total_expected = g.lesson.events.len() as u32;
                            g.states = vec![EventState::Pending; g.lesson.events.len()];
                            g.deltas = vec![None; g.lesson.events.len()];
                            g.offset_beats = -2.0;
                        }
                        g.origin = Instant::now();
                        g.last_beat_int = i32::MIN;
                        g.waiting = false;
                        g.feedback = Some((
                            auto_msg.unwrap_or_else(|| format!("Vuelta {} — sigue, o pulsa Terminar", g.loops + 1)),
                            accent(),
                            Instant::now(),
                        ));
                    } else {
                        g.natural_finish = true;
                        finish = true;
                    }
                }
            }
        }
        if stop_music {
            self.audio.clear_music();
        }
        for (kind, velocity, dur_secs, delay_secs) in music_events {
            match kind {
                BackingKind::Bass(note) => {
                    self.audio.music_bass(note, dur_secs, velocity, delay_secs)
                }
                BackingKind::Chord(notes) => {
                    self.audio.music_chord(notes, dur_secs, velocity, delay_secs)
                }
                BackingKind::Drum(kind) => {
                    self.audio.music_drum(kind, velocity, delay_secs)
                }
            }
        }
        for accent_click in clicks {
            self.audio.click_kind(accent_click, metro_kind);
        }
        // Tras un lag, solo suenan las últimas notas de la vista previa.
        let preview_sounds: Vec<_> = preview_sounds.into_iter().rev().take(4).collect();
        for (mode, target) in preview_sounds.into_iter().rev() {
            match mode {
                Mode::Keys => self.audio.piano(target, 96),
                Mode::Pads => self.audio.drum(target, 110),
            }
        }
        if finish {
            self.finish_game();
        }
    }

    fn finish_game(&mut self) {
        self.audio.clear_music();
        self.audio.stop_sample();
        self.song_playback = None;
        self.listen = None;
        self.mouse_held_note = None;
        let Some(g) = self.game.take() else { return };
        self.flush_practice_time();
        let precision = g.precision();
        let stars = scoring::stars(precision);
        // Qué cuenta como lección completada: llegar al final de la
        // lección entera (o dar una vuelta completa de drill) tocando de
        // verdad. Antes «Terminar» en la cuenta atrás, practicar un solo
        // compás en Set Loop o el Wait Mode marcaban lección/curso
        // completados y daban estrellas de paso.
        let judged = g.perfect + g.early + g.late + g.miss;
        let all_judged = g.total_expected > 0 && judged >= g.total_expected;
        let completed_run = g.loop_range.is_none()
            && judged > 0
            && !g.used_wait
            && (g.natural_finish || g.loops > 0 || all_judged);
        if completed_run
            && stars > 0
            && self.manual_steps.get(g.lesson.id).copied() == Some(g.step)
        {
            // Paso completado: el siguiente arranque propone el paso
            // siguiente, no repite la elección manual ya cumplida.
            self.manual_steps.remove(g.lesson.id);
        }
        let xp_gained = if judged == 0 && g.wrong == 0 {
            0
        } else {
            (g.score / 20) as u64 + if completed_run { stars as u64 * 25 } else { 0 } + 10
        };
        // Revisión nota a nota de la última vuelta.
        let review: Vec<ReviewNote> = g
            .lesson
            .events
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                g.loop_range.map(|lr| lr.contains_beat(e.beat)).unwrap_or(true)
                    && g.states[*i] != EventState::Previewed
            })
            .map(|(i, e)| {
                let judgement = match g.states[i] {
                    EventState::Hit(Judgement::Perfect) if g.hold_failed[i] => {
                        Judgement::Late
                    }
                    EventState::Hit(j) => j,
                    _ => Judgement::Miss,
                };
                ReviewNote {
                    beat: e.beat,
                    bar: logic::bar_of(e.beat),
                    target: e.target,
                    judgement,
                    delta_ms: g.deltas[i],
                }
            })
            .collect();
        let advice = logic::advice(&review, g.lesson.mode, g.wrong);
        let mut new_achievements = Vec::new();
        let mut unlock_msg = None;
        let mut reward: Option<(&'static str, String, String)> = None;
        let streak_before = self.profile.current_streak();
        if !self.demo {
            let rank_before = logic::rank_index(logic::consistency_points(
                self.profile.total_practice_min(),
                self.profile.lessons_completed,
                self.profile.active_days(),
            ));
            let p = &mut self.profile;
            p.xp += xp_gained;
            if judged > 0 || g.wrong > 0 {
                p.touch_day();
            }
            if completed_run {
                p.lessons_completed += 1;
                if !p.completed_lessons.iter().any(|c| c == g.lesson.id) {
                    p.completed_lessons.push(g.lesson.id.to_string());
                }
                let entry = p.stars.entry(g.lesson.id.to_string()).or_insert(0);
                *entry = (*entry).max(stars);
                let step_entry = p.step_stars.entry(format!("{}#{}", g.lesson.id, g.step)).or_insert(0);
                *step_entry = (*step_entry).max(stars);
                let best = p.best_score.entry(g.lesson.id.to_string()).or_insert(0);
                *best = (*best).max(g.score);
            }
            let today = profile::today();
            let goal = p.settings.daily_goal_min;
            let course_done = logic::COURSES.iter().any(|c| {
                logic::course_progress(c, &p.completed_lessons, &p.stars).percent >= 100.0
            });
            let rank_after = logic::rank_index(logic::consistency_points(
                p.total_practice_min(),
                p.lessons_completed,
                p.active_days(),
            ));
            if rank_after > rank_before {
                unlock_msg = Some(format!(
                    "¡Nuevo rango {}! Desbloqueo: {}",
                    logic::RANKS[rank_after].name, logic::RANKS[rank_after].unlock
                ));
            }
            let checks: Vec<(&str, bool)> = vec![
                ("primera", completed_run && p.lessons_completed >= 1),
                ("keys", completed_run && g.lesson.mode == Mode::Keys),
                ("pads", completed_run && g.lesson.mode == Mode::Pads),
                ("tres-estrellas", completed_run && stars >= 3),
                ("combo-20", g.max_combo.max(g.session_max_combo) >= 20),
                ("cinco", completed_run && p.lessons_completed >= 5),
                ("xp-1000", p.xp >= 1000),
                ("racha-3", p.streak >= 3),
                ("objetivo-diario", logic::daily_goal_met(&p.practice_secs, today, goal)),
                ("objetivo-semanal", logic::weekly_goal_met(&p.practice_secs, today, goal)),
                ("minutos-30", p.total_practice_min() >= 30.0),
                ("practica", judged > 0 && g.play_mode == PlayMode::Practica),
                ("wait", judged > 0 && g.used_wait),
                ("auto-bpm", g.auto_reached),
                ("curso", completed_run && course_done),
                ("estrella-plata", rank_after >= 3),
            ];
            for (id, ok) in checks {
                if ok && !p.achievements.iter().any(|a| a == id) {
                    p.achievements.push(id.to_string());
                    if let Some(a) = ACHIEVEMENTS.iter().find(|a| a.id == id) {
                        new_achievements.push(a.title.to_string());
                    }
                }
            }
            // Reto semanal cumplido: una protección de racha por semana
            // (cubre un día sin tocar; máx. 3 guardadas).
            let week = logic::week_start(today);
            let protection_earned = logic::weekly_goal_met(&p.practice_secs, today, goal)
                && p.protection_week != week
                && p.streak_protections < 3;
            if protection_earned {
                p.streak_protections += 1;
                p.protection_week = week;
            }
            // Pantalla breve de recompensa: lo más importante primero.
            reward = if protection_earned {
                Some((
                    "flame",
                    "¡Protección de racha!".into(),
                    format!(
                        "Reto semanal cumplido: guardas {} protección{} para un día sin tocar.",
                        p.streak_protections,
                        if p.streak_protections == 1 { "" } else { "es" }
                    ),
                ))
            } else if let Some(first) = new_achievements.first() {
                Some((
                    "trophy",
                    "¡Trofeo nuevo!".into(),
                    format!("Has desbloqueado «{first}»."),
                ))
            } else if p.current_streak() > streak_before
                && matches!(p.current_streak(), 3 | 7 | 14 | 30)
            {
                Some((
                    "flame",
                    format!("¡Racha de {} días!", p.current_streak()),
                    "Constancia de la buena: sigue mañana y la mantienes.".into(),
                ))
            } else {
                None
            };
            self.save_profile();
        }
        self.results = Some(Results {
            lesson_id: g.lesson.id.to_string(),
            title: g.display_title.clone(),
            mode: g.lesson.mode,
            score: g.score,
            precision,
            stars,
            perfect: g.perfect,
            early: g.early,
            late: g.late,
            miss: g.miss,
            wrong: g.wrong,
            hold_failures: g.hold_failures,
            max_combo: g.max_combo,
            xp_gained,
            new_achievements,
            review,
            advice,
            play_mode: g.play_mode,
            step: g.step,
            unlock_msg,
            completed_run,
            reward,
            streak: self.profile.current_streak(),
            judged,
        });
        self.results_at = Instant::now();
        self.reward_dismissed = self.results.as_ref().map(|r| r.reward.is_none()).unwrap_or(true);
        self.screen = Screen::Results;
        self.nav_at = Instant::now();
    }

    fn flush_practice_time(&mut self) {
        let secs = self.practice_accum.floor() as u64;
        if secs > 0 && !self.demo {
            self.profile.add_practice_secs(secs);
            self.profile.touch_day();
            self.practice_accum -= secs as f32;
            self.save_profile();
        }
    }
}


// ---------- reproductor v3.1: carriles por sonido, minimapa, insignias ----------

/// Dorado de estrellas/insignias y amarillo del playhead (identidad Ritmia).
pub const GOLD: Color32 = Color32::from_rgb(250, 204, 21);
pub const PLAYHEAD: Color32 = Color32::from_rgb(250, 214, 60);
pub const KICK_BLUE: Color32 = Color32::from_rgb(96, 165, 250);

/// Color de cada sonido de pad en pendiente: kick azul, snare amarillo,
/// hat turquesa, clap morado. Al juzgarse manda el color del juicio.
fn sound_color(sound: u8) -> Color32 {
    [KICK_BLUE, GOLD, TEAL, PURPLE][(sound % 4) as usize]
}

/// Carriles del reproductor Pads: UNO POR SONIDO presente (kick/snare/
/// hat/clap), no uno por pad. Orden de arriba abajo: clap, hat, snare,
/// kick (el snare queda encima del kick, como en la referencia).
fn pad_lanes_from_targets(targets: &[u8]) -> Vec<u8> {
    let mut present = [false; 4];
    for t in targets {
        present[lessons::pad_sound(*t) as usize] = true;
    }
    [3u8, 2, 1, 0]
        .into_iter()
        .filter(|sound| present[*sound as usize])
        .collect()
}

/// Ventana visible del minimapa en pulsos (detrás/adelante del playhead),
/// recortada a la lección. Devuelve (inicio, fin).
fn minimap_window(beats: f32, total: f32, behind: f32, ahead: f32) -> (f32, f32) {
    let total = total.max(1.0);
    let start = (beats - behind).clamp(0.0, total);
    let end = (beats + ahead).clamp(start, total);
    (start, end.max(start))
}

/// Estado de la cuenta atrás: (número a enseñar, progreso 0..1 dentro
/// de ese pulso). None cuando ya empezó el tiempo (t>=inicio): todo
/// quieto hasta ese instante, el número solo baja con el reloj.
fn countdown_state(beats: f32, start_beat: f32) -> Option<(i32, f32)> {
    let remaining = start_beat - beats;
    if remaining <= 0.0 {
        return None;
    }
    let n = remaining.ceil() as i32;
    let progress = (n as f32 - remaining).clamp(0.0, 1.0);
    Some((n.max(1), progress))
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Insignia de resultados derivada de métricas reales de la partida.
struct ResultBadge {
    name: &'static str,
    desc: String,
    icon: &'static str,
    color: Color32,
    earned: bool,
    /// Progreso 0..1 hacia ganarla (para la mini-barra).
    progress: f32,
}

fn result_badges(
    precision: f32,
    perfect: u32,
    judged: u32,
    max_combo: u32,
    streak: u32,
) -> Vec<ResultBadge> {
    let perfect_ratio = if judged > 0 {
        perfect as f32 / judged as f32
    } else {
        0.0
    };
    vec![
        ResultBadge {
            name: "Preciso",
            desc: format!("{precision:.0}% de precisión (meta 90%)"),
            icon: "target",
            color: GREEN,
            earned: precision >= 90.0 && judged > 0,
            progress: (precision / 90.0).clamp(0.0, 1.0),
        },
        ResultBadge {
            name: "Constante",
            desc: format!("Racha de {streak} días (meta 3)"),
            icon: "flame",
            color: ORANGE,
            earned: streak >= 3,
            progress: (streak as f32 / 3.0).clamp(0.0, 1.0),
        },
        ResultBadge {
            name: "Combo",
            desc: format!("Combo máximo x{max_combo} (meta x20)"),
            icon: "bolt",
            color: PURPLE,
            earned: max_combo >= 20,
            progress: (max_combo as f32 / 20.0).clamp(0.0, 1.0),
        },
        ResultBadge {
            name: "Ritmo",
            desc: format!("{:.0}% de notas perfectas (meta 80%)", perfect_ratio * 100.0),
            icon: "note",
            color: TEAL,
            earned: judged >= 8 && perfect_ratio >= 0.8,
            progress: (perfect_ratio / 0.8).clamp(0.0, 1.0),
        },
    ]
}

/// Precisión por compás desde la revisión: (compás, precisión 0..100, notas).
fn bar_precisions(review: &[ReviewNote]) -> Vec<(u32, f32, u32)> {
    let mut by_bar: std::collections::BTreeMap<u32, (f32, u32)> = std::collections::BTreeMap::new();
    for n in review {
        let e = by_bar.entry(n.bar).or_insert((0.0, 0));
        e.1 += 1;
        e.0 += match n.judgement {
            Judgement::Perfect => 1.0,
            Judgement::Early | Judgement::Late => 0.5,
            Judgement::Miss => 0.0,
        };
    }
    by_bar
        .into_iter()
        .map(|(bar, (good, total))| (bar, good / total.max(1) as f32 * 100.0, total))
        .collect()
}

fn draw_hexagon(painter: &egui::Painter, center: Pos2, r: f32, fill: Color32, stroke: Stroke) {
    let pts: Vec<Pos2> = (0..6)
        .map(|i| {
            let a = std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::TAU / 6.0;
            Pos2::new(center.x + r * a.cos(), center.y - r * a.sin())
        })
        .collect();
    painter.add(egui::Shape::convex_polygon(pts, fill, stroke));
}

/// Minimapa superior: todas las notas de la lección como puntos coloreados
/// por estado (pendiente = color de su sonido/tecla, acierto verde,
/// adelantada naranja, tarde morada, fallo rojo) y la ventana visible
/// del reproductor marcada, con el playhead amarillo.
fn draw_minimap(painter: &egui::Painter, rect: Rect, g: &Game, beats: f32, behind: f32, ahead: f32) {
    painter.rect_filled(rect, 3.0, Color32::from_rgb(18, 18, 20));
    painter.rect_stroke(rect, 3.0, Stroke::new(1.0_f32, alpha(LINE, 200)));
    let total = g.lesson.total_beats().max(1.0);
    let inner = rect.shrink2(Vec2::new(6.0, 3.0));
    let x_of = |beat: f32| inner.left() + (beat / total).clamp(0.0, 1.0) * inner.width();
    // Ventana visible.
    let (win_start, win_end) = minimap_window(beats, total, behind, ahead);
    let win = Rect::from_min_max(
        Pos2::new(x_of(win_start), rect.top() + 2.0),
        Pos2::new(x_of(win_end).max(x_of(win_start) + 6.0), rect.bottom() - 2.0),
    );
    painter.rect_filled(win, 2.0, alpha(Color32::WHITE, 22));
    painter.rect_stroke(win, 2.0, Stroke::new(1.2_f32, alpha(Color32::WHITE, 205)));
    // Líneas de compás tenues.
    let bars = (total / 4.0).ceil() as u32;
    for bar in 1..bars {
        let x = x_of(bar as f32 * 4.0);
        painter.line_segment(
            [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
            Stroke::new(1.0_f32, alpha(TEXT, 60)),
        );
    }
    let lanes = if g.lesson.mode == Mode::Pads {
        pad_lanes_from_targets(&used_targets(g))
    } else {
        Vec::new()
    };
    let y_of = |target: u8| -> f32 {
        match g.lesson.mode {
            Mode::Pads => {
                let sound = lessons::pad_sound(target);
                let idx = lanes.iter().position(|s| *s == sound).unwrap_or(0);
                let n = lanes.len().max(1) as f32;
                inner.top() + (idx as f32 + 0.5) / n * inner.height()
            }
            Mode::Keys => {
                let t = (target.saturating_sub(lessons::KEYS_LOW)) as f32
                    / (lessons::KEYS_HIGH - lessons::KEYS_LOW).max(1) as f32;
                inner.bottom() - t.clamp(0.0, 1.0) * inner.height()
            }
        }
    };
    for (i, e) in g.lesson.events.iter().enumerate() {
        let (color, r) = match g.states[i] {
            EventState::Pending => (
                match g.lesson.mode {
                    Mode::Pads => sound_color(lessons::pad_sound(e.target)),
                    Mode::Keys => {
                        if lessons::is_black(e.target) {
                            ORANGE
                        } else {
                            accent()
                        }
                    }
                },
                2.0,
            ),
            EventState::Hit(j) => (judgement_color(j), 2.4),
            EventState::Missed => (RED, 2.4),
            EventState::Previewed => (alpha(GREEN, 215), 2.0),
        };
        painter.circle_filled(Pos2::new(x_of(e.beat), y_of(e.target)), r, color);
    }
    // Playhead del minimapa.
    let px = x_of(beats.max(0.0));
    painter.line_segment(
        [Pos2::new(px, rect.top() + 2.0), Pos2::new(px, rect.bottom() - 2.0)],
        Stroke::new(1.6_f32, PLAYHEAD),
    );
}

// ---------- helpers de UI v2 ----------

fn alpha(c: Color32, a: u8) -> Color32 {
    // egui premultiplica en gamma: un alfa «lineal» de 34 se veía como
    // ~90 (tintes saturados, resplandores enormes). Compensamos con
    // a²/255 para que la fuerza visual sea la que pide el código:
    // alpha(c, 34) ≈ 13% de c, alpha(c, 200) ≈ 78%.
    let a2 = ((a as u32 * a as u32) / 255) as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a2)
}

/// Patrón tenue de cuadraditos dispersos sobre negro (celebración,
/// onboarding y recompensa en la referencia; arte propio por hash).
fn square_pattern(painter: &egui::Painter, rect: Rect, seed: u32) {
    let p = painter.with_clip_rect(rect);
    let cell = 66.0;
    let cols = [TEAL, BLUE, GOLD, PURPLE, GREEN];
    let mut row = 0i32;
    let mut y = rect.top() + 8.0;
    while y < rect.bottom() {
        let mut col = 0i32;
        let mut x = rect.left() + 8.0 + if row % 2 == 0 { 0.0 } else { cell / 2.0 };
        while x < rect.right() {
            let h = hash_str(&format!("{seed}-{col}-{row}"));
            if h % 7 < 2 {
                let c = cols[(h >> 8) as usize % cols.len()];
                p.rect_filled(
                    Rect::from_min_size(Pos2::new(x, y), Vec2::splat(27.0)),
                    5.0,
                    alpha(c, 13 + (h % 15) as u8),
                );
            }
            x += cell;
            col += 1;
        }
        y += cell;
        row += 1;
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Oscurece (f<1) o aclara (f>1) un color.
fn shade(c: Color32, f: f32) -> Color32 {
    if f <= 1.0 {
        lerp_color(Color32::BLACK, c, f)
    } else {
        lerp_color(c, Color32::WHITE, (f - 1.0).min(1.0))
    }
}

fn hash_str(s: &str) -> u32 {
    let mut h = 2166136261u32;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    h
}

/// Color propio de cada género (arte y chips). Identidad Ritmia, sin assets.
fn genre_color(genre: &str) -> Color32 {
    match genre {
        "electrónica" => Color32::from_rgb(34, 211, 238),
        "techno" => Color32::from_rgb(129, 140, 248),
        "house" => Color32::from_rgb(251, 146, 60),
        "hip-hop" => Color32::from_rgb(244, 114, 182),
        "drum and bass" => Color32::from_rgb(167, 139, 250),
        "funk" => Color32::from_rgb(250, 204, 21),
        "rock" => Color32::from_rgb(248, 113, 113),
        "pop" => Color32::from_rgb(52, 211, 153),
        "ambient" => Color32::from_rgb(125, 211, 252),
        "breakbeat" => Color32::from_rgb(251, 113, 133),
        "R&B" => Color32::from_rgb(192, 132, 252),
        "afrobeats" => Color32::from_rgb(74, 222, 128),
        "latin" => Color32::from_rgb(45, 212, 191),
        "mis canciones" => Color32::from_rgb(192, 132, 252),
        _ => accent(),
    }
}

fn course_color(idx: usize) -> Color32 {
    [
        Color32::from_rgb(244, 114, 182),
        Color32::from_rgb(34, 211, 238),
        Color32::from_rgb(52, 211, 153),
        Color32::from_rgb(251, 146, 60),
        Color32::from_rgb(167, 139, 250),
    ][idx % 5]
}

/// Arte original por género: gradiente + formas geométricas deterministas.
/// Barato: unas decenas de rectángulos/líneas, sin texturas.
fn genre_art(painter: &egui::Painter, rect: Rect, color: Color32, seed: &str, phase: f32) {
    let p = painter.with_clip_rect(rect);
    // Gradiente diagonal por franjas verticales.
    let dark = lerp_color(BG, color, 0.34);
    let mid = lerp_color(BG, color, 0.46);
    let strips = 26;
    for i in 0..strips {
        let t = i as f32 / (strips - 1) as f32;
        let x0 = rect.left() + rect.width() * i as f32 / strips as f32;
        let x1 = rect.left() + rect.width() * (i + 1) as f32 / strips as f32 + 1.0;
        p.rect_filled(
            Rect::from_min_max(Pos2::new(x0, rect.top()), Pos2::new(x1, rect.bottom())),
            0.0,
            lerp_color(dark, mid, t),
        );
    }
    // Disco de color arriba a la derecha (arte propio, sin assets).
    let glow_c = Pos2::new(rect.right() - rect.width() * 0.16, rect.top() + rect.height() * 0.22);
    p.circle_filled(glow_c, rect.height() * 0.42, alpha(color, 75));
    p.circle_filled(glow_c, rect.height() * 0.24, alpha(color, 95));
    // Patrón según semilla.
    let mut rng = hash_str(seed) | 1;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng % 1000) as f32 / 1000.0
    };
    match hash_str(seed) % 5 {
        0 => {
            // Barras de ecualizador.
            let n = 22;
            let bw = rect.width() / n as f32;
            for i in 0..n {
                let h = rect.height() * (0.18 + 0.62 * next()) * (0.92 + 0.08 * (phase + i as f32 * 0.6).sin());
                let x = rect.left() + i as f32 * bw;
                p.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(x + bw * 0.22, rect.bottom() - h),
                        Pos2::new(x + bw * 0.78, rect.bottom()),
                    ),
                    3.0,
                    alpha(color, 165),
                );
            }
        }
        1 => {
            // Anillos concéntricos descentrados.
            let c = Pos2::new(rect.left() + rect.width() * 0.78, rect.center().y);
            for i in 0..6 {
                let r = rect.height() * (0.16 + i as f32 * 0.17);
                p.circle_stroke(c, r, Stroke::new(2.0_f32, alpha(color, 190 - i as u8 * 22)));
            }
            p.circle_filled(c, 5.0, alpha(color, 235));
        }
        2 => {
            // Franjas diagonales.
            for i in 0..9 {
                let off = i as f32 * rect.width() * 0.14 - rect.height() * 0.4;
                p.line_segment(
                    [
                        Pos2::new(rect.left() + off, rect.bottom()),
                        Pos2::new(rect.left() + off + rect.height() * 0.7, rect.top()),
                    ],
                    Stroke::new(7.0_f32, alpha(color, 105)),
                );
            }
        }
        3 => {
            // Rejilla de puntos + círculo grande.
            let step = 22.0;
            let mut y = rect.top() + 14.0;
            while y < rect.bottom() - 8.0 {
                let mut x = rect.left() + 14.0;
                while x < rect.right() - 8.0 {
                    p.circle_filled(Pos2::new(x, y), 2.0, alpha(color, 140));
                    x += step;
                }
                y += step;
            }
            let c = Pos2::new(rect.left() + rect.width() * 0.24, rect.center().y);
            p.circle_stroke(c, rect.height() * 0.34, Stroke::new(3.0_f32, alpha(color, 215)));
            p.circle_filled(c, rect.height() * 0.12, alpha(color, 230));
        }
        _ => {
            // Picos / onda rellena.
            let n = 26;
            let mut pts: Vec<Pos2> = Vec::new();
            for i in 0..=n {
                let x = rect.left() + rect.width() * i as f32 / n as f32;
                let y = rect.center().y
                    + (i as f32 * 0.9 + phase).sin() * rect.height() * 0.22 * (0.5 + next() * 0.7);
                pts.push(Pos2::new(x, y));
            }
            let mut fill = pts.clone();
            fill.push(Pos2::new(rect.right(), rect.bottom()));
            fill.push(Pos2::new(rect.left(), rect.bottom()));
            p.add(egui::Shape::convex_polygon(fill, alpha(color, 110), Stroke::NONE));
            p.add(egui::Shape::line(pts, Stroke::new(2.5_f32, alpha(color, 230))));
        }
    }
    // Viñeta inferior para que el texto encima se lea.
    p.rect_filled(
        Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - rect.height() * 0.34), rect.max),
        0.0,
        alpha(BG, 120),
    );
}

/// Iconos dibujados por código (sin emojis ni fuentes de iconos).
fn draw_icon(painter: &egui::Painter, rect: Rect, kind: &str, color: Color32) {
    let p = painter;
    let (x, y, w, h) = (rect.left(), rect.top(), rect.width(), rect.height());
    let u = |fx: f32, fy: f32| Pos2::new(x + w * fx, y + h * fy);
    let s = Stroke::new((w * 0.09).clamp(1.4, 2.4), color);
    match kind {
        "home" => {
            p.add(egui::Shape::line(vec![u(0.14, 0.52), u(0.5, 0.16), u(0.86, 0.52)], s));
            p.add(egui::Shape::line(vec![u(0.26, 0.44), u(0.26, 0.84), u(0.74, 0.84), u(0.74, 0.44)], s));
            p.rect_filled(Rect::from_min_max(u(0.43, 0.6), u(0.57, 0.84)), 1.0, color);
        }
        "keys" => {
            p.rect_stroke(Rect::from_min_max(u(0.08, 0.2), u(0.92, 0.82)), 3.0, s);
            for i in 1..4 {
                let fx = 0.08 + i as f32 * 0.21;
                p.line_segment([u(fx, 0.2), u(fx, 0.82)], Stroke::new(1.2_f32, alpha(color, 160)));
            }
            for fx in [0.24, 0.45, 0.66] {
                p.rect_filled(Rect::from_min_max(u(fx, 0.2), u(fx + 0.11, 0.56)), 1.5, color);
            }
        }
        "pads" => {
            for r in 0..2 {
                for c in 0..2 {
                    let fx = 0.1 + c as f32 * 0.44;
                    let fy = 0.1 + r as f32 * 0.44;
                    let cell = Rect::from_min_max(u(fx, fy), u(fx + 0.36, fy + 0.36));
                    if r == 0 && c == 1 {
                        p.rect_filled(cell, 3.0, color);
                    } else {
                        p.rect_stroke(cell, 3.0, s);
                    }
                }
            }
        }
        "course" => {
            p.add(egui::Shape::line(vec![u(0.5, 0.24), u(0.88, 0.14), u(0.88, 0.8), u(0.5, 0.9)], s));
            p.add(egui::Shape::line(vec![u(0.5, 0.24), u(0.12, 0.14), u(0.12, 0.8), u(0.5, 0.9)], s));
            p.line_segment([u(0.5, 0.24), u(0.5, 0.9)], s);
        }
        "chart" => {
            p.line_segment([u(0.14, 0.86), u(0.88, 0.86)], s);
            for (i, fh) in [0.34f32, 0.55, 0.44, 0.72].iter().enumerate() {
                let fx = 0.2 + i as f32 * 0.18;
                p.rect_filled(Rect::from_min_max(u(fx, 0.86 - fh), u(fx + 0.11, 0.86)), 2.0, color);
            }
        }
        "trophy" => {
            p.add(egui::Shape::line(vec![u(0.3, 0.14), u(0.7, 0.14), u(0.66, 0.5), u(0.5, 0.62), u(0.34, 0.5), u(0.3, 0.14)], s));
            p.add(egui::Shape::line(vec![u(0.3, 0.22), u(0.14, 0.26), u(0.2, 0.46), u(0.34, 0.48)], s));
            p.add(egui::Shape::line(vec![u(0.7, 0.22), u(0.86, 0.26), u(0.8, 0.46), u(0.66, 0.48)], s));
            p.line_segment([u(0.5, 0.62), u(0.5, 0.78)], s);
            p.line_segment([u(0.32, 0.86), u(0.68, 0.86)], s);
        }
        "gear" => {
            p.circle_stroke(rect.center(), w * 0.2, s);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (dx, dy) = (a.cos(), a.sin());
                p.line_segment(
                    [
                        Pos2::new(rect.center().x + dx * w * 0.3, rect.center().y + dy * h * 0.3),
                        Pos2::new(rect.center().x + dx * w * 0.44, rect.center().y + dy * h * 0.44),
                    ],
                    Stroke::new((w * 0.13).clamp(2.0, 3.4), color),
                );
            }
        }
        "instrument" => {
            // Conector MIDI: círculo con 5 pines.
            p.circle_stroke(rect.center(), w * 0.4, s);
            for (fx, fy) in [(0.32, 0.62), (0.4, 0.42), (0.5, 0.36), (0.6, 0.42), (0.68, 0.62)] {
                p.circle_filled(u(fx, fy), w * 0.055, color);
            }
        }
        "search" => {
            p.circle_stroke(u(0.42, 0.42), w * 0.27, s);
            p.line_segment([u(0.62, 0.62), u(0.86, 0.86)], Stroke::new((w * 0.11).clamp(1.8, 3.0), color));
        }
        "play" => {
            p.add(egui::Shape::convex_polygon(
                vec![u(0.3, 0.18), u(0.3, 0.82), u(0.84, 0.5)],
                color,
                Stroke::NONE,
            ));
        }
        "pause" => {
            p.rect_filled(Rect::from_min_max(u(0.26, 0.18), u(0.42, 0.82)), 2.0, color);
            p.rect_filled(Rect::from_min_max(u(0.58, 0.18), u(0.74, 0.82)), 2.0, color);
        }
        "flame" => {
            p.add(egui::Shape::convex_polygon(
                vec![
                    u(0.5, 0.06), u(0.68, 0.34), u(0.82, 0.52), u(0.78, 0.76),
                    u(0.62, 0.92), u(0.38, 0.92), u(0.22, 0.76), u(0.18, 0.52),
                    u(0.32, 0.34),
                ],
                color,
                Stroke::NONE,
            ));
            p.circle_filled(u(0.5, 0.68), w * 0.13, alpha(BG, 160));
        }
        "star" => draw_star(p, rect.center(), w * 0.46, color),
        "check" => {
            p.add(egui::Shape::line(
                vec![u(0.16, 0.54), u(0.42, 0.78), u(0.86, 0.24)],
                Stroke::new((w * 0.13).clamp(2.0, 3.6), color),
            ));
        }
        "clock" => {
            p.circle_stroke(rect.center(), w * 0.4, s);
            p.add(egui::Shape::line(vec![u(0.5, 0.3), u(0.5, 0.52), u(0.68, 0.62)], s));
        }
        "target" => {
            p.circle_stroke(rect.center(), w * 0.42, s);
            p.circle_stroke(rect.center(), w * 0.26, s);
            p.circle_filled(rect.center(), w * 0.1, color);
        }
        "disc" => {
            // Disco de vinilo: círculo, surcos y centro.
            p.circle_stroke(rect.center(), w * 0.42, s);
            p.circle_stroke(rect.center(), w * 0.27, Stroke::new(1.2_f32, alpha(color, 150)));
            p.circle_filled(rect.center(), w * 0.1, color);
        }
        "note" => {
            p.line_segment([u(0.62, 0.14), u(0.62, 0.68)], s);
            p.add(egui::Shape::line(vec![u(0.62, 0.14), u(0.84, 0.24), u(0.84, 0.44)], s));
            p.circle_filled(u(0.48, 0.72), w * 0.16, color);
        }
        "bolt" => {
            p.add(egui::Shape::convex_polygon(
                vec![u(0.56, 0.05), u(0.24, 0.56), u(0.46, 0.56), u(0.4, 0.95), u(0.78, 0.42), u(0.54, 0.42)],
                color,
                Stroke::NONE,
            ));
        }
        "calendar" => {
            p.rect_stroke(Rect::from_min_max(u(0.12, 0.18), u(0.88, 0.86)), 3.0, s);
            p.line_segment([u(0.12, 0.38), u(0.88, 0.38)], s);
            p.line_segment([u(0.32, 0.1), u(0.32, 0.28)], s);
            p.line_segment([u(0.68, 0.1), u(0.68, 0.28)], s);
            p.circle_filled(u(0.5, 0.62), w * 0.09, color);
        }
        "x" => {
            p.line_segment([u(0.24, 0.24), u(0.76, 0.76)], s);
            p.line_segment([u(0.76, 0.24), u(0.24, 0.76)], s);
        }
        "refresh" => {
            let c = rect.center();
            let r = w * 0.34;
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = -0.4 + i as f32 / 20.0 * std::f32::consts::TAU * 0.82;
                    Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            p.add(egui::Shape::line(pts, s));
            p.add(egui::Shape::convex_polygon(
                vec![u(0.86, 0.1), u(0.64, 0.16), u(0.8, 0.36)],
                color,
                Stroke::NONE,
            ));
        }
        "back" => {
            p.add(egui::Shape::line(vec![u(0.62, 0.16), u(0.3, 0.5), u(0.62, 0.84)], Stroke::new((w * 0.12).clamp(2.0, 3.2), color)));
        }
        "eye" => {
            p.add(egui::Shape::line(vec![u(0.08, 0.5), u(0.32, 0.26), u(0.68, 0.26), u(0.92, 0.5), u(0.68, 0.74), u(0.32, 0.74), u(0.08, 0.5)], s));
            p.circle_filled(rect.center(), w * 0.13, color);
        }
        "repeat" => {
            p.add(egui::Shape::line(vec![u(0.2, 0.34), u(0.72, 0.34), u(0.72, 0.52)], s));
            p.add(egui::Shape::convex_polygon(vec![u(0.82, 0.52), u(0.6, 0.42), u(0.62, 0.64)], color, Stroke::NONE));
            p.add(egui::Shape::line(vec![u(0.8, 0.68), u(0.28, 0.68), u(0.28, 0.5)], s));
            p.add(egui::Shape::convex_polygon(vec![u(0.18, 0.5), u(0.4, 0.6), u(0.38, 0.38)], color, Stroke::NONE));
        }
        "sliders" => {
            for (i, fx) in [0.3f32, 0.55, 0.75].iter().enumerate() {
                let fy = [0.62f32, 0.34, 0.52][i];
                p.line_segment([u(0.16, *fx), u(0.84, *fx)], Stroke::new(1.6_f32, alpha(color, 150)));
                p.circle_filled(u(fy, *fx), w * 0.09, color);
            }
        }
        _ => {
            p.circle_stroke(rect.center(), w * 0.32, s);
        }
    }
}

fn draw_star(painter: &egui::Painter, center: Pos2, r: f32, color: Color32) {
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        let rad = if i % 2 == 0 { r } else { r * 0.45 };
        pts.push(Pos2::new(center.x + a.cos() * rad, center.y + a.sin() * rad));
    }
    // Abanico de triángulos desde el centro: convex_polygon deformaba
    // la estrella cóncava en un rombo a tamaños grandes.
    for i in 0..10 {
        painter.add(egui::Shape::convex_polygon(
            vec![center, pts[i], pts[(i + 1) % 10]],
            color,
            Stroke::NONE,
        ));
    }
}

fn stars_text(n: u8) -> String {
    (0..3).map(|i| if i < n { '★' } else { '☆' }).collect()
}

/// Fila de 3 estrellas dibujadas; devuelve el ancho usado.
fn draw_stars(painter: &egui::Painter, left_center: Pos2, n: u8, size: f32) -> f32 {
    for i in 0..3 {
        let c = Pos2::new(left_center.x + size * (0.5 + i as f32 * 1.15), left_center.y);
        draw_star(painter, c, size * 0.5, if i < n { ORANGE } else { alpha(MUTED, 90) });
    }
    size * 3.3
}

fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, LINE))
        .rounding(10.0)
        .inner_margin(14.0)
        .shadow(egui::epaint::Shadow {
            offset: Vec2::new(0.0, 6.0),
            blur: 18.0,
            spread: 0.0,
            color: Color32::from_black_alpha(70),
        })
}

fn text_width(ui: &egui::Ui, text: &str, size: f32, strong: bool) -> f32 {
    let font = if strong {
        FontId::proportional(size)
    } else {
        FontId::proportional(size)
    };
    ui.painter().layout_no_wrap(text.to_string(), font, TEXT).size().x
}

/// Botón principal relleno con hover animado y foco visible.
fn primary_button(ui: &mut egui::Ui, text: &str, color: Color32, width: f32) -> egui::Response {
    let h = 40.0;
    let w = width.max(text_width(ui, text, 15.0, true) + 38.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.14);
    let painter = ui.painter_at(rect.expand(6.0));
    if t > 0.01 {
        painter.rect_filled(rect.expand(3.0 * t), 14.0, alpha(color, (60.0 * t) as u8));
    }
    painter.rect_filled(rect, 7.0, lerp_color(color, shade(color, 1.18), t));
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 13.0, Stroke::new(2.0_f32, TEXT));
    }
    // Icono play si el texto empieza por «Tocar» o «Jugar» o «Continuar»/«Empezar».
    let with_icon = ["Tocar", "Jugar", "Continuar", "Empezar", "Repetir lección"]
        .iter()
        .any(|p| text.starts_with(p));
    let ink = Color32::from_rgb(9, 13, 15);
    if with_icon {
        let tw = text_width(ui, text, 16.0, true);
        let start = rect.center().x - (tw + 26.0) / 2.0;
        draw_icon(&painter, Rect::from_min_size(Pos2::new(start, rect.center().y - 8.0), Vec2::splat(16.0)), "play", ink);
        painter.text(Pos2::new(start + 26.0, rect.center().y), Align2::LEFT_CENTER, text, FontId::proportional(16.0), ink);
    } else {
        painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(16.0), ink);
    }
    resp
}

/// Botón secundario (contorno) con hover animado.
fn ghost_button(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    let h = 40.0;
    let w = width.max(text_width(ui, text, 14.5, false) + 32.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.14);
    let painter = ui.painter_at(rect.expand(4.0));
    painter.rect_filled(rect, 7.0, lerp_color(PANEL2, Color32::from_rgb(52, 52, 56), t));
    painter.rect_stroke(rect, 7.0, Stroke::new(1.0_f32, lerp_color(LINE, accent(), t * 0.7)));
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 13.0, Stroke::new(2.0_f32, TEXT));
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(15.0), TEXT);
    resp
}

/// Botón pequeño para barras de control del reproductor.
fn small_button(ui: &mut egui::Ui, text: &str, active: bool) -> egui::Response {
    let w = text_width(ui, text, 13.5, active) + 26.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || active, 0.14);
    let painter = ui.painter_at(rect.expand(3.0));
    let base = if active { alpha(accent(), 90) } else { PANEL2 };
    painter.rect_filled(rect, 6.0, lerp_color(base, Color32::from_rgb(54, 54, 58), t * if active { 0.3 } else { 1.0 }));
    painter.rect_stroke(
        rect,
        9.0,
        Stroke::new(1.0_f32, if active { accent() } else { lerp_color(LINE, MUTED, t) }),
    );
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 10.0, Stroke::new(2.0_f32, TEXT));
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(13.5),
        if active { accent() } else { TEXT },
    );
    resp
}

/// Chip de filtro seleccionable.
fn chip(ui: &mut egui::Ui, text: &str, active: bool, color: Color32) -> egui::Response {
    let w = text_width(ui, text, 13.0, active) + 28.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || active, 0.14);
    let painter = ui.painter_at(rect.expand(3.0));
    if active {
        painter.rect_filled(rect, 6.0, color);
        painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.5), Color32::from_rgb(9, 13, 15));
    } else {
        painter.rect_filled(rect, 6.0, lerp_color(PANEL, PANEL2, t));
        painter.rect_stroke(rect, 6.0, Stroke::new(1.0_f32, lerp_color(LINE, color, t)));
        // Punto de color del género.
        painter.circle_filled(Pos2::new(rect.left() + 13.0, rect.center().y), 4.0, color);
        painter.text(
            Pos2::new(rect.left() + 23.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(13.5),
            lerp_color(MUTED, TEXT, t),
        );
    }
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 17.0, Stroke::new(2.0_f32, TEXT));
    }
    resp
}

/// Etiqueta informativa (no clicable).
fn tag(ui: &mut egui::Ui, text: &str, color: Color32) {
    let w = text_width(ui, text, 12.0, true) + 18.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 21.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, alpha(color, 78));
    painter.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, alpha(color, 215)));
    painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), color);
}

/// Barra de progreso sin texto dentro (el texto va fuera: nunca se solapa).
fn progress_bar(ui: &mut egui::Ui, frac: f32, width: f32, color: Color32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(40.0), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, height / 2.0, Color32::from_rgb(46, 46, 50));
    let fw = rect.width() * frac.clamp(0.0, 1.0);
    if fw > 2.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new(fw.max(height), height));
        painter.rect_filled(fill, height / 2.0, color);

    }
}

/// Anillo de progreso (arco) dibujado con segmentos.
fn draw_ring(painter: &egui::Painter, center: Pos2, r: f32, frac: f32, color: Color32, width: f32) {
    painter.circle_stroke(center, r, Stroke::new(width, Color32::from_rgb(46, 46, 50)));
    let frac = frac.clamp(0.0, 1.0);
    if frac <= 0.001 {
        return;
    }
    let segs = 56;
    let pts: Vec<Pos2> = (0..=segs)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac * i as f32 / segs as f32;
            Pos2::new(center.x + a.cos() * r, center.y + a.sin() * r)
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(width, color)));
    // Extremo redondeado.
    let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac;
    painter.circle_filled(Pos2::new(center.x + a.cos() * r, center.y + a.sin() * r), width * 0.5, color);
}

fn section_title(ui: &mut egui::Ui, title: &str, subtitle: Option<&str>) {
    // Etiqueta de sección pequeña en mayúsculas, como la referencia.
    ui.label(
        egui::RichText::new(title.to_uppercase())
            .size(14.5)
            .strong()
            .color(TEXT),
    );
    if let Some(s) = subtitle {
        ui.label(egui::RichText::new(s).size(12.5).color(MUTED));
    }
    ui.add_space(8.0);
}

fn difficulty_dots(ui: &mut egui::Ui, level: u8, color: Color32) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0, 14.0), Sense::hover());
    let painter = ui.painter_at(rect);
    for i in 0..5u8 {
        let c = Pos2::new(rect.left() + 5.0 + i as f32 * 9.5, rect.center().y);
        if i < level {
            painter.circle_filled(c, 4.2, color);
        } else {
            painter.circle_stroke(c, 3.8, Stroke::new(1.1_f32, alpha(MUTED, 80)));
        }
    }
    resp.on_hover_text(format!("Dificultad {level} de 5"));
}

fn duration_text(lesson: &Lesson) -> String {
    let secs = lesson.total_beats() / lesson.bpm * 60.0;
    format!("{}:{:02}", (secs / 60.0) as u32, (secs % 60.0) as u32)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

/// Minúsculas sin acentos para el buscador.
fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

fn judgement_color(j: Judgement) -> Color32 {
    match j {
        Judgement::Perfect => GREEN,
        Judgement::Early => ORANGE,
        Judgement::Late => PURPLE,
        Judgement::Miss => RED,
    }
}

fn grade_of(precision: f32) -> (&'static str, Color32) {
    if precision >= 95.0 {
        ("S", ORANGE)
    } else if precision >= 85.0 {
        ("A", GREEN)
    } else if precision >= 70.0 {
        ("B", accent())
    } else {
        ("C", PURPLE)
    }
}

/// Estado MIDI en español claro, sin errores crudos de la librería.
fn friendly_midi_status(midi: &MidiEngine) -> String {
    if let Some(name) = &midi.connected {
        return format!("Conectado: {name}");
    }
    if midi.ports.is_empty() {
        "Sin instrumento MIDI conectado".into()
    } else {
        format!("{} dispositivo(s) disponible(s), ninguno conectado", midi.ports.len())
    }
}

fn friendly_audio_status(status: &str) -> String {
    if let Some(rest) = status.strip_prefix("Audio activo: ") {
        format!("Sonido activo · {rest}")
    } else if status.starts_with("Sin sonido") {
        "Sin sonido en este equipo: la app sigue funcionando en silencio".into()
    } else {
        status.to_string()
    }
}


// ---------- shell: sidebar + cabecera ----------

impl RitmiaApp {
    fn nav_to(&mut self, screen: Screen) {
        if screen != Screen::Game {
            // Salir del reproductor por la navegación cierra la partida.
            if self.screen == Screen::Game {
                self.game = None;
                self.song_playback = None;
                self.listen = None;
                self.mouse_held_note = None;
                self.held_notes.clear();
                self.held_pads.clear();
                self.audio.clear_music();
                // El archivo de la canción importada también se para:
                // antes seguía sonando en los menús.
                self.audio.stop_sample();
                self.flush_practice_time();
            }
        }
        self.go(screen);
    }

    fn open_library(&mut self, mode: Option<Mode>, genre: Option<&'static str>) {
        self.lib_mode = mode;
        if genre.is_some() {
            self.filter_genre = genre;
        }
        self.nav_to(Screen::Lessons(mode.unwrap_or(Mode::Keys)));
    }

    /// Siguiente lección recomendada para el hero de Inicio.
    fn recommended_lesson(&self) -> Option<(Lesson, String)> {
        let done = |l: &Lesson| {
            self.profile.completed_lessons.iter().any(|c| c == l.id)
                || self.profile.stars.get(l.id).copied().unwrap_or(0) > 0
        };
        if let Some(course_id) = &self.profile.current_course {
            if let Some(course) = logic::COURSES.iter().find(|c| c.id == course_id) {
                let prog = logic::course_progress(course, &self.profile.completed_lessons, &self.profile.stars);
                if let Some(next) = prog.next_lesson_id {
                    if let Some(l) = self.lessons.iter().find(|l| l.id == next) {
                        return Some((l.clone(), format!("Siguiente en tu curso · {}", course.title)));
                    }
                }
            }
        }
        // Recién llegado del onboarding: primera lección de un género
        // que dijo que le gusta (nivel principiante = dificultad baja).
        if self.profile.completed_lessons.is_empty()
            && !self.profile.onboarding_interests.is_empty()
        {
            let max_diff = if self.profile.onboarding_level.as_deref() == Some("toco") {
                3
            } else {
                2
            };
            if let Some(l) = self
                .lessons
                .iter()
                .filter(|l| {
                    self.profile
                        .onboarding_interests
                        .iter()
                        .any(|g| g == l.genre)
                        && l.difficulty <= max_diff
                })
                .min_by_key(|l| l.difficulty)
            {
                return Some((l.clone(), "De tu género favorito".into()));
            }
        }
        // Primera sin completar alternando Keys y Pads.
        let keys: Vec<&Lesson> = self.lessons.iter().filter(|l| l.mode == Mode::Keys).collect();
        let pads: Vec<&Lesson> = self.lessons.iter().filter(|l| l.mode == Mode::Pads).collect();
        for i in 0..keys.len().max(pads.len()) {
            for cand in [keys.get(i), pads.get(i)].into_iter().flatten() {
                if !done(cand) {
                    let any_done = self.lessons.iter().any(&done);
                    let reason = if any_done { "Continúa donde ibas" } else { "Empieza por aquí" };
                    return Some(((*cand).clone(), reason.into()));
                }
            }
        }
        // Todo completado: la de menos estrellas.
        self.lessons
            .iter()
            .min_by_key(|l| self.profile.stars.get(l.id).copied().unwrap_or(0))
            .map(|l| (l.clone(), "A por las 3 estrellas".into()))
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, compact: bool) {
        let width = ui.available_width();
        let _ = compact;
        ui.add_space(12.0);
        // Logo: marca dibujada (teclas + pads) + nombre.
        ui.horizontal(|ui| {
            ui.add_space((width - 38.0) / 2.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 10.0, PANEL2);
            painter.rect_stroke(rect, 10.0, Stroke::new(1.0_f32, LINE));
            // Teclas blancas a la izquierda.
            for i in 0..3 {
                let x = rect.left() + 6.0 + i as f32 * 6.0;
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(x, rect.top() + 8.0), Vec2::new(4.6, 16.0)),
                    1.5,
                    TEXT,
                );
            }
            for i in 0..2 {
                let x = rect.left() + 9.5 + i as f32 * 6.0;
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(x, rect.top() + 8.0), Vec2::new(3.6, 10.0)),
                    1.0,
                    BG,
                );
            }
            // Pads a la derecha.
            for (i, c) in [accent(), ORANGE, PURPLE, TEAL].iter().enumerate() {
                let x = rect.left() + 25.0 + (i % 2) as f32 * 7.0;
                let y = rect.top() + 7.0 + (i / 2) as f32 * 8.0;
                painter.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::splat(5.6)), 1.6, *c);
            }
            // Onda inferior.
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let x = rect.left() + 6.0 + i as f32 * 1.65;
                    Pos2::new(x, rect.bottom() - 7.0 + (i as f32 * 0.9).sin() * 2.4)
                })
                .collect();
            painter.add(egui::Shape::line(pts, Stroke::new(1.8_f32, accent())));
        });
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("RITMIA").size(12.5).strong().color(TEXT));
            ui.label(egui::RichText::new("Keys · Pads").size(9.5).color(MUTED));
        });
        ui.horizontal(|ui| {
        });
        ui.add_space(20.0);

        let in_library = matches!(self.screen, Screen::Lessons(_));
        let items: [(&str, &str, bool); 9] = [
            ("home", "Inicio", self.screen == Screen::Home),
            ("note", "Biblioteca", in_library && self.lib_mode.is_none()),
            ("keys", "Keys", in_library && self.lib_mode == Some(Mode::Keys)),
            ("pads", "Pads", in_library && self.lib_mode == Some(Mode::Pads)),
            ("disc", "Canciones", self.screen == Screen::Songs),
            ("course", "Cursos", matches!(self.screen, Screen::Courses | Screen::CourseDetail)),
            ("chart", "Progreso", self.screen == Screen::Calendar),
            ("trophy", "Trofeos", self.screen == Screen::Achievements),
            ("gear", "Ajustes", self.screen == Screen::Settings),
        ];
        let mut clicked: Option<usize> = None;
        for (i, (icon, label, active)) in items.iter().enumerate() {
            let h = 54.0;
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click());
            let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || *active, 0.16);
            let painter = ui.painter_at(rect);
            let inner = rect.shrink2(Vec2::new(6.0, 3.0));
            if *active {
                painter.rect_filled(inner, 8.0, alpha(accent(), 95));
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(inner.left(), inner.center().y - 14.0), Vec2::new(3.0, 28.0)),
                    2.0,
                    accent(),
                );
            } else if t > 0.01 {
                painter.rect_filled(inner, 8.0, alpha(PANEL2, (230.0 * t) as u8));
            }
            if resp.has_focus() {
                painter.rect_stroke(inner, 11.0, Stroke::new(2.0_f32, TEXT));
            }
            let icon_color = if *active { accent() } else { lerp_color(MUTED, TEXT, t) };
            let icon_rect = Rect::from_center_size(
                Pos2::new(inner.center().x, inner.top() + 19.0),
                Vec2::splat(22.0),
            );
            draw_icon(&painter, icon_rect, icon, icon_color);
            painter.text(
                Pos2::new(inner.center().x, inner.bottom() - 10.0),
                Align2::CENTER_CENTER,
                *label,
                FontId::proportional(10.5),
                if *active { TEXT } else { lerp_color(MUTED, TEXT, t) },
            );
            let resp = resp.on_hover_text(*label);
            if resp.clicked() {
                clicked = Some(i);
            }
            ui.add_space(2.0);
        }
        match clicked {
            Some(0) => self.nav_to(Screen::Home),
            Some(1) => self.open_library(None, None),
            Some(2) => self.open_library(Some(Mode::Keys), None),
            Some(3) => self.open_library(Some(Mode::Pads), None),
            Some(4) => self.nav_to(Screen::Songs),
            Some(5) => self.nav_to(Screen::Courses),
            Some(6) => self.nav_to(Screen::Calendar),
            Some(7) => self.nav_to(Screen::Achievements),
            Some(8) => self.nav_to(Screen::Settings),
            _ => {}
        }

        // Pie de la sidebar: instrumento (botón circular) + versión.
        let remaining = ui.available_height();
        if remaining > 92.0 {
            ui.add_space(remaining - 92.0);
        }
        ui.vertical_centered(|ui| {
            let connected = self.midi.connected.is_some();
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(46.0), Sense::click());
            let painter = ui.painter_at(rect.expand(6.0));
            painter.circle_stroke(
                rect.center(),
                21.0,
                Stroke::new(1.6_f32, if connected { GREEN } else { LINE }),
            );
            painter.circle_filled(
                rect.center(),
                21.0,
                alpha(if connected { GREEN } else { PANEL2 }, 90),
            );
            draw_icon(
                &painter,
                Rect::from_center_size(rect.center(), Vec2::splat(22.0)),
                "pads",
                if connected { GREEN } else { MUTED },
            );
            if connected {
                let pulse = 0.5 + 0.5 * (ui.ctx().input(|i| i.time) as f32 * 2.4).sin();
                painter.circle_filled(
                    Pos2::new(rect.right() - 4.0, rect.top() + 4.0),
                    4.0 + pulse * 1.2,
                    GREEN,
                );
                ui.ctx().request_repaint_after(Duration::from_millis(120));
            }
            let resp = resp.on_hover_text(if connected {
                "Instrumento listo: probar"
            } else {
                "Conectar instrumento MIDI"
            });
            if resp.clicked() {
                self.show_instrument = true;
            }
            ui.label(
                egui::RichText::new(if connected { "MIDI listo" } else { "MIDI" })
                    .size(10.5)
                    .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("v{}", update::CURRENT_VERSION))
                    .size(10.0)
                    .color(alpha(MUTED, 200)),
            );
        });
    }

    fn header(&mut self, ui: &mut egui::Ui, compact: bool) {
        let (title, subtitle) = match self.screen {
            Screen::Home => ("Inicio", "Tu práctica de hoy, de un vistazo"),
            Screen::Lessons(_) => ("Biblioteca", "Lecciones de Keys y Pads por género"),
            Screen::Game => ("Reproductor", "Toca cuando la nota llegue a la línea"),
            Screen::Results => ("Resultados", "Así ha ido tu actuación"),
            Screen::Review => ("Revisión", "Nota a nota, con su desviación"),
            Screen::Courses | Screen::CourseDetail => ("Cursos", "Secuencias por técnica y objetivo"),
            Screen::Calendar => ("Progreso", "Objetivo diario, semana y racha"),
            Screen::Achievements => ("Trofeos", "Rango Estrella Ritmia y desbloqueos"),
            Screen::Settings => ("Ajustes", "Instrumento, sonido y recompensas"),
            Screen::Songs => ("Mis canciones", "Importa MIDI, audio o enlaces y tócalos"),
            Screen::Onboarding => ("Bienvenido a Ritmia", "Un minuto para conocerte"),
        };
        let today = profile::today();
        let goal = self.profile.settings.daily_goal_min;
        let mins = logic::minutes_on(&self.profile.practice_secs, today);
        // Cabecera pintada a mano con posiciones fijas: el texto nunca se
        // solapa con la barra de XP ni se comprime en columnas.
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 50.0), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.text(
            Pos2::new(rect.left(), rect.top() + 13.0),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(19.0),
            TEXT,
        );
        if !compact {
            painter.text(
                Pos2::new(rect.left(), rect.top() + 34.0),
                Align2::LEFT_CENTER,
                subtitle,
                FontId::proportional(12.0),
                MUTED,
            );
        }
        // Bloque derecho: [anillo objetivo] [racha] [nivel + XP].
        let xp_w = if compact { 128.0 } else { 176.0 };
        let flame_w = if compact { 56.0 } else { 78.0 };
        let ring_w = if compact { 58.0 } else { 168.0 };
        let mut x = rect.right();
        // Nivel + XP (texto encima de la barra, nunca sobre ella).
        x -= xp_w;
        painter.text(
            Pos2::new(x, rect.top() + 14.0),
            Align2::LEFT_CENTER,
            format!("Nivel {}", self.profile.level()),
            FontId::proportional(14.0),
            TEXT,
        );
        painter.text(
            Pos2::new(x + xp_w, rect.top() + 14.0),
            Align2::RIGHT_CENTER,
            format!("{} / 500 XP", self.profile.xp % 500),
            FontId::proportional(12.5),
            MUTED,
        );
        let bar = Rect::from_min_size(Pos2::new(x, rect.top() + 30.0), Vec2::new(xp_w, 8.0));
        painter.rect_filled(bar, 4.0, Color32::from_rgb(38, 46, 58));
        let fw = bar.width() * self.profile.level_progress().clamp(0.0, 1.0);
        if fw > 2.0 {
            painter.rect_filled(Rect::from_min_size(bar.min, Vec2::new(fw.max(8.0), 8.0)), 4.0, accent());
            painter.rect_filled(
                Rect::from_min_size(bar.min, Vec2::new(fw.max(8.0), 3.6)),
                2.0,
                alpha(Color32::WHITE, 52),
            );
        }
        painter.text(
            Pos2::new(x, rect.top() + 43.0),
            Align2::LEFT_CENTER,
            format!("{} XP en total", self.profile.xp),
            FontId::proportional(11.5),
            alpha(MUTED, 200),
        );
        // Separador.
        x -= 18.0;
        painter.line_segment(
            [Pos2::new(x, rect.top() + 6.0), Pos2::new(x, rect.bottom() - 6.0)],
            Stroke::new(1.0_f32, LINE),
        );
        // Racha.
        x -= flame_w;
        draw_icon(
            &painter,
            Rect::from_min_size(Pos2::new(x, rect.top() + 6.0), Vec2::splat(21.0)),
            "flame",
            ORANGE,
        );
        painter.text(
            Pos2::new(x + 26.0, rect.top() + 17.0),
            Align2::LEFT_CENTER,
            format!(
                "{}",
                self.profile
                    .current_streak()
                    .max(logic::streak_from(&self.profile.practice_secs, today))
            ),
            FontId::proportional(18.0),
            TEXT,
        );
        if !compact {
            painter.text(
                Pos2::new(x + 2.0, rect.top() + 42.0),
                Align2::LEFT_CENTER,
                "racha (días)",
                FontId::proportional(11.5),
                MUTED,
            );
        }
        // Separador.
        x -= 18.0;
        painter.line_segment(
            [Pos2::new(x, rect.top() + 6.0), Pos2::new(x, rect.bottom() - 6.0)],
            Stroke::new(1.0_f32, LINE),
        );
        // Objetivo diario con anillo de progreso (clicable: va a Progreso).
        x -= ring_w;
        let ring_rect = Rect::from_min_size(Pos2::new(x, rect.top() + 3.0), Vec2::splat(48.0));
        let resp = ui.interact(ring_rect, egui::Id::new("header-daily-ring"), Sense::click());
        let frac = (mins / goal).clamp(0.0, 1.0);
        let anim = ui.ctx().animate_value_with_time(egui::Id::new("daily-ring"), frac, 0.7);
        draw_ring(
            &painter,
            ring_rect.center(),
            20.0,
            anim,
            if frac >= 1.0 { GREEN } else { accent() },
            5.5,
        );
        painter.text(
            ring_rect.center(),
            Align2::CENTER_CENTER,
            format!("{:.0}%", frac * 100.0),
            FontId::proportional(11.5),
            TEXT,
        );
        if resp.clicked() {
            self.nav_to(Screen::Calendar);
        }
        resp.on_hover_text("Objetivo diario: ver progreso");
        if !compact {
            painter.text(
                Pos2::new(x + 58.0, rect.top() + 17.0),
                Align2::LEFT_CENTER,
                "Objetivo hoy",
                FontId::proportional(14.0),
                TEXT,
            );
            painter.text(
                Pos2::new(x + 58.0, rect.top() + 38.0),
                Align2::LEFT_CENTER,
                format!("{mins:.0} / {goal:.0} min"),
                FontId::proportional(12.5),
                MUTED,
            );
        }
        self.update_banner(ui);
    }

    fn update_banner(&mut self, ui: &mut egui::Ui) {
        if !self.banner_dismissed {
            if let UpdateState::Available(rel) = &self.update_state {
                let rel = rel.clone();
                ui.add_space(8.0);
                egui::Frame::none()
                    .fill(alpha(ORANGE, 26))
                    .stroke(Stroke::new(1.0_f32, alpha(ORANGE, 120)))
                    .rounding(12.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                            draw_icon(&ui.painter_at(rect), rect, "bolt", ORANGE);
                            ui.label(
                                egui::RichText::new(format!(
                                    "Hay una versión nueva de Ritmia: {} (tienes {}). Se descarga, se verifica y se instala sola.",
                                    rel.version,
                                    update::CURRENT_VERSION
                                ))
                                .color(TEXT),
                            );
                            if small_button(ui, "Actualizar ahora", true).clicked() {
                                self.update_rx = Some(update::spawn_install(rel.clone()));
                                self.update_state = UpdateState::Working("Preparando descarga…".into());
                            }
                            if small_button(ui, "Ahora no", false).clicked() {
                                self.banner_dismissed = true;
                            }
                        });
                    });
            }
        }
        if let UpdateState::Working(s) = &self.update_state {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(format!("Actualización: {s}")).color(accent()));
        }
        if let Some(msg) = &self.status_msg {
            if self.screen != Screen::Settings {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(msg).size(13.5).color(accent()));
            }
        }
    }

    // ---------- Inicio ----------

    // ---------- onboarding de primera vez ----------

    fn finish_onboarding(&mut self) {
        self.profile.onboarding_done = true;
        if let Some(level) = self.onboarding_level {
            self.profile.onboarding_level = Some(level.to_string());
        }
        if !self.onboarding_interests.is_empty() {
            let mut interests: Vec<String> = self
                .onboarding_interests
                .iter()
                .map(|g| g.to_string())
                .collect();
            interests.sort();
            self.profile.onboarding_interests = interests;
        }
        self.save_profile();
        self.go(Screen::Home);
    }

    /// Bienvenida de primera vez (saltable): toca la rejilla, nivel,
    /// intereses y cierre. Fondo oscuro con cuadraditos tenues, tarjetas
    /// de respuesta y botón Continuar. Identidad Ritmia propia.
    fn onboarding_screen(&mut self, ui: &mut egui::Ui) {
        // Fondo negro con cuadraditos de colores dispersos y tenues.
        let full = ui.max_rect().expand(20.0);
        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, BG);
        square_pattern(&painter, full, 3);
        let avail = ui.available_width();
        let w = avail.min(720.0);
        let mut action: Option<&str> = None;
        ui.horizontal(|ui| {
            ui.add_space(((avail - w) / 2.0).max(0.0));
            ui.vertical(|ui| {
                ui.set_width(w);
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("RITMIA").size(21.0).strong().color(TEXT));
                    ui.label(egui::RichText::new("Keys · Pads").size(13.0).color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if small_button(ui, "Saltar", false).clicked() {
                            action = Some("skip");
                        }
                    });
                });
                ui.add_space(10.0);
                // Progreso de pasos.
                ui.horizontal(|ui| {
                    for i in 0..4u8 {
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(52.0, 7.0), Sense::hover());
                        ui.painter_at(rect).rect_filled(
                            rect,
                            3.5,
                            if i <= self.onboarding_step {
                                accent()
                            } else {
                                Color32::from_rgb(42, 50, 62)
                            },
                        );
                        ui.add_space(6.0);
                    }
                    ui.label(
                        egui::RichText::new(format!("Paso {} de 4", self.onboarding_step + 1))
                            .size(12.5)
                            .color(MUTED),
                    );
                });
                ui.add_space(26.0);
                match self.onboarding_step {
                    0 => {
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new("Toca unas notas. ¿Se oyen bien?")
                                    .size(21.0)
                                    .strong()
                                    .color(GOLD),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(
                                    "Esta es tu rejilla 4×4: kick, snare, hat y clap. Tócala con el ratón, el teclado o tu controlador MIDI.",
                                )
                                .size(13.5)
                                .color(MUTED),
                            );
                            ui.add_space(20.0);
                            // Rejilla 4×4 gris central que se enciende al tocar.
                            let side = 66.0f32;
                            let gap = 5.0f32;
                            let total = side * 4.0 + gap * 3.0;
                            let (grid, _) =
                                ui.allocate_exact_size(Vec2::splat(total), Sense::hover());
                            let painter = ui.painter_at(grid.expand(8.0));
                            let mut tapped: Option<u8> = None;
                            for pad in 0..16u8 {
                                let (col, row) = pad_display_pos(pad, false);
                                let pr = Rect::from_min_size(
                                    Pos2::new(
                                        grid.left() + col as f32 * (side + gap),
                                        grid.top() + row as f32 * (side + gap),
                                    ),
                                    Vec2::splat(side),
                                );
                                let touched = self.onboarding_touched.contains(&pad);
                                let color = pad_color(pad);
                                painter.rect_filled(
                                    pr,
                                    5.0,
                                    if touched {
                                        color
                                    } else {
                                        Color32::from_rgb(108, 108, 112)
                                    },
                                );
                                if touched {
                                    painter.text(
                                        Pos2::new(pr.left() + 7.0, pr.top() + 12.0),
                                        Align2::LEFT_CENTER,
                                        lessons::pad_sound_name(pad).to_uppercase(),
                                        FontId::proportional(10.5),
                                        Color32::from_rgb(9, 13, 15),
                                    );
                                }
                                painter.text(
                                    Pos2::new(pr.right() - 9.0, pr.bottom() - 14.0),
                                    Align2::RIGHT_CENTER,
                                    PAD_KEYS[pad as usize].1,
                                    FontId::proportional(12.0),
                                    if touched {
                                        alpha(Color32::from_rgb(9, 13, 15), 210)
                                    } else {
                                        alpha(MUTED, 190)
                                    },
                                );
                                if pointer_just_pressed_in(ui, pr).is_some() {
                                    tapped = Some(pad);
                                }
                            }
                            if let Some(pad) = tapped {
                                self.onboarding_touched.insert(pad);
                                self.audio.drum(pad, 112);
                            }
                            ui.add_space(16.0);
                            ui.label(
                                egui::RichText::new(if self.onboarding_touched.is_empty() {
                                    "Toca cualquier pad para escucharlo".to_string()
                                } else {
                                    format!("{} pads tocados. Suena bien, ¿eh?", self.onboarding_touched.len())
                                })
                                .size(13.5)
                                .color(MUTED),
                            );
                        });
                    }
                    1 => {
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new("¿Cuánto has tocado antes?")
                                    .size(21.0)
                                    .strong()
                                    .color(GOLD),
                            );
                        });
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new("Para proponerte la primera lección a tu nivel. Puedes cambiar de idea cuando quieras.")
                                .size(15.0)
                                .color(MUTED),
                        );
                        ui.add_space(20.0);
                        for (id, title, desc, icon) in [
                            ("principiante", "Empiezo de cero", "Nunca he tocado piano ni pads. Paso 1 y sin prisa.", "note"),
                            ("algo", "He tocado un poco", "Sé seguir un pulso y quiero ritmo de verdad.", "bolt"),
                            ("toco", "Toco un instrumento", "Vengo a por grooves y velocidad desde el principio.", "flame"),
                        ] {
                            let selected = self.onboarding_level == Some(id);
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(w, 68.0), Sense::click());
                            let painter = ui.painter_at(rect);
                            painter.rect_filled(
                                rect,
                                16.0,
                                if selected { PANEL2 } else { PANEL },
                            );
                            painter.rect_stroke(
                                rect,
                                16.0,
                                Stroke::new(
                                    if selected { 2.0_f32 } else { 1.0_f32 },
                                    if selected { accent() } else { LINE },
                                ),
                            );
                            let icon_rect = Rect::from_min_size(
                                Pos2::new(rect.left() + 20.0, rect.center().y - 17.0),
                                Vec2::splat(34.0),
                            );
                            painter.circle_filled(
                                icon_rect.center(),
                                24.0,
                                alpha(accent(), if selected { 52 } else { 26 }),
                            );
                            draw_icon(&painter, icon_rect, icon, accent());
                            painter.text(
                                Pos2::new(rect.left() + 74.0, rect.center().y - 13.0),
                                Align2::LEFT_CENTER,
                                title,
                                FontId::proportional(19.0),
                                TEXT,
                            );
                            painter.text(
                                Pos2::new(rect.left() + 74.0, rect.center().y + 15.0),
                                Align2::LEFT_CENTER,
                                desc,
                                FontId::proportional(14.0),
                                MUTED,
                            );
                            if selected {
                                draw_icon(
                                    &painter,
                                    Rect::from_min_size(
                                        Pos2::new(rect.right() - 48.0, rect.center().y - 13.0),
                                        Vec2::splat(26.0),
                                    ),
                                    "check",
                                    accent(),
                                );
                            }
                            if resp.clicked() {
                                self.onboarding_level = Some(id);
                            }
                            ui.add_space(12.0);
                        }
                    }
                    2 => {
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new("¿Qué te gusta escuchar?")
                                    .size(21.0)
                                    .strong()
                                    .color(GOLD),
                            );
                        });
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new("Elige los géneros que quieras: tu sesión de hoy tirará de ahí.")
                                .size(15.0)
                                .color(MUTED),
                        );
                        ui.add_space(22.0);
                        ui.horizontal_wrapped(|ui| {
                            for genre in [
                                "pop", "funk", "hip-hop", "electrónica", "rock", "house",
                                "latin", "ambient", "techno", "R&B", "afrobeats", "breakbeat",
                            ] {
                                let selected = self.onboarding_interests.contains(genre);
                                if chip(ui, genre, selected, genre_color(genre)).clicked() {
                                    if selected {
                                        self.onboarding_interests.remove(genre);
                                    } else {
                                        self.onboarding_interests.insert(genre);
                                    }
                                }
                            }
                        });
                        ui.add_space(18.0);
                        ui.label(
                            egui::RichText::new(if self.onboarding_interests.is_empty() {
                                "Sin elegir también vale: empezamos por lo básico.".to_string()
                            } else {
                                format!("{} género{} elegido{}", self.onboarding_interests.len(),
                                    if self.onboarding_interests.len() == 1 { "" } else { "s" },
                                    if self.onboarding_interests.len() == 1 { "" } else { "s" })
                            })
                            .size(13.5)
                            .color(MUTED),
                        );
                    }
                    _ => {
                        ui.vertical_centered(|ui| {
                            ui.add_space(10.0);
                            let (rect, _) = ui.allocate_exact_size(Vec2::splat(132.0), Sense::hover());
                            let painter = ui.painter_at(rect.expand(10.0));
                            painter.circle_filled(rect.center(), 62.0, alpha(GOLD, 34));
                            draw_hexagon(
                                &painter,
                                rect.center(),
                                52.0,
                                alpha(GOLD, 46),
                                Stroke::new(2.2_f32, GOLD),
                            );
                            draw_icon(
                                &painter,
                                Rect::from_center_size(rect.center(), Vec2::splat(52.0)),
                                "star",
                                GOLD,
                            );
                            ui.add_space(18.0);
                            ui.label(
                                egui::RichText::new("¡BUEN GUSTO!")
                                    .size(40.0)
                                    .strong()
                                    .italics()
                                    .color(TEXT),
                            );
                            ui.add_space(8.0);
                            let level = match self.onboarding_level {
                                Some("algo") => "ya has tocado un poco",
                                Some("toco") => "ya tocas un instrumento",
                                _ => "empiezas de cero, perfecto",
                            };
                            let tastes = if self.onboarding_interests.is_empty() {
                                "exploraremos géneros sobre la marcha".to_string()
                            } else {
                                let mut list: Vec<&str> =
                                    self.onboarding_interests.iter().copied().collect();
                                list.sort();
                                format!("te va el {}", list.join(", "))
                            };
                            ui.label(
                                egui::RichText::new(format!(
                                    "Como {level} y {tastes}, te he preparado la sesión de hoy."
                                ))
                                .size(16.0)
                                .color(MUTED),
                            );
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new("5 minutos al día y la racha hace el resto.")
                                    .size(14.0)
                                    .color(accent()),
                            );
                        });
                    }
                }
                ui.add_space(30.0);
                ui.horizontal(|ui| {
                    if self.onboarding_step > 0 && ghost_button(ui, "Atrás", 110.0).clicked() {
                        self.onboarding_step -= 1;
                    }
                    ui.vertical_centered(|ui| {
                        let label = if self.onboarding_step >= 3 {
                            "Empezar a tocar"
                        } else {
                            "Continuar"
                        };
                        if primary_button(ui, label, BLUE, 200.0).clicked() {
                            action = Some(if self.onboarding_step >= 3 { "finish" } else { "next" });
                        }
                    });
                });
                ui.add_space(20.0);
            });
        });
        match action {
            Some("skip") | Some("finish") => self.finish_onboarding(),
            Some("next") => self.onboarding_step = (self.onboarding_step + 1).min(3),
            _ => {}
        }
    }

    fn home_screen(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("home-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail = ui.available_width();
                let w = avail.min(1500.0).min((avail - 8.0).max(320.0));
                ui.horizontal(|ui| {
                    ui.add_space(((avail - w - 8.0) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        self.home_content(ui, w);
                    });
                });
            });
    }

    fn home_content(&mut self, ui: &mut egui::Ui, w: f32) {
        ui.add_space(6.0);
        self.today_session(ui, w);
        ui.add_space(24.0);
        // Tarjetas Keys / Pads.
        if w >= 720.0 {
            ui.horizontal(|ui| {
                let cw = (w - 32.0) / 2.0;
                self.mode_card(ui, Mode::Keys, cw);
                ui.add_space(16.0);
                self.mode_card(ui, Mode::Pads, cw);
            });
        } else {
            self.mode_card(ui, Mode::Keys, w);
            ui.add_space(14.0);
            self.mode_card(ui, Mode::Pads, w);
        }
        ui.add_space(24.0);
        section_title(ui, "Cursos", Some("Secuencias ordenadas por técnica: sigue la siguiente lección recomendada."));
        self.courses_row(ui, w);
        ui.add_space(24.0);
        section_title(ui, "Explora por género", Some("Toca un género para ver sus lecciones en la biblioteca."));
        self.genres_row(ui);
        ui.add_space(24.0);
        self.new_row(ui, w);
        ui.add_space(10.0);
        if w >= 720.0 {
            ui.horizontal(|ui| {
                let cw = (w - 32.0) / 2.0;
                ui.vertical(|ui| {
                    ui.set_width(cw);
                    self.week_card(ui, cw);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.set_width(cw);
                    self.rank_card(ui, cw);
                });
            });
        } else {
            self.week_card(ui, w);
            ui.add_space(14.0);
            self.rank_card(ui, w);
        }
        ui.add_space(18.0);
        self.instrument_strip(ui, w);
        ui.add_space(16.0);
        ui.label(
            egui::RichText::new(
                "Sin hardware: Keys con la fila A–K (Z/X cambia de octava) y ratón sobre el piano; \
                 Pads con 1234 / QWER / ASDF / ZXCV y ratón sobre la rejilla.",
            )
            .size(13.0)
            .color(MUTED),
        );
        ui.add_space(22.0);
    }

    /// Lección floja para «Dominar»: completada con pocas estrellas o
    /// con un paso a medias. Si no hay, la de menos estrellas.
    fn weak_lesson(&self) -> Option<Lesson> {
        let mut candidates: Vec<&Lesson> = self
            .lessons
            .iter()
            .filter(|l| {
                let stars = self.profile.stars.get(l.id).copied().unwrap_or(0);
                (1..=2).contains(&stars)
                    || self.step_stars_for(l.id).iter().any(|s| (1..=2).contains(s))
            })
            .collect();
        candidates.sort_by_key(|l| {
            (
                self.profile.stars.get(l.id).copied().unwrap_or(0),
                l.difficulty,
            )
        });
        candidates
            .first()
            .map(|l| (*l).clone())
            .or_else(|| {
                self.lessons
                    .iter()
                    .min_by_key(|l| self.profile.stars.get(l.id).copied().unwrap_or(0))
                    .cloned()
            })
    }

    /// Siguiente lección del curso en curso (o del primero) para «Aprender».
    fn course_next_lesson_excluding(&self, exclude: Option<&str>) -> Option<(Lesson, String)> {
        let courses: Vec<&logic::Course> = self
            .profile
            .current_course
            .as_ref()
            .and_then(|id| logic::COURSES.iter().find(|c| &c.id == id))
            .into_iter()
            .chain(logic::COURSES.iter())
            .collect();
        for course in courses {
            // Primera sin completar del curso que no sea la excluida
            // (Aprender no debe repetir la tarjeta de Tocar).
            for id in course.lesson_ids {
                if Some(*id) == exclude {
                    continue;
                }
                let done = self.profile.completed_lessons.iter().any(|c| c == id)
                    || self.profile.stars.get(*id).copied().unwrap_or(0) > 0;
                if !done {
                    if let Some(l) = self.lessons.iter().find(|l| l.id == *id) {
                        return Some((l.clone(), course.title.to_string()));
                    }
                }
            }
        }
        None
    }

    /// Tarjeta de la sesión de hoy. Devuelve true si se pulsa tocar.
    fn session_card(
        &mut self,
        ui: &mut egui::Ui,
        kind: &str,
        kind_color: Color32,
        lesson: &Lesson,
        note: &str,
        button: &str,
        w: f32,
    ) -> bool {
        let color = genre_color(lesson.genre);
        let stars = self.profile.stars.get(lesson.id).copied().unwrap_or(0);
        let step = self.step_for(lesson.id);
        let mut clicked = false;
        egui::Frame::none()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, LINE))
            .rounding(16.0)
            .inner_margin(0.0)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w);
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 78.0), Sense::click());
                    let painter = ui.painter_at(rect.expand(4.0));
                    genre_art(
                        &painter,
                        Rect::from_min_max(
                            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                            Pos2::new(rect.right() - 1.0, rect.bottom()),
                        ),
                        color,
                        lesson.id,
                        0.0,
                    );
                    // Etiqueta del tipo de sesión.
                    let pill = Rect::from_min_size(
                        Pos2::new(rect.left() + 12.0, rect.top() + 12.0),
                        Vec2::new(84.0, 22.0),
                    );
                    painter.rect_filled(pill, 4.0, kind_color);
                    painter.text(
                        pill.center(),
                        Align2::CENTER_CENTER,
                        kind,
                        FontId::proportional(13.0),
                        Color32::from_rgb(9, 13, 15),
                    );
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(rect.right() - 76.0, rect.top() + 10.0),
                            Pos2::new(rect.right() - 12.0, rect.top() + 38.0),
                        ),
                        9.0,
                        alpha(BG, 150),
                    );
                    draw_stars(&painter, Pos2::new(rect.right() - 70.0, rect.top() + 24.0), stars, 16.0);
                    if resp.clicked() {
                        clicked = true;
                    }
                    egui::Frame::none().inner_margin(12.0).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(w - 24.0);
                            ui.label(
                                egui::RichText::new(lesson.title)
                                    .size(16.5)
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.add_space(3.0);
                            ui.label(egui::RichText::new(note).size(13.0).color(MUTED));
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {} · {:.0} BPM · {}",
                                    lesson.mode.label(),
                                    lesson.genre,
                                    lesson.bpm,
                                    duration_text(lesson)
                                ))
                                .size(12.0)
                                .color(color),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Paso").size(12.5).color(MUTED));
                                for s in 1..=4u8 {
                                    if chip(ui, &s.to_string(), step == s, accent()).clicked() {
                                        self.manual_steps.insert(lesson.id.to_string(), s);
                                    }
                                }
                            });
                            ui.add_space(12.0);
                            if primary_button(ui, button, kind_color, w - 24.0).clicked() {
                                clicked = true;
                            }
                        });
                    });
                });
            });
        clicked
    }

    /// Saludo + sesión de hoy (tocar/dominar/aprender) + reto semanal.
    fn today_session(&mut self, ui: &mut egui::Ui, w: f32) {
        let today = profile::today();
        let goal = self.profile.settings.daily_goal_min;
        let mins = logic::minutes_on(&self.profile.practice_secs, today);
        let streak = self
            .profile
            .current_streak()
            .max(logic::streak_from(&self.profile.practice_secs, today));
        ui.label(
            egui::RichText::new(if streak > 0 {
                format!("Hola, racha de {streak} días")
            } else {
                "Hola, a tocar".to_string()
            })
            .size(27.0)
            .strong()
            .italics()
            .color(GOLD),
        );
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new("SUMÉRGETE EN LA SESIÓN DE HOY")
                .size(12.5)
                .strong()
                .color(TEXT),
        );
        ui.label(
            egui::RichText::new(format!(
                "Tres paradas cortas. Objetivo {mins:.0}/{goal:.0} min{}",
                if mins >= goal { " · cumplido" } else { "" }
            ))
            .size(15.0)
            .color(MUTED),
        );
        ui.add_space(10.0);
        let tocar = self.recommended_lesson();
        let dominar = self.weak_lesson();
        let aprender =
            self.course_next_lesson_excluding(tocar.as_ref().map(|(l, _)| l.id));
        let mut start: Option<(Lesson, PlayMode)> = None;
        let cols = if w >= 760.0 { 3 } else { 1 };
        let card_w = if cols == 3 { (w - 32.0) / 3.0 } else { w };
        let mut cards: Vec<(&str, Color32, Lesson, String, &str, PlayMode)> = Vec::new();
        if let Some((lesson, reason)) = tocar {
            cards.push(("TOCAR", accent(), lesson, reason, "Tocar ahora", PlayMode::Tocar));
        }
        if let Some(lesson) = dominar {
            let stars = self.profile.stars.get(lesson.id).copied().unwrap_or(0);
            cards.push((
                "DOMINAR",
                ORANGE,
                lesson,
                if stars > 0 {
                    format!("Tu paso flojo: {stars}/3 estrellas, a por la siguiente")
                } else {
                    "Refuerza lo básico en Práctica, sin presión".into()
                },
                "Practicar",
                PlayMode::Practica,
            ));
        }
        if let Some((lesson, course)) = aprender {
            cards.push((
                "APRENDER",
                PURPLE,
                lesson,
                format!("Siguiente en {course}"),
                "Aprender",
                PlayMode::Tocar,
            ));
        }
        if cols == 3 {
            ui.horizontal(|ui| {
                for (i, (kind, color, lesson, note, button, mode)) in cards.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(16.0);
                    }
                    if self.session_card(ui, kind, *color, lesson, note, button, card_w) {
                        start = Some((lesson.clone(), *mode));
                    }
                }
            });
        } else {
            for (kind, color, lesson, note, button, mode) in &cards {
                if self.session_card(ui, kind, *color, lesson, note, button, card_w) {
                    start = Some((lesson.clone(), *mode));
                }
                ui.add_space(14.0);
            }
        }
        if let Some((lesson, mode)) = start {
            let step = self.step_for(lesson.id);
            self.start_lesson(lesson, false, mode, step, None);
            return;
        }
        // Reto semanal con progreso y protecciones guardadas.
        ui.add_space(18.0);
        let week_days = logic::week_goal_days(&self.profile.practice_secs, today, goal);
        let week_start = logic::week_start(today);
        let week_mins: f32 = (0..7)
            .map(|i| logic::minutes_on(&self.profile.practice_secs, week_start + i))
            .sum();
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_width(w - 36.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(46.0), Sense::hover());
                let painter = ui.painter_at(rect);
                painter.circle_filled(rect.center(), 22.0, alpha(ORANGE, 36));
                draw_icon(
                    &painter,
                    Rect::from_center_size(rect.center(), Vec2::splat(28.0)),
                    "flame",
                    ORANGE,
                );
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.set_width((w - 330.0).max(220.0));
                    ui.label(
                        egui::RichText::new("Reto semanal")
                            .size(18.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "Objetivo diario en 3 días · llevas {week_days}/3 · {week_mins:.0} min esta semana{}",
                            if self.profile.streak_protections > 0 {
                                format!(
                                    " · {} protección{} de racha guardada{}",
                                    self.profile.streak_protections,
                                    if self.profile.streak_protections == 1 { "" } else { "es" },
                                    if self.profile.streak_protections == 1 { "" } else { "s" }
                                )
                            } else {
                                " · al cumplirlo ganas una protección de racha".into()
                            }
                        ))
                        .size(13.5)
                        .color(MUTED),
                    );
                    ui.add_space(8.0);
                    progress_bar(
                        ui,
                        week_days as f32 / 3.0,
                        (w - 360.0).max(180.0),
                        if week_days >= 3 { GREEN } else { ORANGE },
                        10.0,
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ghost_button(ui, "Ver progreso", 150.0).clicked() {
                        self.nav_to(Screen::Calendar);
                    }
                });
            });
        });
    }

    /// Fila de novedades: lecciones avanzadas con arte y estrellas.
    fn new_row(&mut self, ui: &mut egui::Ui, w: f32) {
        section_title(
            ui,
            "Novedades para ti",
            Some("Las lecciones con más chicha del catálogo, por si hoy te sobra energía."),
        );
        let mut picks: Vec<Lesson> = self.lessons.clone();
        picks.sort_by_key(|l| (std::cmp::Reverse(l.difficulty), std::cmp::Reverse(l.bpm as i32)));
        picks.truncate(6);
        let cols = if w >= 900.0 { 6 } else if w >= 640.0 { 3 } else { 2 };
        let card_w = (w - (cols - 1) as f32 * 14.0) / cols as f32;
        let mut start: Option<Lesson> = None;
        for row in picks.chunks(cols) {
            ui.horizontal(|ui| {
                for (i, lesson) in row.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(14.0);
                    }
                    let color = genre_color(lesson.genre);
                    let stars = self.profile.stars.get(lesson.id).copied().unwrap_or(0);
                    egui::Frame::none()
                        .fill(PANEL)
                        .stroke(Stroke::new(1.0_f32, LINE))
                        .rounding(14.0)
                        .inner_margin(0.0)
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(card_w);
                                let (rect, resp) =
                                    ui.allocate_exact_size(Vec2::new(card_w, 92.0), Sense::click());
                                let painter = ui.painter_at(rect.expand(4.0));
                                genre_art(
                                    &painter,
                                    Rect::from_min_max(
                                        Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                                        Pos2::new(rect.right() - 1.0, rect.bottom()),
                                    ),
                                    color,
                                    lesson.id,
                                    0.0,
                                );
                                draw_stars(
                                    &painter,
                                    Pos2::new(rect.left() + 12.0, rect.bottom() - 16.0),
                                    stars,
                                    15.0,
                                );
                                if resp.clicked() {
                                    start = Some(lesson.clone());
                                }
                                egui::Frame::none().inner_margin(12.0).show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width(card_w - 24.0);
                                        ui.label(
                                            egui::RichText::new(truncate(lesson.title, 24))
                                                .size(15.0)
                                                .strong()
                                                .color(TEXT),
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} · {:.0} BPM · {}",
                                                lesson.mode.label(),
                                                lesson.bpm,
                                                duration_text(lesson)
                                            ))
                                            .size(12.5)
                                            .color(MUTED),
                                        );
                                    });
                                });
                            });
                        });
                }
            });
            ui.add_space(14.0);
        }
        if let Some(lesson) = start {
            let step = self.step_for(lesson.id);
            self.start_lesson(lesson, false, PlayMode::Tocar, step, None);
        }
    }

    #[allow(dead_code)]
    fn hero(&mut self, ui: &mut egui::Ui, w: f32) {
        let Some((lesson, reason)) = self.recommended_lesson() else { return };
        let color = genre_color(lesson.genre);
        let step = self.step_for(lesson.id);
        let mut action: Option<&str> = None;
        egui::Frame::none()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, LINE))
            .rounding(20.0)
            .inner_margin(0.0)
            .shadow(egui::epaint::Shadow {
                offset: Vec2::new(0.0, 10.0),
                blur: 26.0,
                spread: 0.0,
                color: Color32::from_black_alpha(90),
            })
            .show(ui, |ui| {
                ui.set_width(w);
                ui.horizontal(|ui| {
                    let art_w = (w * 0.36).clamp(230.0, 400.0);
                    let text_w = w - art_w - 8.0;
                    egui::Frame::none().inner_margin(24.0).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(text_w - 48.0);
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                                draw_icon(&ui.painter_at(rect), rect, "bolt", color);
                                ui.label(
                                    egui::RichText::new(reason.to_uppercase())
                                        .size(12.5)
                                        .strong()
                                        .color(color),
                                );
                            });
                            ui.add_space(6.0);
                            ui.label(egui::RichText::new(lesson.title).size(32.0).strong().color(TEXT));
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new(lesson.desc).size(15.0).color(MUTED));
                            ui.add_space(12.0);
                            ui.horizontal_wrapped(|ui| {
                                tag(ui, lesson.mode.label(), accent());
                                tag(ui, lesson.genre, color);
                                tag(ui, &format!("{:.0} BPM", lesson.bpm), MUTED);
                                tag(ui, &format!("Duración {}", duration_text(&lesson)), MUTED);
                                if lesson.drill {
                                    tag(ui, "Drill · bucle", ORANGE);
                                }
                                difficulty_dots(ui, lesson.difficulty, color);
                            });
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Paso").size(13.0).color(MUTED));
                                for s in 1..=4u8 {
                                    if chip(ui, &s.to_string(), step == s, accent()).clicked() {
                                        self.manual_steps.insert(lesson.id.to_string(), s);
                                    }
                                }
                                ui.label(
                                    egui::RichText::new(logic::STEP_NAMES[(step - 1) as usize])
                                        .size(13.0)
                                        .color(MUTED),
                                );
                            });
                            ui.add_space(16.0);
                            ui.horizontal_wrapped(|ui| {
                                if primary_button(ui, "Tocar ahora", accent(), 190.0).clicked() {
                                    action = Some("play");
                                }
                                if ghost_button(ui, "Práctica", 130.0).clicked() {
                                    action = Some("practice");
                                }
                                if ghost_button(ui, "Vista previa", 150.0).clicked() {
                                    action = Some("preview");
                                }
                            });
                        });
                    });
                    // Arte del género con botón de play superpuesto.
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(art_w, 292.0), Sense::click());
                    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.18);
                    let painter = ui.painter_at(rect);
                    let art_rect = Rect::from_min_max(
                        Pos2::new(rect.left(), rect.top() + 1.0),
                        Pos2::new(rect.right() - 1.0, rect.bottom() - 1.0),
                    );
                    genre_art(&painter, art_rect, color, lesson.id, 0.0);
                    // Icono del modo en grande, translúcido.
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(rect.center().x, rect.center().y - 34.0),
                        Vec2::splat(96.0),
                    );
                    draw_icon(
                        &painter,
                        icon_rect,
                        if lesson.mode == Mode::Keys { "keys" } else { "pads" },
                        alpha(TEXT, 210),
                    );
                    // Botón play circular.
                    let c = Pos2::new(rect.center().x, rect.center().y + 52.0);
                    let r = 30.0 + t * 4.0;
                    painter.circle_filled(c, r + 7.0, alpha(color, (70.0 + 60.0 * t) as u8));
                    painter.circle_filled(c, r, accent());
                    draw_icon(
                        &painter,
                        Rect::from_center_size(c, Vec2::splat(30.0)),
                        "play",
                        Color32::from_rgb(9, 13, 15),
                    );
                    if resp.clicked() {
                        action = Some("play");
                    }
                    resp.on_hover_text("Tocar esta lección");
                });
            });
        match action {
            Some("play") => self.start_lesson(lesson, false, PlayMode::Tocar, step, None),
            Some("practice") => self.start_lesson(lesson, false, PlayMode::Practica, step, None),
            Some("preview") => self.start_lesson(lesson, true, PlayMode::Tocar, step, None),
            _ => {}
        }
    }

    fn mode_card(&mut self, ui: &mut egui::Ui, mode: Mode, w: f32) {
        let (title, desc, color) = match mode {
            Mode::Keys => ("Keys · Piano", "Notas, escalas, acordes, melodías y dos manos sobre el piano.", TEAL),
            Mode::Pads => ("Pads · Finger drumming", "Kick, snare, hat y clap en la rejilla 4×4, a tu ritmo.", ORANGE),
        };
        let total = self.lessons.iter().filter(|l| l.mode == mode).count();
        let done = self
            .lessons
            .iter()
            .filter(|l| l.mode == mode && self.profile.stars.get(l.id).copied().unwrap_or(0) > 0)
            .count();
        let stars: u32 = self
            .lessons
            .iter()
            .filter(|l| l.mode == mode)
            .map(|l| self.profile.stars.get(l.id).copied().unwrap_or(0) as u32)
            .sum();
        let mut open = false;
        egui::Frame::none()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, LINE))
            .rounding(18.0)
            .inner_margin(0.0)
            .shadow(egui::epaint::Shadow {
                offset: Vec2::new(0.0, 8.0),
                blur: 22.0,
                spread: 0.0,
                color: Color32::from_black_alpha(80),
            })
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w);
                    // Banda de arte con el instrumento dibujado.
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 118.0), Sense::click());
                    let painter = ui.painter_at(rect);
                    let art = Rect::from_min_max(
                        Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                        Pos2::new(rect.right() - 1.0, rect.bottom()),
                    );
                    genre_art(&painter, art, color, if mode == Mode::Keys { "mode-keys" } else { "mode-pads" }, 1.7);
                    match mode {
                        Mode::Keys => {
                            // Piano miniatura.
                            let pw = (w * 0.62).min(300.0);
                            let px = rect.center().x - pw / 2.0;
                            let py = rect.bottom() - 58.0;
                            let whites = 10;
                            let ww = pw / whites as f32;
                            for i in 0..whites {
                                painter.rect_filled(
                                    Rect::from_min_size(Pos2::new(px + i as f32 * ww + 1.0, py), Vec2::new(ww - 2.0, 50.0)),
                                    3.0,
                                    Color32::from_rgb(236, 234, 226),
                                );
                            }
                            for i in 0..whites - 1 {
                                if matches!(i % 7, 2 | 6) {
                                    continue;
                                }
                                painter.rect_filled(
                                    Rect::from_min_size(
                                        Pos2::new(px + (i + 1) as f32 * ww - ww * 0.3, py),
                                        Vec2::new(ww * 0.6, 30.0),
                                    ),
                                    2.0,
                                    Color32::from_rgb(24, 27, 33),
                                );
                            }
                        }
                        Mode::Pads => {
                            let cell = 34.0;
                            let gx = rect.center().x - (cell * 4.0 + 18.0) / 2.0;
                            let gy = rect.bottom() - 92.0;
                            let cols = [TEAL, ORANGE, Color32::from_rgb(96, 165, 250), PURPLE];
                            for pad in 0..16u8 {
                                let x = gx + (pad % 4) as f32 * (cell + 6.0);
                                let y = gy + (pad / 4) as f32 * 22.0;
                                let c = cols[lessons::pad_sound(pad) as usize];
                                painter.rect_filled(
                                    Rect::from_min_size(Pos2::new(x, y), Vec2::new(cell, 17.0)),
                                    4.0,
                                    alpha(c, if pad % 5 == 0 { 235 } else { 110 }),
                                );
                            }
                        }
                    }
                    if resp.clicked() {
                        open = true;
                    }
                    egui::Frame::none().inner_margin(18.0).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(w - 36.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width((w - 150.0).max(200.0));
                                    ui.label(egui::RichText::new(title).size(22.0).strong().color(TEXT));
                                    ui.label(egui::RichText::new(desc).size(14.0).color(MUTED));
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
                                    let painter = ui.painter_at(rect);
                                    let frac = done as f32 / total.max(1) as f32;
                                    let anim = ui.ctx().animate_value_with_time(
                                        egui::Id::new(("mode-ring", mode.label())),
                                        frac,
                                        0.7,
                                    );
                                    draw_ring(&painter, rect.center(), 23.0, anim, color, 6.0);
                                    painter.text(
                                        rect.center(),
                                        Align2::CENTER_CENTER,
                                        format!("{done}/{total}"),
                                        FontId::proportional(13.0),
                                        TEXT,
                                    );
                                });
                            });
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(Vec2::new(64.0, 18.0), Sense::hover());
                                draw_stars(&ui.painter_at(rect), Pos2::new(rect.left(), rect.center().y), (stars.min(3)) as u8, 17.0);
                                ui.label(
                                    egui::RichText::new(format!("{stars} estrellas · {done} de {total} lecciones"))
                                        .size(13.5)
                                        .color(MUTED),
                                );
                            });
                            ui.add_space(12.0);
                            if primary_button(ui, &format!("Ver lecciones {}", mode.label()), color, 210.0).clicked() {
                                open = true;
                            }
                        });
                    });
                });
            });
        if open {
            self.open_library(Some(mode), None);
        }
    }

    fn courses_row(&mut self, ui: &mut egui::Ui, _w: f32) {
        let mut continue_id: Option<&'static str> = None;
        let mut open_id: Option<&'static str> = None;
        egui::ScrollArea::horizontal()
            .id_salt("home-courses")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (idx, course) in logic::COURSES.iter().enumerate() {
                        let color = course_color(idx);
                        let prog = logic::course_progress(course, &self.profile.completed_lessons, &self.profile.stars);
                        let duration = logic::course_duration_min(course, &self.lessons);
                        egui::Frame::none()
                            .fill(PANEL)
                            .stroke(Stroke::new(1.0_f32, LINE))
                            .rounding(16.0)
                            .inner_margin(0.0)
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(302.0);
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(302.0, 78.0), Sense::click());
                                    let painter = ui.painter_at(rect);
                                    genre_art(
                                        &painter,
                                        Rect::from_min_max(
                                            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                                            Pos2::new(rect.right() - 1.0, rect.bottom()),
                                        ),
                                        color,
                                        course.id,
                                        idx as f32,
                                    );
                                    draw_icon(
                                        &painter,
                                        Rect::from_min_size(Pos2::new(rect.left() + 16.0, rect.center().y - 15.0), Vec2::splat(30.0)),
                                        "course",
                                        alpha(TEXT, 225),
                                    );
                                    painter.text(
                                        Pos2::new(rect.right() - 14.0, rect.center().y),
                                        Align2::RIGHT_CENTER,
                                        format!("{:.0}%", prog.percent),
                                        FontId::proportional(20.0),
                                        TEXT,
                                    );
                                    if resp.clicked() {
                                        open_id = Some(course.id);
                                    }
                                    egui::Frame::none().inner_margin(16.0).show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width(270.0);
                                            ui.label(
                                                egui::RichText::new(truncate(course.title, 38))
                                                    .size(16.5)
                                                    .strong()
                                                    .color(TEXT),
                                            );
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{} · {} lecciones · ~{:.0} min · {} estrellas",
                                                    course.level, prog.total, duration, prog.stars
                                                ))
                                                .size(12.5)
                                                .color(MUTED),
                                            );
                                            ui.add_space(8.0);
                                            progress_bar(ui, prog.percent / 100.0, 270.0, color, 7.0);
                                            ui.add_space(12.0);
                                            ui.horizontal(|ui| {
                                                if primary_button(
                                                    ui,
                                                    if prog.completed == 0 { "Empezar" } else { "Continuar" },
                                                    color,
                                                    140.0,
                                                )
                                                .clicked()
                                                {
                                                    continue_id = Some(course.id);
                                                }
                                                if ghost_button(ui, "Ver secuencia", 140.0).clicked() {
                                                    open_id = Some(course.id);
                                                }
                                            });
                                        });
                                    });
                                });
                            });
                        ui.add_space(14.0);
                    }
                });
            });
        if let Some(id) = open_id {
            self.selected_course = Some(id);
            self.profile.current_course = Some(id.to_string());
            self.save_profile();
            self.nav_to(Screen::CourseDetail);
        }
        if let Some(id) = continue_id {
            self.continue_course(id);
        }
    }

    fn continue_course(&mut self, id: &'static str) {
        self.selected_course = Some(id);
        self.profile.current_course = Some(id.to_string());
        self.save_profile();
        if let Some(course) = logic::COURSES.iter().find(|c| c.id == id) {
            let prog = logic::course_progress(course, &self.profile.completed_lessons, &self.profile.stars);
            let next_id = prog.next_lesson_id.unwrap_or(course.lesson_ids[0]);
            if let Some(lesson) = self.lessons.iter().find(|l| l.id == next_id).cloned() {
                let step = self.step_for(lesson.id);
                self.start_lesson(lesson, false, PlayMode::Tocar, step, None);
            }
        }
    }

    fn genres_row(&mut self, ui: &mut egui::Ui) {
        let mut chosen: Option<&'static str> = None;
        egui::ScrollArea::horizontal()
            .id_salt("home-genres")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for genre in lessons::GENRES {
                        let color = genre_color(genre);
                        let count = self.lessons.iter().filter(|l| l.genre == *genre).count();
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(168.0, 92.0), Sense::click());
                        let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.16);
                        let painter = ui.painter_at(rect.expand(4.0));
                        let card = rect.shrink(1.0);
                        genre_art(&painter, card, color, genre, 0.0);
                        painter.rect_stroke(card, 14.0, Stroke::new(1.0 + t, lerp_color(LINE, color, t)));
                        painter.text(
                            Pos2::new(card.left() + 14.0, card.bottom() - 34.0),
                            Align2::LEFT_CENTER,
                            *genre,
                            FontId::proportional(16.0),
                            TEXT,
                        );
                        painter.text(
                            Pos2::new(card.left() + 14.0, card.bottom() - 15.0),
                            Align2::LEFT_CENTER,
                            format!("{count} lección{}", if count == 1 { "" } else { "es" }),
                            FontId::proportional(12.0),
                            alpha(TEXT, 190),
                        );
                        if resp.clicked() {
                            chosen = Some(genre);
                        }
                        ui.add_space(12.0);
                    }
                });
            });
        if let Some(g) = chosen {
            self.open_library(None, Some(g));
        }
    }

    fn week_card(&mut self, ui: &mut egui::Ui, w: f32) {
        let today = profile::today();
        let goal = self.profile.settings.daily_goal_min;
        let start = logic::week_start(today);
        let week_days = logic::week_goal_days(&self.profile.practice_secs, today, goal);
        card_frame().show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(w - 36.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Tu semana").size(18.0).strong().color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "Objetivo semanal {week_days}/3{}",
                                if week_days >= 3 { " · cumplido" } else { "" }
                            ))
                            .size(13.0)
                            .color(if week_days >= 3 { GREEN } else { MUTED }),
                        );
                    });
                });
                ui.add_space(12.0);
                // Barras por día con línea de objetivo.
                let chart_h = 104.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w - 36.0, chart_h), Sense::hover());
                let painter = ui.painter_at(rect);
                let max_min = (0..7)
                    .map(|i| logic::minutes_on(&self.profile.practice_secs, start + i))
                    .fold(goal, f32::max)
                    * 1.25;
                let goal_y = rect.bottom() - 22.0 - (goal / max_min) * (chart_h - 34.0);
                // Línea de objetivo punteada.
                let mut x = rect.left();
                while x < rect.right() {
                    painter.line_segment(
                        [Pos2::new(x, goal_y), Pos2::new((x + 7.0).min(rect.right()), goal_y)],
                        Stroke::new(1.2_f32, alpha(ORANGE, 170)),
                    );
                    x += 12.0;
                }
                painter.text(
                    Pos2::new(rect.right(), goal_y - 9.0),
                    Align2::RIGHT_CENTER,
                    format!("objetivo {goal:.0} min"),
                    FontId::proportional(11.0),
                    ORANGE,
                );
                let col_w = rect.width() / 7.0;
                for i in 0..7i64 {
                    let day = start + i;
                    let mins = logic::minutes_on(&self.profile.practice_secs, day);
                    let met = mins >= goal;
                    let is_today = day == today;
                    let cx = rect.left() + col_w * (i as f32 + 0.5);
                    let bar_h = if mins > 0.0 {
                        ((mins / max_min) * (chart_h - 34.0)).max(6.0)
                    } else {
                        4.0
                    };
                    let bar = Rect::from_min_max(
                        Pos2::new(cx - 15.0, rect.bottom() - 22.0 - bar_h),
                        Pos2::new(cx + 15.0, rect.bottom() - 22.0),
                    );
                    painter.rect_filled(
                        bar,
                        5.0,
                        if met {
                            GREEN
                        } else if mins > 0.0 {
                            accent()
                        } else {
                            Color32::from_rgb(38, 46, 58)
                        },
                    );
                    if is_today {
                        painter.rect_stroke(bar.expand(2.5), 7.0, Stroke::new(1.6_f32, TEXT));
                    }
                    if mins > 0.0 {
                        painter.text(
                            Pos2::new(cx, bar.top() - 9.0),
                            Align2::CENTER_CENTER,
                            format!("{mins:.0}"),
                            FontId::proportional(11.5),
                            MUTED,
                        );
                    }
                    painter.text(
                        Pos2::new(cx, rect.bottom() - 9.0),
                        Align2::CENTER_CENTER,
                        ["L", "M", "X", "J", "V", "S", "D"][i as usize],
                        FontId::proportional(12.0),
                        if is_today { TEXT } else { MUTED },
                    );
                }
                ui.add_space(8.0);
                if small_button(ui, "Ver calendario de progreso", false).clicked() {
                    self.nav_to(Screen::Calendar);
                }
            });
        });
    }

    fn rank_card(&mut self, ui: &mut egui::Ui, w: f32) {
        let points = logic::consistency_points(
            self.profile.total_practice_min(),
            self.profile.lessons_completed,
            self.profile.active_days(),
        );
        let rank = logic::rank_index(points);
        card_frame().show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(w - 36.0);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    draw_icon(&ui.painter_at(rect), rect, "trophy", ORANGE);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(logic::RANKS[rank].name).size(19.0).strong().color(ORANGE));
                        ui.label(
                            egui::RichText::new(format!("{points} puntos de constancia · participación, no precisión"))
                                .size(12.5)
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(12.0);
                if let Some(next) = logic::RANKS.get(rank + 1) {
                    let cur = logic::RANKS[rank].points_needed;
                    let frac = (points - cur) as f32 / (next.points_needed - cur).max(1) as f32;
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("Siguiente: {}", next.name)).size(13.5).color(TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(format!("{points} / {} pts", next.points_needed))
                                    .size(12.5)
                                    .color(MUTED),
                            );
                        });
                    });
                    ui.add_space(6.0);
                    progress_bar(ui, frac, w - 36.0, ORANGE, 8.0);
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(format!("Al llegar desbloqueas: {}", next.unlock))
                            .size(13.0)
                            .color(MUTED),
                    );
                } else {
                    ui.label(egui::RichText::new("Rango máximo alcanzado. ¡A mantener la racha!").color(GREEN));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "Trofeos {}/{} · Lecciones completadas {}",
                            self.profile.achievements.len(),
                            ACHIEVEMENTS.len(),
                            self.profile.lessons_completed
                        ))
                        .size(13.0)
                        .color(MUTED),
                    );
                });
                ui.add_space(8.0);
                if small_button(ui, "Ver trofeos", false).clicked() {
                    self.nav_to(Screen::Achievements);
                }
            });
        });
    }

    fn instrument_strip(&mut self, ui: &mut egui::Ui, w: f32) {
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_width(w - 36.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(42.0), Sense::hover());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 12.0, alpha(accent(), 30));
                draw_icon(
                    &painter,
                    Rect::from_center_size(rect.center(), Vec2::splat(28.0)),
                    "instrument",
                    accent(),
                );
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Tu instrumento").size(17.0).strong().color(TEXT));
                    ui.label(egui::RichText::new(friendly_midi_status(&self.midi)).size(13.5).color(MUTED));
                    ui.label(egui::RichText::new(friendly_audio_status(&self.audio.status)).size(12.5).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if self.midi.connected.is_some() {
                        "Probar instrumento"
                    } else {
                        "Conectar instrumento"
                    };
                    if primary_button(ui, label, accent(), 220.0).clicked() {
                        self.show_instrument = true;
                    }
                });
            });
        });
    }
}


// ---------- biblioteca, cursos, progreso, trofeos ----------

impl RitmiaApp {
    /// Página con scroll y columna centrada de ancho máximo.
    fn page(&mut self, ui: &mut egui::Ui, id: &str, max_w: f32, content: impl FnOnce(&mut Self, &mut egui::Ui, f32)) {
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail = ui.available_width();
                let w = avail.min(max_w).min((avail - 8.0).max(320.0));
                ui.horizontal(|ui| {
                    ui.add_space(((avail - w - 8.0) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        content(self, ui, w);
                    });
                });
            });
    }

    fn lessons_screen(&mut self, ui: &mut egui::Ui, _mode: Mode) {
        self.page(ui, "library-scroll", 1500.0, |app, ui, w| {
            ui.add_space(2.0);
            // Buscador + selector de paso.
            ui.horizontal_wrapped(|ui| {
                egui::Frame::none()
                    .fill(PANEL2)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .rounding(12.0)
                    .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            draw_icon(&ui.painter_at(rect), rect, "search", MUTED);
                            ui.add(
                                egui::TextEdit::singleline(&mut app.search)
                                    .hint_text("Busca por título, género o modo…")
                                    .desired_width(250.0)
                                    .frame(false)
                                    .font(FontId::proportional(15.0)),
                            );
                            if !app.search.is_empty() && small_button(ui, "Limpiar", false).clicked() {
                                app.search.clear();
                            }
                        });
                    });
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("Cada lección empieza en su paso siguiente (nueva = Paso 1).")
                        .size(12.5)
                        .color(MUTED),
                );
            });
            ui.add_space(12.0);
            // Chips de modo.
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Modo").size(13.5).strong().color(MUTED));
                if chip(ui, "Todos", app.lib_mode.is_none(), accent()).clicked() {
                    app.lib_mode = None;
                }
                if chip(ui, "Keys · Piano", app.lib_mode == Some(Mode::Keys), TEAL).clicked() {
                    app.lib_mode = Some(Mode::Keys);
                }
                if chip(ui, "Pads · Finger drumming", app.lib_mode == Some(Mode::Pads), ORANGE).clicked() {
                    app.lib_mode = Some(Mode::Pads);
                }
                ui.add_space(12.0);
                ui.label(egui::RichText::new("Dificultad").size(13.5).strong().color(MUTED));
                if chip(ui, "Todas", app.filter_diff == 0, accent()).clicked() {
                    app.filter_diff = 0;
                }
                for d in 1..=5u8 {
                    if chip(ui, &d.to_string(), app.filter_diff == d, ORANGE).clicked() {
                        app.filter_diff = d;
                    }
                }
            });
            ui.add_space(10.0);
            // Chips de género (fila desplazable).
            egui::ScrollArea::horizontal()
                .id_salt("library-genres")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Género").size(13.5).strong().color(MUTED));
                        if chip(ui, "Todos", app.filter_genre.is_none(), accent()).clicked() {
                            app.filter_genre = None;
                        }
                        for genre in lessons::GENRES {
                            if chip(ui, genre, app.filter_genre == Some(genre), genre_color(genre)).clicked() {
                                app.filter_genre = Some(genre);
                            }
                        }
                    });
                });
            ui.add_space(16.0);

            // Filtrado.
            let query = normalize(app.search.trim());
            let filtered: Vec<Lesson> = app
                .lessons
                .iter()
                .filter(|l| app.lib_mode.map(|m| l.mode == m).unwrap_or(true))
                .filter(|l| app.filter_genre.map(|g| l.genre == g).unwrap_or(true))
                .filter(|l| app.filter_diff == 0 || l.difficulty == app.filter_diff)
                .filter(|l| {
                    query.is_empty()
                        || normalize(l.title).contains(&query)
                        || normalize(l.desc).contains(&query)
                        || normalize(l.genre).contains(&query)
                        || normalize(l.mode.label()).contains(&query)
                })
                .cloned()
                .collect();
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("{} lección{}", filtered.len(), if filtered.len() == 1 { "" } else { "es" }))
                        .size(14.0)
                        .strong()
                        .color(TEXT),
                );
                let filters_active = app.lib_mode.is_some()
                    || app.filter_genre.is_some()
                    || app.filter_diff != 0
                    || !app.search.is_empty();
                if filters_active && small_button(ui, "Quitar filtros", false).clicked() {
                    app.lib_mode = None;
                    app.filter_genre = None;
                    app.filter_diff = 0;
                    app.search.clear();
                }
            });
            ui.add_space(12.0);

            if filtered.is_empty() {
                card_frame().show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.set_width(w - 36.0);
                        ui.add_space(18.0);
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                        draw_icon(&ui.painter_at(rect), rect, "search", MUTED);
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new("Ninguna lección con esos filtros").size(18.0).strong().color(TEXT));
                        ui.label(
                            egui::RichText::new("Prueba otro género, baja la dificultad o limpia el buscador.")
                                .color(MUTED),
                        );
                        ui.add_space(14.0);
                        if primary_button(ui, "Quitar filtros", accent(), 190.0).clicked() {
                            app.lib_mode = None;
                            app.filter_genre = None;
                            app.filter_diff = 0;
                            app.search.clear();
                        }
                        ui.add_space(18.0);
                    });
                });
            } else {
                let cols = (((w + 12.0) / 212.0).floor() as usize).clamp(1, 6);
                let card_w = (w - (cols - 1) as f32 * 12.0) / cols as f32;
                let mut start: Option<(Lesson, bool, PlayMode)> = None;
                for row in filtered.chunks(cols) {
                    ui.horizontal(|ui| {
                        for (i, lesson) in row.iter().enumerate() {
                            if i > 0 {
                                ui.add_space(12.0);
                            }
                            if let Some(s) = app.lesson_card(ui, lesson, card_w) {
                                start = Some(s);
                            }
                        }
                    });
                    ui.add_space(12.0);
                }
                if let Some((lesson, preview, play_mode)) = start {
                    let step = app.step_for(lesson.id);
                    app.start_lesson(lesson, preview, play_mode, step, None);
                }
            }
            ui.add_space(22.0);
        });
    }

    /// Tarjeta de lección de la biblioteca. Devuelve la acción elegida.
    fn lesson_card(&mut self, ui: &mut egui::Ui, lesson: &Lesson, w: f32) -> Option<(Lesson, bool, PlayMode)> {
        let color = genre_color(lesson.genre);
        let stars = self.profile.stars.get(lesson.id).copied().unwrap_or(0);
        let _best = self.profile.best_score.get(lesson.id).copied();
        let step_stars: Vec<u8> = (1..=4u8)
            .map(|s| self.profile.step_stars.get(&format!("{}#{s}", lesson.id)).copied().unwrap_or(0))
            .collect();
        let mut action: Option<(Lesson, bool, PlayMode)> = None;
        egui::Frame::none()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, LINE))
            .rounding(16.0)
            .inner_margin(0.0)
            .shadow(egui::epaint::Shadow {
                offset: Vec2::new(0.0, 6.0),
                blur: 18.0,
                spread: 0.0,
                color: Color32::from_black_alpha(70),
            })
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w);
                    // Arte por género con distintivos.
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 86.0), Sense::click());
                    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.16);
                    let painter = ui.painter_at(rect.expand(4.0));
                    let art = Rect::from_min_max(
                        Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                        Pos2::new(rect.right() - 1.0, rect.bottom()),
                    );
                    genre_art(&painter, art, color, lesson.id, 0.0);
                    if t > 0.01 {
                        painter.rect_stroke(art, 15.0, Stroke::new(1.6_f32, alpha(color, (190.0 * t) as u8)));
                    }
                    // Icono del modo.
                    let icon_rect = Rect::from_min_size(Pos2::new(rect.left() + 10.0, rect.top() + 9.0), Vec2::splat(22.0));
                    painter.rect_filled(icon_rect.expand(4.0), 6.0, alpha(BG, 190));
                    draw_icon(
                        &painter,
                        icon_rect,
                        if lesson.mode == Mode::Keys { "keys" } else { "pads" },
                        TEXT,
                    );
                    // Estrellas arriba a la derecha.
                    painter.rect_filled(
                        Rect::from_min_max(Pos2::new(rect.right() - 66.0, rect.top() + 8.0), Pos2::new(rect.right() - 8.0, rect.top() + 32.0)),
                        6.0,
                        alpha(BG, 190),
                    );
                    draw_stars(&painter, Pos2::new(rect.right() - 61.0, rect.top() + 20.0), stars, 14.0);
                    // Género + drill abajo a la izquierda.
                    painter.text(
                        Pos2::new(rect.left() + 10.0, rect.bottom() - 13.0),
                        Align2::LEFT_CENTER,
                        lesson.genre,
                        FontId::proportional(13.0),
                        color,
                    );
                    if lesson.drill {
                        painter.text(
                            Pos2::new(rect.right() - 10.0, rect.bottom() - 13.0),
                            Align2::RIGHT_CENTER,
                            "DRILL · bucle",
                            FontId::proportional(12.0),
                            ORANGE,
                        );
                    }
                    if resp.clicked() {
                        action = Some((lesson.clone(), false, PlayMode::Tocar));
                    }
                    resp.on_hover_text("Tocar esta lección");

                    egui::Frame::none().inner_margin(10.0).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(w - 20.0);
                            ui.label(
                                egui::RichText::new(truncate(lesson.title, 26))
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT),
                            )
                            .on_hover_text(lesson.title);
                            ui.add_space(2.0);
                            // Descripción con altura fija: tarjetas alineadas.
                            ui.allocate_ui_with_layout(
                                Vec2::new(w - 20.0, 30.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.label(egui::RichText::new(lesson.desc).size(12.0).color(MUTED));
                                },
                            );
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                difficulty_dots(ui, lesson.difficulty, color);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{:.0} BPM · {} · {} notas",
                                        lesson.bpm,
                                        duration_text(lesson),
                                        lesson.events.len()
                                    ))
                                    .size(11.5)
                                    .color(MUTED),
                                );
                            });
                            ui.add_space(7.0);
                            // Progreso por pasos: 4 segmentos con estrellas.
                            // Tocar un segmento elige ese paso para esta
                            // lección (elección manual de la sesión).
                            let chosen_step = self.step_for(lesson.id);
                            let seg_w = (w - 20.0 - 18.0) / 4.0;
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(w - 20.0, 26.0), Sense::hover());
                            let painter = ui.painter_at(rect);
                            let mut manual_pick: Option<u8> = None;
                            for (i, s) in step_stars.iter().enumerate() {
                                let x = rect.left() + i as f32 * (seg_w + 6.0);
                                let seg = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(seg_w, 8.0));
                                let hit = Rect::from_min_size(
                                    Pos2::new(x, rect.top() - 2.0),
                                    Vec2::new(seg_w, 30.0),
                                );
                                let resp = ui.interact(
                                    hit,
                                    egui::Id::new(("lesson-step", lesson.id, i)),
                                    Sense::click(),
                                );
                                if resp.clicked() {
                                    manual_pick = Some((i + 1) as u8);
                                }
                                let resp = resp.on_hover_text(format!(
                                    "Empezar en el {}",
                                    logic::STEP_NAMES[i]
                                ));
                                let _ = resp;
                                painter.rect_filled(seg, 4.0, Color32::from_rgb(38, 46, 58));
                                if *s > 0 {
                                    painter.rect_filled(
                                        Rect::from_min_size(seg.min, Vec2::new(seg_w * (*s as f32 / 3.0), 8.0)),
                                        4.0,
                                        accent(),
                                    );
                                }
                                if chosen_step == (i + 1) as u8 {
                                    painter.rect_stroke(
                                        hit.expand(1.0),
                                        6.0,
                                        Stroke::new(1.2_f32, alpha(accent(), 170)),
                                    );
                                }
                                painter.text(
                                    Pos2::new(x + seg_w / 2.0, rect.top() + 20.0),
                                    Align2::CENTER_CENTER,
                                    format!("P{} {}", i + 1, stars_text(*s)),
                                    FontId::proportional(10.5),
                                    if chosen_step == (i + 1) as u8 {
                                        accent()
                                    } else if *s > 0 {
                                        MUTED
                                    } else {
                                        alpha(MUTED, 130)
                                    },
                                );
                            }
                            if let Some(pick) = manual_pick {
                                self.manual_steps.insert(lesson.id.to_string(), pick);
                            }
                            ui.add_space(8.0);
                            // Botón naranja de tocar + dos secundarios
                            // pequeños (densidad de la referencia).
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let bw = (w - 20.0 - 10.0) / 3.0;
                                for (label, fill, ink, act) in [
                                    ("Previa", PANEL2, TEXT, (true, PlayMode::Tocar)),
                                    ("Práctica", PANEL2, TEXT, (false, PlayMode::Practica)),
                                    ("▶ Tocar", ORANGE, Color32::from_rgb(20, 12, 4), (false, PlayMode::Tocar)),
                                ] {
                                    let (rect, resp) = ui
                                        .allocate_exact_size(Vec2::new(bw, 30.0), Sense::click());
                                    let painter = ui.painter_at(rect);
                                    let t = ui
                                        .ctx()
                                        .animate_bool_with_time(resp.id, resp.hovered(), 0.12);
                                    painter.rect_filled(
                                        rect,
                                        5.0,
                                        lerp_color(fill, shade(fill, 1.25), t),
                                    );
                                    if fill == PANEL2 {
                                        painter.rect_stroke(
                                            rect,
                                            5.0,
                                            Stroke::new(1.0_f32, LINE),
                                        );
                                    }
                                    painter.text(
                                        rect.center(),
                                        Align2::CENTER_CENTER,
                                        label,
                                        FontId::proportional(12.5),
                                        ink,
                                    );
                                    if resp.clicked() {
                                        action = Some((lesson.clone(), act.0, act.1));
                                    }
                                }
                            });
                        });
                    });
                });
            });
        action
    }

    fn courses_screen(&mut self, ui: &mut egui::Ui) {
        self.page(ui, "courses-scroll", 1500.0, |app, ui, w| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "Secuencias ordenadas por técnica y objetivo. La siguiente lección se recomienda al completar la anterior, \
                     sin bloqueo duro: la biblioteca libre sigue abierta y lo que completes suelto también cuenta aquí.",
                )
                .size(14.5)
                .color(MUTED),
            );
            ui.add_space(18.0);
            let cols = if w >= 1000.0 { 4 } else if w >= 640.0 { 2 } else { 1 };
            let card_w = (w - (cols - 1) as f32 * 12.0) / cols as f32;
            let mut open_id: Option<&'static str> = None;
            let mut continue_id: Option<&'static str> = None;
            let courses: Vec<(usize, logic::Course)> = logic::COURSES.iter().cloned().enumerate().collect();
            for row in courses.chunks(cols) {
                ui.horizontal(|ui| {
                    for (i, (idx, course)) in row.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(16.0);
                        }
                        let color = course_color(*idx);
                        let prog = logic::course_progress(course, &app.profile.completed_lessons, &app.profile.stars);
                        let duration = logic::course_duration_min(course, &app.lessons);
                        egui::Frame::none()
                            .fill(PANEL)
                            .stroke(Stroke::new(1.0_f32, LINE))
                            .rounding(18.0)
                            .inner_margin(0.0)
                            .shadow(egui::epaint::Shadow {
                                offset: Vec2::new(0.0, 8.0),
                                blur: 22.0,
                                spread: 0.0,
                                color: Color32::from_black_alpha(80),
                            })
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(card_w);
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(card_w, 96.0), Sense::click());
                                    let painter = ui.painter_at(rect);
                                    genre_art(
                                        &painter,
                                        Rect::from_min_max(
                                            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                                            Pos2::new(rect.right() - 1.0, rect.bottom()),
                                        ),
                                        color,
                                        course.id,
                                        *idx as f32,
                                    );
                                    draw_icon(
                                        &painter,
                                        Rect::from_min_size(Pos2::new(rect.left() + 18.0, rect.center().y - 20.0), Vec2::splat(40.0)),
                                        "course",
                                        alpha(TEXT, 230),
                                    );
                                    // Anillo de progreso sobre el arte.
                                    let ring_c = Pos2::new(rect.right() - 44.0, rect.center().y);
                                    painter.circle_filled(ring_c, 30.0, alpha(BG, 165));
                                    let anim = ui.ctx().animate_value_with_time(
                                        egui::Id::new(("course-ring", course.id)),
                                        prog.percent / 100.0,
                                        0.7,
                                    );
                                    draw_ring(&painter, ring_c, 25.0, anim, color, 6.0);
                                    painter.text(ring_c, Align2::CENTER_CENTER, format!("{:.0}%", prog.percent), FontId::proportional(14.0), TEXT);
                                    if resp.clicked() {
                                        open_id = Some(course.id);
                                    }
                                    egui::Frame::none().inner_margin(12.0).show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width(card_w - 24.0);
                                            ui.label(egui::RichText::new(course.title).size(16.5).strong().color(TEXT));
                                            ui.add_space(4.0);
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(card_w - 24.0, 36.0),
                                                egui::Layout::top_down(egui::Align::Min),
                                                |ui| {
                                                    ui.label(egui::RichText::new(course.goal).size(12.5).color(MUTED));
                                                },
                                            );
                                            ui.horizontal_wrapped(|ui| {
                                                tag(ui, course.level, color);
                                                tag(ui, &format!("{} lecciones", prog.total), MUTED);
                                                tag(ui, &format!("~{duration:.0} min"), MUTED);
                                                tag(ui, &format!("{} estrellas", prog.stars), ORANGE);
                                            });
                                            ui.add_space(12.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(format!("{}/{} completadas", prog.completed, prog.total))
                                                        .size(13.0)
                                                        .color(MUTED),
                                                );
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if let Some(next) = prog.next_lesson_id {
                                                        if let Some(l) = app.lessons.iter().find(|l| l.id == next) {
                                                            ui.label(
                                                                egui::RichText::new(format!("Siguiente: {}", l.title))
                                                                    .size(13.0)
                                                                    .color(color),
                                                            );
                                                        }
                                                    } else {
                                                        ui.label(egui::RichText::new("Curso completado").size(13.0).color(GREEN));
                                                    }
                                                });
                                            });
                                            ui.add_space(6.0);
                                            progress_bar(ui, prog.percent / 100.0, card_w - 24.0, color, 7.0);
                                            ui.add_space(14.0);
                                            ui.horizontal(|ui| {
                                                if primary_button(
                                                    ui,
                                                    if prog.completed == 0 { "Empezar" } else { "Continuar" },
                                                    ORANGE,
                                                    (card_w - 24.0) * 0.52,
                                                )
                                                .clicked()
                                                {
                                                    continue_id = Some(course.id);
                                                }
                                                if ghost_button(ui, "Secuencia", (card_w - 24.0) * 0.42).clicked() {
                                                    open_id = Some(course.id);
                                                }
                                            });
                                        });
                                    });
                                });
                            });
                    }
                });
                ui.add_space(16.0);
            }
            ui.add_space(8.0);
            if let Some(id) = open_id {
                app.selected_course = Some(id);
                app.profile.current_course = Some(id.to_string());
                app.save_profile();
                app.nav_to(Screen::CourseDetail);
            }
            if let Some(id) = continue_id {
                app.continue_course(id);
            }
        });
    }

    fn course_detail_screen(&mut self, ui: &mut egui::Ui) {
        let Some(course) = logic::COURSES.iter().find(|c| Some(c.id) == self.selected_course).cloned() else {
            self.screen = Screen::Courses;
            return;
        };
        let idx = logic::COURSES.iter().position(|c| c.id == course.id).unwrap_or(0);
        let color = course_color(idx);
        self.page(ui, "course-detail-scroll", 1180.0, |app, ui, w| {
            // Degradado a pantalla del color del curso (referencia):
            // oscuro arriba, tinte del curso abajo, fijo al hacer scroll.
            {
                let rect = ui.max_rect().expand2(Vec2::new(30.0, 30.0));
                let painter = ui.painter_at(rect);
                let strips = 24;
                for i in 0..strips {
                    let t = i as f32 / (strips - 1) as f32;
                    let y0 = rect.top() + rect.height() * i as f32 / strips as f32;
                    let y1 = rect.top() + rect.height() * (i + 1) as f32 / strips as f32 + 1.0;
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(rect.left(), y0),
                            Pos2::new(rect.right(), y1),
                        ),
                        0.0,
                        lerp_color(
                            lerp_color(BG, color, 0.10),
                            lerp_color(BG, color, 0.30),
                            t,
                        ),
                    );
                }
            }
            ui.add_space(6.0);
            if small_button(ui, "Todos los cursos", false).clicked() {
                app.nav_to(Screen::Courses);
            }
            ui.add_space(14.0);
            let prog = logic::course_progress(&course, &app.profile.completed_lessons, &app.profile.stars);
            // Cabecera del curso con arte.
            egui::Frame::none()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, LINE))
                .rounding(18.0)
                .inner_margin(0.0)
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 104.0), Sense::hover());
                        let painter = ui.painter_at(rect);
                        genre_art(
                            &painter,
                            Rect::from_min_max(
                                Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                                Pos2::new(rect.right() - 1.0, rect.bottom()),
                            ),
                            color,
                            course.id,
                            idx as f32,
                        );
                        draw_icon(
                            &painter,
                            Rect::from_min_size(Pos2::new(rect.left() + 22.0, rect.top() + 20.0), Vec2::splat(44.0)),
                            "course",
                            alpha(TEXT, 235),
                        );
                        painter.text(
                            Pos2::new(rect.left() + 22.0, rect.bottom() - 20.0),
                            Align2::LEFT_CENTER,
                            &course.title,
                            FontId::proportional(24.0),
                            TEXT,
                        );
                        let ring_c = Pos2::new(rect.right() - 52.0, rect.center().y);
                        painter.circle_filled(ring_c, 36.0, alpha(BG, 170));
                        draw_ring(&painter, ring_c, 30.0, prog.percent / 100.0, color, 7.0);
                        painter.text(ring_c, Align2::CENTER_CENTER, format!("{:.0}%", prog.percent), FontId::proportional(16.0), TEXT);
                        egui::Frame::none().inner_margin(18.0).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(w - 36.0);
                                ui.label(egui::RichText::new(course.goal).size(15.0).color(MUTED));
                                ui.add_space(10.0);
                                ui.horizontal_wrapped(|ui| {
                                    tag(ui, course.level, color);
                                    tag(ui, &format!("~{:.0} min estimados", logic::course_duration_min(&course, &app.lessons)), MUTED);
                                    tag(ui, &format!("{}/{} lecciones", prog.completed, prog.total), MUTED);
                                    tag(ui, &format!("{} estrellas", prog.stars), ORANGE);
                                });
                                ui.add_space(12.0);
                                progress_bar(ui, prog.percent / 100.0, w - 36.0, color, 8.0);
                            });
                        });
                    });
                });
            ui.add_space(20.0);
            section_title(ui, "Secuencia", Some("Sin bloqueo duro: puedes tocar cualquiera, pero la recomendada es la siguiente."));
            let mut start: Option<(Lesson, PlayMode)> = None;
            for (i, id) in course.lesson_ids.iter().enumerate() {
                let Some(lesson) = app.lessons.iter().find(|l| l.id == *id).cloned() else { continue };
                let done = app.profile.completed_lessons.iter().any(|c| c == id)
                    || app.profile.stars.get(*id).copied().unwrap_or(0) > 0;
                let is_next = prog.next_lesson_id == Some(id);
                let stars = app.profile.stars.get(*id).copied().unwrap_or(0);
                let lcolor = genre_color(lesson.genre);
                ui.horizontal(|ui| {
                    // Ruta en diagonal: los nodos alternan lado como en
                    // la referencia, sobre el degradado del curso.
                    let indent = if i % 2 == 1 { (w * 0.30).min(300.0) } else { 0.0 };
                    ui.add_space(indent);
                    let (node, _) = ui.allocate_exact_size(Vec2::new(76.0, 92.0), Sense::hover());
                    let painter = ui.painter_at(node.expand2(Vec2::new(0.0, 7.0)));
                    let total_nodes = course.lesson_ids.len().max(1) as f32;
                    let grad_t = i as f32 / total_nodes;
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(node.left() + 6.0, node.top() - 7.0),
                            Pos2::new(node.right() - 6.0, node.bottom() + 7.0),
                        ),
                        18.0,
                        alpha(lerp_color(color, PURPLE, grad_t), 17),
                    );
                    let offset = |idx: usize| if idx % 2 == 1 { 18.0 } else { -18.0 };
                    let cx = node.center().x + offset(i);
                    if i + 1 < course.lesson_ids.len() {
                        // Tramo curvo (segmentos) hasta el siguiente nodo.
                        let from = Pos2::new(cx, node.top() + 26.0);
                        let to = Pos2::new(
                            node.center().x + offset(i + 1),
                            node.bottom() + 14.0 + 26.0,
                        );
                        let mut prev = from;
                        for seg in 1..=10 {
                            let t = seg as f32 / 10.0;
                            let bend = (t * std::f32::consts::PI).sin() * 10.0;
                            let pt = Pos2::new(
                                from.x + (to.x - from.x) * t + bend * if to.x >= from.x { 1.0 } else { -1.0 },
                                from.y + (to.y - from.y) * t,
                            );
                            painter.line_segment(
                                [prev, pt],
                                Stroke::new(
                                    3.0_f32,
                                    if done { alpha(GREEN, 190) } else { alpha(color, 150) },
                                ),
                            );
                            prev = pt;
                        }
                    }
                    let c = Pos2::new(cx, node.top() + 26.0);
                    if is_next {
                        let pulse = 0.5 + 0.5 * (ui.ctx().input(|inp| inp.time) as f32 * 2.6).sin();
                        painter.circle_filled(c, 21.0 + pulse * 3.0, alpha(color, 55));
                        ui.ctx().request_repaint_after(Duration::from_millis(120));
                    }
                    painter.circle_filled(c, 18.0, if done { GREEN } else if is_next { color } else { PANEL2 });
                    painter.circle_stroke(c, 18.0, Stroke::new(1.5_f32, if done || is_next { alpha(TEXT, 90) } else { LINE }));
                    if done {
                        draw_icon(&painter, Rect::from_center_size(c, Vec2::splat(20.0)), "check", Color32::from_rgb(9, 13, 15));
                    } else {
                        painter.text(
                            c,
                            Align2::CENTER_CENTER,
                            format!("{}", i + 1),
                            FontId::proportional(16.0),
                            if is_next { Color32::from_rgb(9, 13, 15) } else { MUTED },
                        );
                    }
                    // Tarjeta de la lección con miniatura de arte.
                    let card_w = (w - indent - 84.0).min(720.0);
                    egui::Frame::none()
                        .fill(if is_next { PANEL2 } else { PANEL })
                        .stroke(Stroke::new(if is_next { 1.6_f32 } else { 1.0_f32 }, if is_next { color } else { LINE }))
                        .rounding(10.0)
                        .inner_margin(12.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.set_width(card_w - 24.0);
                                // Miniatura con el arte del género.
                                let (thumb, _) =
                                    ui.allocate_exact_size(Vec2::new(86.0, 76.0), Sense::hover());
                                genre_art(&ui.painter_at(thumb), thumb, lcolor, lesson.id, 0.0);
                                draw_stars(
                                    &ui.painter_at(thumb),
                                    Pos2::new(thumb.left() + 8.0, thumb.bottom() - 12.0),
                                    stars,
                                    13.0,
                                );
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.set_width((card_w - 380.0).max(220.0));
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(egui::RichText::new(lesson.title).size(16.0).strong().color(TEXT));
                                        tag(ui, lesson.mode.label(), accent());
                                        tag(ui, lesson.genre, lcolor);
                                        if done {
                                            tag(ui, "Completada", GREEN);
                                        } else if is_next {
                                            tag(ui, "Siguiente recomendada", ORANGE);
                                        }
                                    });
                                    ui.add_space(4.0);
                                    ui.label(egui::RichText::new(lesson.desc).size(13.5).color(MUTED));
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        difficulty_dots(ui, lesson.difficulty, lcolor);
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{:.0} BPM · {} · {} notas",
                                                lesson.bpm,
                                                duration_text(&lesson),
                                                lesson.events.len()
                                            ))
                                            .size(12.5)
                                            .color(MUTED),
                                        );
                                    });
                                });
                                ui.add_space((ui.available_width() - 252.0).max(0.0));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.vertical(|ui| {
                                        let (rect, _) = ui.allocate_exact_size(Vec2::new(62.0, 20.0), Sense::hover());
                                        draw_stars(&ui.painter_at(rect), Pos2::new(rect.left(), rect.center().y), stars, 18.0);
                                        ui.add_space(8.0);
                                        ui.horizontal(|ui| {
                                            if ghost_button(ui, "Práctica", 104.0).clicked() {
                                                start = Some((lesson.clone(), PlayMode::Practica));
                                            }
                                            if primary_button(ui, "Tocar", accent(), 112.0).clicked() {
                                                start = Some((lesson.clone(), PlayMode::Tocar));
                                            }
                                        });
                                    });
                                });
                            });
                        });
                });
                ui.add_space(12.0);
            }
            ui.add_space(10.0);
            if let Some((lesson, play_mode)) = start {
                let step = app.step_for(lesson.id);
                app.start_lesson(lesson, false, play_mode, step, None);
            }
        });
    }

    fn calendar_screen(&mut self, ui: &mut egui::Ui) {
        self.page(ui, "calendar-scroll", 1280.0, |app, ui, w| {
            let today = profile::today();
            let (year, month, today_dom) = logic::civil_from_days(today);
            let goal = app.profile.settings.daily_goal_min;
            let month_names = [
                "enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre",
                "octubre", "noviembre", "diciembre",
            ];
            ui.add_space(6.0);
            // Tarjetas resumen.
            let mins_today = logic::minutes_on(&app.profile.practice_secs, today);
            let week_days = logic::week_goal_days(&app.profile.practice_secs, today, goal);
            let cards: [(&str, String, String, Color32); 4] = [
                ("target", format!("{mins_today:.0} / {goal:.0} min"), "Objetivo de hoy".into(), accent()),
                ("flame", format!("{} días", logic::streak_from(&app.profile.practice_secs, today)), "Racha actual".into(), ORANGE),
                (
                    "calendar",
                    format!("{week_days} / 3 días"),
                    if week_days >= 3 { "Semana cumplida".into() } else { "Objetivo semanal".into() },
                    if week_days >= 3 { GREEN } else { PURPLE },
                ),
                (
                    "clock",
                    format!("{:.0} min", app.profile.total_practice_min()),
                    format!("Total en {} días activos", app.profile.active_days()),
                    TEAL,
                ),
            ];
            let cols = if w >= 760.0 { 4 } else { 2 };
            let card_w = (w - (cols - 1) as f32 * 14.0 - (2 * cols - 2) as f32 * 8.0) / cols as f32;
            for row in cards.chunks(cols) {
                ui.horizontal(|ui| {
                    for (i, (icon, value, label, color)) in row.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(14.0);
                        }
                        card_frame().show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(card_w - 36.0);
                                let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                                let painter = ui.painter_at(rect);
                                painter.rect_filled(rect, 10.0, alpha(*color, 32));
                                draw_icon(&painter, Rect::from_center_size(rect.center(), Vec2::splat(22.0)), icon, *color);
                                ui.add_space(8.0);
                                ui.label(egui::RichText::new(value).size(21.0).strong().color(TEXT));
                                ui.label(egui::RichText::new(label).size(13.0).color(MUTED));
                            });
                        });
                    }
                });
                ui.add_space(14.0);
            }
            ui.add_space(12.0);
            // Paneles de estadísticas con barras azules (referencia):
            // minutos por día (14 días) y reparto de estrellas.
            {
                let blue = BLUE;
                let panel_w = if w >= 760.0 { (w - 14.0) / 2.0 } else { w };
                let days: Vec<(i64, f32)> = (0..14)
                    .map(|i| {
                        let d = today - 13 + i;
                        (d, logic::minutes_on(&app.profile.practice_secs, d))
                    })
                    .collect();
                let max_min = days.iter().map(|(_, m)| *m).fold(goal, f32::max);
                let star_counts: Vec<(u8, usize)> = (0..=3u8)
                    .map(|st| {
                        (
                            st,
                            app.lessons
                                .iter()
                                .filter(|l| {
                                    app.profile.stars.get(l.id).copied().unwrap_or(0) == st
                                })
                                .count(),
                        )
                    })
                    .collect();
                let max_star = star_counts.iter().map(|(_, c)| *c).max().unwrap_or(1).max(1);
                let draw_panels = |ui: &mut egui::Ui| {
                    card_frame().show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(panel_w - 28.0);
                            ui.label(
                                egui::RichText::new("MINUTOS POR DÍA · 14 DÍAS")
                                    .size(12.5)
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.add_space(10.0);
                            let (rect, _) = ui.allocate_exact_size(
                                Vec2::new(panel_w - 28.0, 110.0),
                                Sense::hover(),
                            );
                            let painter = ui.painter_at(rect);
                            let bw = rect.width() / 14.0;
                            // Línea del objetivo diario.
                            let goal_y = rect.bottom() - (goal / max_min) * (rect.height() - 18.0);
                            painter.line_segment(
                                [
                                    Pos2::new(rect.left(), goal_y),
                                    Pos2::new(rect.right(), goal_y),
                                ],
                                Stroke::new(1.0_f32, alpha(ORANGE, 200)),
                            );
                            for (i, (day, mins)) in days.iter().enumerate() {
                                let h = (mins / max_min) * (rect.height() - 18.0);
                                let x = rect.left() + i as f32 * bw;
                                if h > 1.0 {
                                    painter.rect_filled(
                                        Rect::from_min_max(
                                            Pos2::new(x + bw * 0.18, rect.bottom() - h),
                                            Pos2::new(x + bw * 0.82, rect.bottom()),
                                        ),
                                        2.0,
                                        blue,
                                    );
                                } else {
                                    painter.rect_filled(
                                        Rect::from_min_max(
                                            Pos2::new(x + bw * 0.18, rect.bottom() - 3.0),
                                            Pos2::new(x + bw * 0.82, rect.bottom()),
                                        ),
                                        1.5,
                                        Color32::from_rgb(52, 52, 56),
                                    );
                                }
                                if *day == today {
                                    painter.text(
                                        Pos2::new(x + bw / 2.0, rect.top() + 6.0),
                                        Align2::CENTER_CENTER,
                                        "hoy",
                                        FontId::proportional(10.5),
                                        ORANGE,
                                    );
                                }
                            }
                        });
                    });
                    ui.add_space(14.0);
                    card_frame().show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(panel_w - 28.0);
                            ui.label(
                                egui::RichText::new("REPARTO DE ESTRELLAS")
                                    .size(12.5)
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.add_space(12.0);
                            for (st, count) in &star_counts {
                                ui.horizontal(|ui| {
                                    let (rect, _) =
                                        ui.allocate_exact_size(Vec2::new(64.0, 18.0), Sense::hover());
                                    draw_stars(
                                        &ui.painter_at(rect),
                                        Pos2::new(rect.left(), rect.center().y),
                                        *st,
                                        14.0,
                                    );
                                    progress_bar(
                                        ui,
                                        *count as f32 / max_star as f32,
                                        (panel_w - 170.0).max(90.0),
                                        blue,
                                        13.0,
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("{count}"))
                                            .size(13.5)
                                            .strong()
                                            .color(TEXT),
                                    );
                                });
                                ui.add_space(9.0);
                            }
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} lecciones completadas · {} XP · nivel {}",
                                    app.profile.lessons_completed,
                                    app.profile.xp,
                                    app.profile.level()
                                ))
                                .size(12.5)
                                .color(MUTED),
                            );
                        });
                    });
                };
                if w >= 760.0 {
                    ui.horizontal_top(|ui| draw_panels(ui));
                } else {
                    draw_panels(ui);
                }
            }
            ui.add_space(16.0);
            section_title(
                ui,
                &format!("{} {}", month_names[(month - 1) as usize], year),
                Some("Solo cuenta el tiempo tocando o practicando, no los menús."),
            );
            // Calendario.
            let first_day = logic::days_from_civil(year, month, 1);
            let first_weekday = (first_day + 3).rem_euclid(7) as u32;
            let dim = logic::days_in_month(year, month);
            let cell_w = (w - 6.0 * 8.0 - 12.0 * 8.0) / 7.0;
            let cell_h = 54.0;
            ui.horizontal(|ui| {
                for (i, d) in ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"].iter().enumerate() {
                    if i > 0 {
                        ui.add_space(8.0);
                    }
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(cell_w, 20.0), Sense::hover());
                    ui.painter_at(rect).text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        *d,
                        FontId::proportional(13.0),
                        MUTED,
                    );
                }
            });
            ui.add_space(6.0);
            // Filas del mes.
            let total_cells = first_weekday + dim;
            let rows = (total_cells + 6) / 7;
            for r in 0..rows {
                ui.horizontal(|ui| {
                    for c in 0..7u32 {
                        if c > 0 {
                            ui.add_space(8.0);
                        }
                        let cell_idx = r * 7 + c;
                        if cell_idx < first_weekday || cell_idx >= first_weekday + dim {
                            ui.allocate_exact_size(Vec2::new(cell_w, cell_h), Sense::hover());
                            continue;
                        }
                        let dom = cell_idx - first_weekday + 1;
                        let day = first_day + dom as i64 - 1;
                        let mins = logic::minutes_on(&app.profile.practice_secs, day);
                        let met = mins >= goal;
                        let is_today = dom == today_dom;
                        let future = day > today;
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(cell_w, cell_h), Sense::hover());
                        let painter = ui.painter_at(rect);
                        let fill = if met {
                            Color32::from_rgb(20, 52, 40)
                        } else if mins > 0.0 {
                            alpha(accent(), 26)
                        } else {
                            PANEL
                        };
                        painter.rect_filled(rect, 7.0, fill);
                        painter.rect_stroke(
                            rect,
                            7.0,
                            Stroke::new(
                                if is_today { 2.0_f32 } else { 1.0_f32 },
                                if is_today { accent() } else if met { alpha(GREEN, 130) } else { LINE },
                            ),
                        );
                        painter.text(
                            Pos2::new(rect.left() + 12.0, rect.top() + 16.0),
                            Align2::LEFT_CENTER,
                            format!("{dom}"),
                            FontId::proportional(16.0),
                            if future { alpha(MUTED, 120) } else { TEXT },
                        );
                        if is_today {
                            painter.text(
                                Pos2::new(rect.right() - 10.0, rect.top() + 16.0),
                                Align2::RIGHT_CENTER,
                                "hoy",
                                FontId::proportional(12.0),
                                accent(),
                            );
                        }
                        if mins > 0.0 {
                            // Mini barra de minutos frente al objetivo.
                            let bar = Rect::from_min_max(
                                Pos2::new(rect.left() + 12.0, rect.bottom() - 30.0),
                                Pos2::new(rect.right() - 12.0, rect.bottom() - 22.0),
                            );
                            painter.rect_filled(bar, 4.0, Color32::from_rgb(38, 46, 58));
                            let fw = bar.width() * (mins / goal).clamp(0.0, 1.0);
                            painter.rect_filled(
                                Rect::from_min_size(bar.min, Vec2::new(fw.max(8.0), 8.0)),
                                4.0,
                                if met { GREEN } else { accent() },
                            );
                            painter.text(
                                Pos2::new(rect.left() + 12.0, rect.bottom() - 11.0),
                                Align2::LEFT_CENTER,
                                format!("{mins:.0} min{}", if met { " · cumplido" } else { "" }),
                                FontId::proportional(12.0),
                                if met { GREEN } else { MUTED },
                            );
                            if met {
                                draw_icon(
                                    &painter,
                                    Rect::from_min_size(Pos2::new(rect.right() - 28.0, rect.top() + 30.0), Vec2::splat(18.0)),
                                    "check",
                                    GREEN,
                                );
                            }
                        }
                        resp.on_hover_text(if mins > 0.0 {
                            format!("Día {dom}: {mins:.0} min de práctica")
                        } else {
                            format!("Día {dom}: sin práctica")
                        });
                    }
                });
                ui.add_space(8.0);
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                tag(ui, "Verde: objetivo cumplido", GREEN);
                tag(ui, "Color: práctica sin llegar al objetivo", accent());
                tag(ui, "Borde: hoy", MUTED);
            });
            ui.add_space(22.0);
        });
    }

    fn achievements_screen(&mut self, ui: &mut egui::Ui) {
        self.page(ui, "achievements-scroll", 1080.0, |app, ui, w| {
            ui.add_space(6.0);
            let points = logic::consistency_points(
                app.profile.total_practice_min(),
                app.profile.lessons_completed,
                app.profile.active_days(),
            );
            let rank = logic::rank_index(points);
            // Banner de rango.
            egui::Frame::none()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, LINE))
                .rounding(18.0)
                .inner_margin(0.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_width(w);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(210.0, 150.0), Sense::hover());
                        let painter = ui.painter_at(rect);
                        genre_art(
                            &painter,
                            Rect::from_min_max(
                                Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                                Pos2::new(rect.right(), rect.bottom() - 1.0),
                            ),
                            ORANGE,
                            "rank-banner",
                            0.0,
                        );
                        draw_icon(
                            &painter,
                            Rect::from_center_size(rect.center(), Vec2::splat(76.0)),
                            "trophy",
                            alpha(TEXT, 235),
                        );
                        egui::Frame::none().inner_margin(20.0).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(w - 210.0 - 40.0);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}/{} trofeos desbloqueados",
                                        app.profile.achievements.len(),
                                        ACHIEVEMENTS.len()
                                    ))
                                    .size(13.0)
                                    .strong()
                                    .color(ORANGE),
                                );
                                ui.label(egui::RichText::new(logic::RANKS[rank].name).size(27.0).strong().color(TEXT));
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{points} puntos de constancia: cuentan la participación y la constancia, no la precisión."
                                    ))
                                    .size(14.0)
                                    .color(MUTED),
                                );
                                ui.add_space(12.0);
                                if let Some(next) = logic::RANKS.get(rank + 1) {
                                    let cur = logic::RANKS[rank].points_needed;
                                    let frac = (points - cur) as f32 / (next.points_needed - cur).max(1) as f32;
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new(format!("Siguiente: {}", next.name)).size(13.5).color(TEXT));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(
                                                egui::RichText::new(format!("{points} / {} pts", next.points_needed))
                                                    .size(12.5)
                                                    .color(MUTED),
                                            );
                                        });
                                    });
                                    ui.add_space(6.0);
                                    progress_bar(ui, frac, w - 250.0, ORANGE, 8.0);
                                    ui.add_space(8.0);
                                    ui.label(
                                        egui::RichText::new(format!("Desbloquea: {}", next.unlock))
                                            .size(13.0)
                                            .color(MUTED),
                                    );
                                } else {
                                    ui.label(egui::RichText::new("Rango máximo alcanzado.").color(GREEN));
                                }
                                // Escalera de rangos.
                                ui.add_space(12.0);
                                ui.horizontal_wrapped(|ui| {
                                    for (i, r) in logic::RANKS.iter().enumerate() {
                                        tag(
                                            ui,
                                            &format!("{} · {} pts", r.name, r.points_needed),
                                            if i <= rank { ORANGE } else { MUTED },
                                        );
                                    }
                                });
                            });
                        });
                    });
                });
            ui.add_space(20.0);
            let cols = if w >= 900.0 { 3 } else if w >= 600.0 { 2 } else { 1 };
            let card_w = (w - (cols - 1) as f32 * 14.0 - (2 * cols - 2) as f32 * 8.0) / cols as f32;
            for row in ACHIEVEMENTS.chunks(cols) {
                ui.horizontal(|ui| {
                    for (i, a) in row.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(14.0);
                        }
                        let got = app.profile.achievements.iter().any(|x| x == a.id);
                        egui::Frame::none()
                            .fill(if got { PANEL2 } else { PANEL })
                            .stroke(Stroke::new(1.0_f32, if got { alpha(ORANGE, 140) } else { LINE }))
                            .rounding(15.0)
                            .inner_margin(16.0)
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(card_w - 32.0);
                                    ui.horizontal(|ui| {
                                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                                        let painter = ui.painter_at(rect);
                                        painter.circle_filled(
                                            rect.center(),
                                            19.0,
                                            if got { alpha(ORANGE, 40) } else { Color32::from_rgb(38, 46, 58) },
                                        );
                                        draw_icon(
                                            &painter,
                                            Rect::from_center_size(rect.center(), Vec2::splat(24.0)),
                                            if got { "trophy" } else { "star" },
                                            if got { ORANGE } else { alpha(MUTED, 140) },
                                        );
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            tag(ui, if got { "Desbloqueado" } else { "Bloqueado" }, if got { GREEN } else { MUTED });
                                        });
                                    });
                                    ui.add_space(10.0);
                                    ui.label(
                                        egui::RichText::new(a.title)
                                            .size(16.5)
                                            .strong()
                                            .color(if got { TEXT } else { MUTED }),
                                    );
                                    ui.label(egui::RichText::new(a.desc).size(13.5).color(MUTED));
                                });
                            });
                    }
                });
                ui.add_space(14.0);
            }
            ui.add_space(22.0);
        });
    }
}


// ---------- resultados y revisión ----------

impl RitmiaApp {
    fn results_screen(&mut self, ui: &mut egui::Ui) {
        if self.results.is_none() {
            self.screen = Screen::Home;
            return;
        }
        self.page(ui, "results-scroll", 980.0, |app, ui, w| {
            let r = app.results.as_ref().unwrap();
            let title = r.title.clone();
            let mode = r.mode;
            let lesson_id = r.lesson_id.clone();
            let play_mode = r.play_mode;
            let step = r.step;
            let (score, precision, stars, xp) = (r.score, r.precision, r.stars, r.xp_gained);
            let completed_run = r.completed_run;
            let mut rows = vec![
                ("Perfectas", r.perfect, GREEN),
                ("Adelantadas", r.early, ORANGE),
                ("Tardes", r.late, PURPLE),
                ("Fallos (se pasaron)", r.miss, RED),
                ("Notas equivocadas", r.wrong, RED),
            ];
            if r.hold_failures > 0 {
                rows.push(("Sueltas antes de tiempo", r.hold_failures, ORANGE));
            }
            let max_combo = r.max_combo;
            let advice = r.advice.clone();
            let new_ach = r.new_achievements.clone();
            let unlock = r.unlock_msg.clone();
            let review = r.review.clone();
            let badges = result_badges(precision, r.perfect, r.judged, r.max_combo, r.streak);
            let bar_prec = bar_precisions(&review);
            let reward = r.reward.clone();
            let results_age = app.results_at.elapsed().as_secs_f32();
            let (grade, grade_color) = grade_of(precision);
            // Compás a practicar: el inconsistente o el de más fallos.
            let practice_bar = logic::inconsistent_bars(&review).first().copied().unwrap_or_else(|| {
                let mut by_bar: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
                for n in review.iter().filter(|n| n.judgement == Judgement::Miss) {
                    *by_bar.entry(n.bar).or_insert(0) += 1;
                }
                by_bar.into_iter().max_by_key(|(_, c)| *c).map(|(b, _)| b).unwrap_or(0)
            });
            // Siguiente lección del mismo modo.
            let same_mode: Vec<&Lesson> = app.lessons.iter().filter(|l| l.mode == mode).collect();
            let pos = same_mode.iter().position(|l| l.id == lesson_id);
            let next_lesson: Option<Lesson> = pos
                .and_then(|i| same_mode.get(i + 1))
                .map(|l| (*l).clone())
                .or_else(|| app.recommended_lesson().map(|(l, _)| l));

            let mut action: Option<&str> = None;
            // Celebración sobre negro con cuadraditos tenues: estrellas
            // grandes en secuencia, línea amarilla, puntuación contando
            // e insignias hexagonales (flujo de la referencia, arte propio).
            {
                let rect = ui.max_rect().expand2(Vec2::new(30.0, 30.0));
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 0.0, BG);
                square_pattern(&painter, rect, 11);
            }
            ui.add_space(26.0);
            ui.vertical_centered(|ui| {
                let age = results_age;
                if age < 2.8 {
                    ui.ctx().request_repaint();
                }
                // Estrellas: centro mayor y levantada, doradas en secuencia.
                let (srect, _) = ui.allocate_exact_size(Vec2::new(300.0, 118.0), Sense::hover());
                let painter = ui.painter_at(srect.expand(14.0));
                for i in 0..3u8 {
                    let cx = srect.left() + 52.0 + i as f32 * 98.0;
                    let cy = srect.center().y - if i == 1 { 16.0 } else { 0.0 };
                    let base_r = if i == 1 { 52.0 } else { 42.0 };
                    let lit_at = 0.25 + i as f32 * 0.38;
                    let t = ((age - lit_at) / 0.35).clamp(0.0, 1.0);
                    draw_star(&painter, Pos2::new(cx, cy), base_r, alpha(TEXT, 95));
                    if i < stars && t > 0.0 {
                        let pop = 1.0 + 0.5 * (1.0 - t).powi(2);
                        painter.circle_filled(
                            Pos2::new(cx, cy),
                            base_r * pop + 10.0,
                            alpha(GOLD, (24.0 * t) as u8),
                        );
                        draw_star(
                            &painter,
                            Pos2::new(cx, cy),
                            base_r * pop,
                            alpha(GOLD, (255.0 * t) as u8),
                        );
                    }
                }
                // Línea amarilla de precisión bajo las estrellas.
                let (lrect, _) = ui.allocate_exact_size(Vec2::new(190.0, 10.0), Sense::hover());
                let painter = ui.painter_at(lrect);
                painter.rect_filled(lrect, 3.0, Color32::from_rgb(52, 52, 56));
                let fw = lrect.width() * (precision / 100.0) * ease_out(age / 1.1);
                if fw > 3.0 {
                    painter.rect_filled(
                        Rect::from_min_size(lrect.min, Vec2::new(fw, lrect.height())),
                        3.0,
                        GOLD,
                    );
                }
                ui.add_space(8.0);
                let shown_score = (score as f32 * ease_out(age / 1.15)).round() as u32;
                ui.label(
                    egui::RichText::new(format!("{shown_score}"))
                        .size(54.0)
                        .strong()
                        .italics()
                        .color(TEXT),
                );
                // Insignias ganadas, hexagonales pequeñas bajo la puntuación.
                let earned: Vec<&ResultBadge> = badges.iter().filter(|b| b.earned).collect();
                if !earned.is_empty() {
                    ui.add_space(6.0);
                    let (hrect, _) = ui.allocate_exact_size(
                        Vec2::new(earned.len() as f32 * 52.0, 46.0),
                        Sense::hover(),
                    );
                    let painter = ui.painter_at(hrect.expand(6.0));
                    for (i, badge) in earned.iter().enumerate() {
                        let c = Pos2::new(hrect.left() + 26.0 + i as f32 * 52.0, hrect.center().y);
                        let pop = ease_out((age - 0.9 - i as f32 * 0.18) / 0.45);
                        draw_hexagon(
                            &painter,
                            c,
                            21.0 * (0.5 + 0.5 * pop),
                            alpha(badge.color, 70),
                            Stroke::new(2.0_f32, badge.color),
                        );
                        draw_icon(
                            &painter,
                            Rect::from_center_size(c, Vec2::splat(20.0)),
                            badge.icon,
                            badge.color,
                        );
                    }
                }
                ui.add_space(14.0);
                ui.label(egui::RichText::new("¡LECCIÓN TERMINADA!").size(13.0).strong().color(TEAL));
                ui.label(egui::RichText::new(&title).size(24.0).strong().color(TEXT));
                ui.label(
                    egui::RichText::new(if app.songs.library.get(&lesson_id).is_some() {
                        format!("Mis canciones · Modo {} · {}", mode.label(), play_mode.label())
                    } else {
                        format!("Modo {} · {}", play_mode.label(), logic::STEP_NAMES[(step - 1) as usize])
                    })
                        .size(13.0)
                        .color(MUTED),
                );
            });
            ui.add_space(20.0);

            let two_cols = w >= 760.0;
            let left_w = if two_cols { 380.0 } else { w };
            let right_w = if two_cols { w - left_w - 32.0 } else { w };
            let left = |app: &mut Self, ui: &mut egui::Ui| {
                let age = app.results_at.elapsed().as_secs_f32();
                if age < 2.8 {
                    ui.ctx().request_repaint();
                }
                card_frame().show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.set_width(left_w - 28.0);
                        ui.add_space(10.0);
                        // Barra de precisión animada + nota.
                        let anim = ease_out(age / 1.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(grade)
                                    .size(22.0)
                                    .strong()
                                    .color(grade_color),
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:.0}% precisión",
                                    precision * anim
                                ))
                                .size(14.5)
                                .color(MUTED),
                            );
                        });
                        ui.add_space(6.0);
                        progress_bar(
                            ui,
                            precision / 100.0 * anim,
                            left_w - 64.0,
                            grade_color,
                            12.0,
                        );
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            tag(ui, &format!("+{xp} XP"), ORANGE);
                            tag(ui, &format!("Combo máx. x{max_combo}"), PURPLE);
                            if completed_run {
                                tag(ui, "Completada", GREEN);
                            }
                        });
                        ui.add_space(16.0);
                        if bar_prec.len() > 1 {
                            ui.add_space(14.0);
                            ui.label(
                                egui::RichText::new("Precisión por compás")
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.add_space(8.0);
                            for (bar, prec, notes) in bar_prec.iter().take(12) {
                                ui.horizontal(|ui| {
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(86.0, 20.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new(format!("Compás {}", bar + 1))
                                                    .size(13.0)
                                                    .color(MUTED),
                                            );
                                        },
                                    );
                                    let c = if *prec >= 90.0 {
                                        GREEN
                                    } else if *prec >= 70.0 {
                                        accent()
                                    } else if *prec >= 45.0 {
                                        ORANGE
                                    } else {
                                        RED
                                    };
                                    progress_bar(
                                        ui,
                                        prec / 100.0 * ease_out(age / 0.9),
                                        (left_w - 200.0).max(80.0),
                                        c,
                                        9.0,
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("{prec:.0}% · {notes}"))
                                            .size(12.5)
                                            .color(c),
                                    );
                                });
                                ui.add_space(5.0);
                            }
                        }

                    });
                });
            };
            let right = |ui: &mut egui::Ui| {
                card_frame().show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(right_w - 36.0);
                        ui.label(egui::RichText::new("DESGLOSE").size(13.5).strong().color(TEXT));
                        ui.add_space(12.0);
                        let max_count = rows.iter().map(|(_, c, _)| *c).max().unwrap_or(1).max(1);
                        for (label, value, color) in rows {
                            ui.horizontal(|ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(150.0, 20.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(label.to_uppercase())
                                                .size(11.5)
                                                .strong()
                                                .color(color),
                                        );
                                    },
                                );
                                progress_bar(
                                    ui,
                                    value as f32 / max_count as f32 * ease_out(results_age / 0.9),
                                    (right_w - 270.0).max(90.0),
                                    color,
                                    4.0,
                                );
                                ui.label(egui::RichText::new(value.to_string()).size(15.0).strong().color(color));
                            });
                            ui.add_space(9.0);
                        }
                        ui.add_space(8.0);
                        egui::Frame::none()
                            .fill(alpha(accent(), 22))
                            .stroke(Stroke::new(1.0_f32, alpha(accent(), 90)))
                            .rounding(12.0)
                            .inner_margin(14.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                                    draw_icon(&ui.painter_at(rect), rect, "bolt", accent());
                                    ui.label(egui::RichText::new("Qué mejorar").size(15.5).strong().color(TEXT));
                                });
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new(&advice).size(14.0).color(MUTED));
                            });
                        if !new_ach.is_empty() {
                            ui.add_space(12.0);
                            ui.horizontal_wrapped(|ui| {
                                let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                                draw_icon(&ui.painter_at(rect), rect, "trophy", ORANGE);
                                ui.label(
                                    egui::RichText::new(format!("Trofeos nuevos: {}", new_ach.join(", ")))
                                        .size(14.5)
                                        .strong()
                                        .color(ORANGE),
                                );
                            });
                        }
                        if let Some(u) = &unlock {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new(u).size(14.5).strong().color(GREEN));
                        }
                    });
                });
            };
            if two_cols {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(left_w);
                        left(app, ui);
                    });
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.set_width(right_w);
                        right(ui);
                    });
                });
            } else {
                left(app, ui);
                ui.add_space(14.0);
                right(ui);
            }

            // Insignias propias según métricas reales de la partida.
            ui.add_space(18.0);
            card_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - 36.0);
                    ui.label(
                        egui::RichText::new("Insignias de esta actuación")
                            .size(16.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.add_space(12.0);
                    let badge_w = ((w - 36.0) / 4.0).max(120.0);
                    ui.horizontal(|ui| {
                        for badge in &badges {
                          ui.allocate_ui_with_layout(
                            Vec2::new(badge_w - 8.0, 148.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(62.0), Sense::hover());
                                let painter = ui.painter_at(rect.expand(6.0));
                                let pop = ease_out((results_age - 0.8) / 0.6);
                                let r = 28.0 * (0.7 + 0.3 * pop);
                                draw_hexagon(
                                    &painter,
                                    rect.center(),
                                    r,
                                    if badge.earned {
                                        alpha(badge.color, 52)
                                    } else {
                                        Color32::from_rgb(34, 41, 52)
                                    },
                                    Stroke::new(
                                        2.0_f32,
                                        if badge.earned {
                                            badge.color
                                        } else {
                                            alpha(MUTED, 110)
                                        },
                                    ),
                                );
                                draw_icon(
                                    &painter,
                                    Rect::from_center_size(rect.center(), Vec2::splat(34.0)),
                                    badge.icon,
                                    if badge.earned {
                                        badge.color
                                    } else {
                                        alpha(MUTED, 150)
                                    },
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(badge.name)
                                        .size(15.0)
                                        .strong()
                                        .color(if badge.earned { TEXT } else { MUTED }),
                                );
                                ui.label(
                                    egui::RichText::new(&badge.desc)
                                        .size(12.0)
                                        .color(MUTED),
                                );
                                ui.add_space(6.0);
                                progress_bar(
                                    ui,
                                    badge.progress * ease_out(results_age / 1.0),
                                    (badge_w - 36.0).max(70.0),
                                    badge.color,
                                    7.0,
                                );
                            },
                          );
                        }
                    });
                });
            });

            ui.add_space(20.0);
            ui.horizontal_wrapped(|ui| {
                if primary_button(ui, "Repetir lección", BLUE, 200.0).clicked() {
                    action = Some("repeat");
                }
                if ghost_button(ui, &format!("Practicar compás {}", practice_bar + 1), 210.0).clicked() {
                    action = Some("practice-section");
                }
                if completed_run && step < 4 && stars > 0 {
                    // Primero el siguiente paso de esta lección; saltar a
                    // otra lección se salta el aprendizaje progresivo.
                    if primary_button(
                        ui,
                        &format!("Siguiente: {}", logic::STEP_NAMES[step as usize]),
                        ORANGE,
                        250.0,
                    )
                    .clicked()
                    {
                        action = Some("next-step");
                    }
                } else if let Some(next) = &next_lesson {
                    if primary_button(ui, &format!("Siguiente: {}", truncate(&next.title, 22)), ORANGE, 250.0).clicked() {
                        action = Some("next");
                    }
                }
                if ghost_button(ui, "Revisar nota a nota", 210.0).clicked() {
                    action = Some("review");
                }
                if ghost_button(ui, "Más lecciones", 160.0).clicked() {
                    action = Some("lessons");
                }
                if ghost_button(ui, "Inicio", 110.0).clicked() {
                    action = Some("home");
                }
            });
            ui.add_space(22.0);

            // ¿Era una canción de «Mis canciones»? Su id vive en la
            // biblioteca de canciones, no en el catálogo de lecciones.
            let is_song = app.songs.library.get(&lesson_id).is_some();
            match action {
                Some("repeat") => {
                    if is_song {
                        app.start_song(&lesson_id, play_mode, false);
                    } else if let Some(lesson) =
                        app.lessons.iter().find(|l| l.id == lesson_id).cloned()
                    {
                        app.start_lesson(lesson, false, play_mode, step, None);
                    }
                }
                Some("practice-section") => {
                    if is_song {
                        app.start_song_loop(
                            &lesson_id,
                            PlayMode::Practica,
                            false,
                            Some(LoopRange::new(practice_bar, practice_bar + 1)),
                        );
                    } else if let Some(lesson) =
                        app.lessons.iter().find(|l| l.id == lesson_id).cloned()
                    {
                        app.start_lesson(
                            lesson,
                            false,
                            PlayMode::Practica,
                            step,
                            Some(LoopRange::new(practice_bar, practice_bar + 1)),
                        );
                    }
                }
                Some("next-step") => {
                    if let Some(lesson) =
                        app.lessons.iter().find(|l| l.id == lesson_id).cloned()
                    {
                        app.start_lesson(lesson, false, PlayMode::Tocar, step + 1, None);
                    }
                }
                Some("next") => {
                    if let Some(lesson) = next_lesson {
                        let step = app.step_for(lesson.id);
                        app.start_lesson(lesson, false, PlayMode::Tocar, step, None);
                    }
                }
                Some("review") => app.go(Screen::Review),
                Some("lessons") => {
                    if is_song {
                        app.nav_to(Screen::Songs);
                    } else {
                        app.open_library(Some(mode), None);
                    }
                }
                Some("home") => app.nav_to(Screen::Home),
                _ => {}
            }
            // Recompensa breve (trofeo/protección/racha): icono grande,
            // se cierra con el botón o sola a los pocos segundos.
            if let Some((icon, title, text)) = &reward {
                if !app.reward_dismissed {
                    if results_age > 9.0 {
                        app.reward_dismissed = true;
                    } else {
                        ui.ctx().request_repaint();
                        let screen = ui.ctx().screen_rect();
                        let painter = ui.ctx().layer_painter(egui::LayerId::new(
                            egui::Order::Middle,
                            egui::Id::new("reward-overlay"),
                        ));
                        painter.rect_filled(screen, 0.0, BG);
                        square_pattern(&painter, screen, 5);
                        let card_w = 460.0f32.min(screen.width() - 40.0);
                        let mut dismiss = false;
                        egui::Area::new(egui::Id::new("reward-card"))
                            .order(egui::Order::Foreground)
                            .fixed_pos(Pos2::new(
                                screen.center().x - card_w / 2.0,
                                screen.center().y - 190.0,
                            ))
                            .show(ui.ctx(), |ui| {
                                egui::Frame::none()
                                    .inner_margin(30.0)
                                    .show(ui, |ui| {
                                        ui.vertical_centered(|ui| {
                                            ui.set_width(card_w - 60.0);
                                            let (rect, _) = ui.allocate_exact_size(
                                                Vec2::splat(150.0),
                                                Sense::hover(),
                                            );
                                            let painter = ui.painter_at(rect.expand(12.0));
                                            let pop = ease_out(results_age / 0.55);
                                            painter.circle_filled(
                                                rect.center(),
                                                72.0 * pop,
                                                alpha(TEAL, 55),
                                            );
                                            draw_icon(
                                                &painter,
                                                Rect::from_center_size(
                                                    rect.center(),
                                                    Vec2::splat(96.0 * (0.6 + 0.4 * pop)),
                                                ),
                                                icon,
                                                TEAL,
                                            );
                                            ui.add_space(20.0);
                                            ui.label(
                                                egui::RichText::new(title.to_uppercase())
                                                    .size(17.0)
                                                    .strong()
                                                    .italics()
                                                    .color(TEAL),
                                            );
                                            ui.add_space(8.0);
                                            ui.label(
                                                egui::RichText::new(text)
                                                    .size(15.0)
                                                    .color(MUTED),
                                            );
                                            ui.add_space(20.0);
                                            if primary_button(
                                                ui,
                                                "Ver resultados",
                                                BLUE,
                                                210.0,
                                            )
                                            .clicked()
                                            {
                                                dismiss = true;
                                            }
                                        });
                                    });
                            });
                        if dismiss {
                            app.reward_dismissed = true;
                        }
                    }
                }
            }
        });
    }

    fn review_screen(&mut self, ui: &mut egui::Ui) {
        if self.results.is_none() {
            self.screen = Screen::Home;
            return;
        }
        self.page(ui, "review-scroll", 980.0, |app, ui, w| {
            let r = app.results.as_ref().unwrap();
            let title = r.title.clone();
            let mode = r.mode;
            let lesson_id = r.lesson_id.clone();
            let step = r.step;
            let review = r.review.clone();
            let inconsistent = logic::inconsistent_bars(&review);
            let mut practice_bar: Option<u32> = None;
            let mut back = false;
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if small_button(ui, "Resultados", false).clicked() {
                    back = true;
                }
                ui.label(egui::RichText::new(format!("Revisión · {title}")).size(24.0).strong().color(TEXT));
            });
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "Cada nota con su desviación en milisegundos: a la izquierda adelantada (naranja), \
                     en el centro perfecta (verde), a la derecha tarde (morada). Los compases inconsistentes van marcados.",
                )
                .size(14.0)
                .color(MUTED),
            );
            ui.add_space(16.0);
            if review.is_empty() {
                card_frame().show(ui, |ui| {
                    ui.label(egui::RichText::new("Sin notas registradas en esta actuación.").color(MUTED));
                });
            }
            let mut bars: Vec<u32> = review.iter().map(|n| n.bar).collect();
            bars.sort_unstable();
            bars.dedup();
            for bar in bars {
                let bad = inconsistent.contains(&bar);
                let notes: Vec<&ReviewNote> = review.iter().filter(|n| n.bar == bar).collect();
                let good = notes.iter().filter(|n| n.judgement == Judgement::Perfect).count();
                egui::Frame::none()
                    .fill(if bad { Color32::from_rgb(46, 32, 34) } else { PANEL })
                    .stroke(Stroke::new(1.0_f32, if bad { alpha(RED, 130) } else { LINE }))
                    .rounding(15.0)
                    .inner_margin(16.0)
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(w - 32.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("Compás {}", bar + 1))
                                        .size(18.0)
                                        .strong()
                                        .color(if bad { RED } else { TEXT }),
                                );
                                if bad {
                                    tag(ui, "inconsistente", RED);
                                }
                                ui.label(
                                    egui::RichText::new(format!("{good}/{} perfectas", notes.len()))
                                        .size(13.0)
                                        .color(MUTED),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if small_button(ui, "Practicar esta sección", bad).clicked() {
                                        practice_bar = Some(bar);
                                    }
                                });
                            });
                            ui.add_space(10.0);
                            for n in &notes {
                                let (label, color) = match n.judgement {
                                    Judgement::Perfect => ("Perfecta", GREEN),
                                    Judgement::Early => ("Adelantada", ORANGE),
                                    Judgement::Late => ("Tarde", PURPLE),
                                    Judgement::Miss => ("Fallo", RED),
                                };
                                let target_name = match mode {
                                    Mode::Keys => lessons::note_name(n.target),
                                    Mode::Pads => format!("Pad {} ({})", n.target + 1, lessons::pad_sound_name(n.target)),
                                };
                                ui.horizontal(|ui| {
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(86.0, 22.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.label(egui::RichText::new(format!("Pulso {:.2}", n.beat)).size(13.0).color(MUTED));
                                        },
                                    );
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(130.0, 22.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.label(egui::RichText::new(&target_name).size(14.0).strong().color(TEXT));
                                        },
                                    );
                                    // Medidor de desviación -140..+140 ms.
                                    let meter_w = (w - 560.0).clamp(150.0, 320.0);
                                    let (rect, _) = ui.allocate_exact_size(Vec2::new(meter_w, 22.0), Sense::hover());
                                    let painter = ui.painter_at(rect);
                                    let cy = rect.center().y;
                                    painter.line_segment(
                                        [Pos2::new(rect.left(), cy), Pos2::new(rect.right(), cy)],
                                        Stroke::new(3.0_f32, Color32::from_rgb(38, 46, 58)),
                                    );
                                    // Zona perfecta ±50 ms.
                                    let zone = meter_w * (100.0 / 280.0);
                                    painter.line_segment(
                                        [
                                            Pos2::new(rect.center().x - zone / 2.0, cy),
                                            Pos2::new(rect.center().x + zone / 2.0, cy),
                                        ],
                                        Stroke::new(5.0_f32, alpha(GREEN, 110)),
                                    );
                                    painter.line_segment(
                                        [Pos2::new(rect.center().x, cy - 7.0), Pos2::new(rect.center().x, cy + 7.0)],
                                        Stroke::new(1.6_f32, MUTED),
                                    );
                                    match n.delta_ms {
                                        Some(d) => {
                                            let x = rect.center().x + (d.clamp(-140.0, 140.0) / 140.0) * (meter_w / 2.0);
                                            painter.circle_filled(Pos2::new(x, cy), 6.0, color);
                                            painter.circle_stroke(Pos2::new(x, cy), 6.0, Stroke::new(1.4_f32, BG));
                                        }
                                        None => {
                                            draw_icon(
                                                &painter,
                                                Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
                                                "x",
                                                RED,
                                            );
                                        }
                                    }
                                    ui.label(egui::RichText::new(label).size(13.5).strong().color(color));
                                    ui.label(
                                        egui::RichText::new(match n.delta_ms {
                                            Some(d) => format!("{d:+.0} ms"),
                                            None => "no tocada".into(),
                                        })
                                        .size(13.0)
                                        .color(MUTED),
                                    );
                                });
                                ui.add_space(5.0);
                            }
                        });
                    });
                ui.add_space(12.0);
            }
            ui.add_space(10.0);
            if back {
                app.go(Screen::Results);
            }
            if let Some(bar) = practice_bar {
                if app.songs.library.get(&lesson_id).is_some() {
                    app.start_song_loop(
                        &lesson_id,
                        PlayMode::Practica,
                        false,
                        Some(LoopRange::new(bar, bar + 1)),
                    );
                } else if let Some(lesson) = app.lessons.iter().find(|l| l.id == lesson_id).cloned() {
                    app.start_lesson(lesson, false, PlayMode::Practica, step, Some(LoopRange::new(bar, bar + 1)));
                }
            }
        });
    }
}

// ---------- ajustes + modal de instrumento ----------

impl RitmiaApp {
    fn settings_screen(&mut self, ui: &mut egui::Ui) {
        self.page(ui, "settings-scroll", 980.0, |app, ui, w| {
            ui.add_space(6.0);
            if let Some(msg) = &app.status_msg {
                egui::Frame::none()
                    .fill(alpha(accent(), 24))
                    .stroke(Stroke::new(1.0_f32, alpha(accent(), 100)))
                    .rounding(12.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.set_width(w - 24.0);
                        ui.label(egui::RichText::new(msg).size(14.0).color(TEXT));
                    });
                ui.add_space(14.0);
            }

            // --- Instrumento MIDI ---
            card_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - 36.0);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(rect, 10.0, alpha(accent(), 30));
                        draw_icon(&painter, Rect::from_center_size(rect.center(), Vec2::splat(24.0)), "instrument", accent());
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new("Instrumento MIDI").size(19.0).strong().color(TEXT));
                            ui.label(egui::RichText::new(friendly_midi_status(&app.midi)).size(13.5).color(MUTED));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if primary_button(ui, "Conectar instrumento", accent(), 230.0).clicked() {
                                app.show_instrument = true;
                            }
                        });
                    });
                    ui.add_space(12.0);
                    app.device_list(ui, w - 36.0);
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(
                            "Keys usa la nota MIDI directa. Para Pads, la asignación se detecta sola \
                             al conectar y se guarda por dispositivo; la asignación de abajo es el ajuste fino. \
                             Sin instrumento puedes tocar con el teclado del ordenador y el ratón.",
                        )
                        .size(13.0)
                        .color(MUTED),
                    );
                    if let Some(name) = app.midi.connected.clone() {
                        ui.add_space(12.0);
                        let det = device::detect(&name);
                        let assignment = app.current_assignment();
                        egui::Frame::none()
                            .fill(alpha(accent(), 18))
                            .stroke(Stroke::new(1.0_f32, alpha(accent(), 90)))
                            .rounding(12.0)
                            .inner_margin(12.0)
                            .show(ui, |ui| {
                                ui.set_width(w - 60.0);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Detectado: {} · {}",
                                        assignment
                                            .as_ref()
                                            .map(|a| a.model.clone())
                                            .unwrap_or_else(|| det.model.clone()),
                                        det.kind.label()
                                    ))
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT),
                                );
                                ui.label(
                                    egui::RichText::new(match &assignment {
                                        Some(a) => format!(
                                            "{} · {} pads asignados{} · desfase {:.0} ms",
                                            a.layout,
                                            a.assigned_pads(),
                                            a.key_count()
                                                .map(|n| format!(" · {n} teclas"))
                                                .unwrap_or_default(),
                                            app.profile.settings.offset_for_device(Some(&name))
                                        ),
                                        None => "Sin reconocer: el asistente guiado lo asigna en 4 toques.".into(),
                                    })
                                    .size(13.0)
                                    .color(MUTED),
                                );
                                ui.add_space(10.0);
                                ui.horizontal_wrapped(|ui| {
                                    if primary_button(ui, "Configuración guiada", accent(), 220.0).clicked() {
                                        app.open_device_setup(&name);
                                    }
                                    if ghost_button(ui, "Calibrar latencia", 200.0).clicked() {
                                        app.start_calibration(Some(name.clone()));
                                    }
                                });
                            });
                    }
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        let mut show_pos = app.profile.settings.show_position_screen;
                        if ui.checkbox(&mut show_pos, "«Escucha y posición» antes de cada lección").changed() {
                            app.profile.settings.show_position_screen = show_pos;
                            app.save_profile();
                        }
                        let mut flip = app.profile.settings.pad_flip;
                        if ui.checkbox(&mut flip, "Distribución de pads en espejo").changed() {
                            app.profile.settings.pad_flip = flip;
                            app.save_profile();
                        }
                    });
                });
            });
            ui.add_space(16.0);

            // --- Audio y calibración ---
            card_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - 36.0);
                    ui.label(egui::RichText::new("Audio y calibración").size(19.0).strong().color(TEXT));
                    ui.label(egui::RichText::new(friendly_audio_status(&app.audio.status)).size(13.5).color(MUTED));
                    ui.add_space(12.0);
                    let mut changed = false;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Volumen").size(14.0).color(TEXT));
                        if ui
                            .add(egui::Slider::new(&mut app.profile.settings.volume, 0.0..=1.0).show_value(false))
                            .changed()
                        {
                            app.audio.set_volume(app.profile.settings.volume);
                            changed = true;
                        }
                        if ui.checkbox(&mut app.profile.settings.muted, "Silencio").changed() {
                            app.audio.set_muted(app.profile.settings.muted);
                            changed = true;
                        }
                        if small_button(ui, "Probar sonido", false).clicked() {
                            app.audio.piano(60, 110);
                            app.audio.drum(12, 120);
                        }
                    });
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Metrónomo").size(14.0).color(TEXT));
                        if chip(ui, if app.profile.settings.metronome { "Activado" } else { "Desactivado" }, app.profile.settings.metronome, accent())
                            .clicked()
                        {
                            app.profile.settings.metronome = !app.profile.settings.metronome;
                            changed = true;
                        }
                        ui.label(egui::RichText::new("audible y visual, con subdivisiones").size(13.0).color(MUTED));
                    });
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Música de fondo").size(14.0).color(TEXT));
                        if chip(
                            ui,
                            if app.profile.settings.music_enabled { "Activada" } else { "Apagada" },
                            app.profile.settings.music_enabled,
                            accent(),
                        )
                        .clicked()
                        {
                            app.profile.settings.music_enabled =
                                !app.profile.settings.music_enabled;
                            app.apply_music_volume();
                            changed = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut app.profile.settings.music_volume,
                                    0.0..=1.0,
                                )
                                .show_value(false),
                            )
                            .changed()
                        {
                            app.apply_music_volume();
                            changed = true;
                        }
                        ui.label(
                            egui::RichText::new("base por género: batería, bajo y acordes con la lección")
                                .size(13.0)
                                .color(MUTED),
                        );
                    });
                    ui.add_space(10.0);
                    // Latencia mínima + calibración (sin prometer «0 delay»:
                    // USB, audio y pantalla siempre suman algo; se mide y
                    // se corrige con el offset de cada fuente).
                    ui.label(
                        egui::RichText::new("Latencia mínima + calibración")
                            .size(15.5)
                            .strong()
                            .color(TEXT),
                    );
                    ui.label(
                        egui::RichText::new(match app.audio.buffer_ms() {
                            Some(ms) => format!(
                                "Buffer de audio: {} frames ({ms:.1} ms). El juicio usa el instante real de cada golpe (timestamp MIDI / tecla), no el del repintado.",
                                app.audio.buffer_frames.unwrap_or(0)
                            ),
                            None => "Buffer de audio del sistema. El juicio usa el instante real de cada golpe (timestamp MIDI / tecla), no el del repintado.".into(),
                        })
                        .size(13.0)
                        .color(MUTED),
                    );
                    ui.add_space(10.0);
                    if let Some(name) = app.midi.connected.clone() {
                        let mut dev_offset = app.profile.settings.offset_for_device(Some(&name));
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(format!("Desfase de tu instrumento ({name})"))
                                    .size(14.0)
                                    .color(TEXT),
                            );
                            if ui
                                .add(egui::Slider::new(&mut dev_offset, -200.0..=200.0).suffix(" ms"))
                                .changed()
                            {
                                app.profile.settings.set_device_offset(&name, dev_offset);
                                changed = true;
                            }
                            if small_button(ui, "Calibrar instrumento", false).clicked() {
                                app.start_calibration(Some(name.clone()));
                            }
                        });
                    } else {
                        ui.label(
                            egui::RichText::new("Conecta un instrumento para calibrar su desfase propio.")
                                .size(13.0)
                                .color(MUTED),
                        );
                    }
                    let mut kb_offset = app.profile.settings.offset_for_keyboard();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new("Desfase de teclado/ratón")
                                .size(14.0)
                                .color(TEXT),
                        );
                        if ui
                            .add(egui::Slider::new(&mut kb_offset, -200.0..=200.0).suffix(" ms"))
                            .changed()
                        {
                            app.profile.settings.set_keyboard_offset(kb_offset);
                            changed = true;
                        }
                        if small_button(ui, "Calibrar teclado/ratón", false).clicked() {
                            app.start_calibration(None);
                        }
                    });
                    ui.label(
                        egui::RichText::new(
                            "Si todo te sale «tarde» por latencia, sube el desfase; si sale «adelantado», bájalo. \
                             El asistente lo mide tocando al clic y lo guarda por dispositivo.",
                        )
                        .size(13.0)
                        .color(MUTED),
                    );
                    if changed {
                        app.save_profile();
                    }
                });
            });
            ui.add_space(16.0);

            // --- Learn de pads ---
            card_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - 36.0);
                    ui.label(egui::RichText::new("Asignar pads MIDI").size(19.0).strong().color(TEXT));
                    ui.label(
                        egui::RichText::new("Pulsa «Asignar» en un pad y luego golpea el pad físico de tu controlador. Se guarda en tu perfil.")
                            .size(13.5)
                            .color(MUTED),
                    );
                    if let Some(pad) = app.learn_pad {
                        ui.add_space(10.0);
                        egui::Frame::none()
                            .fill(alpha(ORANGE, 26))
                            .stroke(Stroke::new(1.0_f32, alpha(ORANGE, 130)))
                            .rounding(12.0)
                            .inner_margin(12.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let pulse = 0.5 + 0.5 * (ui.ctx().input(|i| i.time) as f32 * 3.2).sin();
                                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                    let painter = ui.painter_at(rect);
                                    painter.circle_filled(rect.center(), 5.0 + pulse * 3.0, alpha(ORANGE, 90));
                                    painter.circle_filled(rect.center(), 4.5, ORANGE);
                                    ui.ctx().request_repaint_after(Duration::from_millis(90));
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Esperando golpe para el pad {} ({})… golpea tu controlador",
                                            pad + 1,
                                            lessons::pad_sound_name(pad)
                                        ))
                                        .size(14.5)
                                        .strong()
                                        .color(ORANGE),
                                    );
                                    if small_button(ui, "Cancelar asignación", false).clicked() {
                                        app.learn_pad = None;
                                    }
                                });
                            });
                    }
                    ui.add_space(14.0);
                    let cols = 4usize;
                    let cell_w = (w - 36.0 - (cols - 1) as f32 * 10.0 - (2 * cols - 2) as f32 * 8.0) / cols as f32;
                    let sound_cols = [TEAL, ORANGE, Color32::from_rgb(96, 165, 250), PURPLE];
                    for row in 0..4u8 {
                        ui.horizontal(|ui| {
                            for col in 0..4u8 {
                                if col > 0 {
                                    ui.add_space(10.0);
                                }
                                let pad = row * 4 + col;
                                let color = sound_cols[lessons::pad_sound(pad) as usize];
                                let waiting = app.learn_pad == Some(pad);
                                egui::Frame::none()
                                    .fill(if waiting { alpha(ORANGE, 30) } else { PANEL2 })
                                    .stroke(Stroke::new(1.0_f32, if waiting { ORANGE } else { alpha(color, 110) }))
                                    .rounding(12.0)
                                    .inner_margin(12.0)
                                    .show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width(cell_w - 24.0);
                                            ui.horizontal(|ui| {
                                                let (dot, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                                                ui.painter_at(dot).circle_filled(dot.center(), 5.0, color);
                                                ui.label(
                                                    egui::RichText::new(format!("Pad {} · {}", pad + 1, lessons::pad_sound_name(pad)))
                                                        .size(14.0)
                                                        .strong()
                                                        .color(TEXT),
                                                );
                                            });
                                            ui.label(
                                                egui::RichText::new(match app
                                                    .current_assignment()
                                                    .and_then(|a| a.pad_map[pad as usize])
                                                    .or(app.profile.pad_map[pad as usize])
                                                {
                                                    Some(n) => format!("MIDI {n} ({})", lessons::note_name(n)),
                                                    None => "Sin asignar".into(),
                                                })
                                                .size(12.5)
                                                .color(MUTED),
                                            );
                                            ui.add_space(8.0);
                                            ui.horizontal(|ui| {
                                                if small_button(ui, if waiting { "Esperando…" } else { "Asignar" }, waiting).clicked() {
                                                    app.learn_pad = Some(pad);
                                                }
                                                if small_button(ui, "Probar", false).clicked() {
                                                    app.audio.drum(pad, 115);
                                                }
                                            });
                                        });
                                    });
                            }
                        });
                        ui.add_space(10.0);
                    }
                    if small_button(ui, "Restablecer mapeo (notas 36–51)", false).clicked() {
                        for (i, p) in app.profile.pad_map.iter_mut().enumerate() {
                            *p = Some(36 + i as u8);
                        }
                        if let Some(name) = app.midi.connected.clone() {
                            // Vuelve a la asignación automática detectada.
                            let det = device::detect(&name);
                            if det.confidence != Confidence::Unknown {
                                app.profile.device_maps.insert(name, det.assignment);
                            }
                        }
                        app.save_profile();
                        app.status_msg = Some("Mapeo de pads restablecido.".into());
                    }
                });
            });
            ui.add_space(16.0);

            // --- Objetivo, tema y metrónomo ---
            card_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - 36.0);
                    ui.label(egui::RichText::new("Objetivo diario y recompensas").size(19.0).strong().color(TEXT));
                    ui.add_space(12.0);
                    let mut changed = false;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Objetivo diario de práctica").size(14.0).color(TEXT));
                        if ui
                            .add(egui::Slider::new(&mut app.profile.settings.daily_goal_min, 1.0..=60.0).suffix(" min"))
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.label(
                        egui::RichText::new("La semana se cumple si alcanzas el objetivo diario en 3 días.")
                            .size(13.0)
                            .color(MUTED),
                    );
                    ui.add_space(14.0);
                    let points = logic::consistency_points(
                        app.profile.total_practice_min(),
                        app.profile.lessons_completed,
                        app.profile.active_days(),
                    );
                    let rank = logic::rank_index(points);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                        draw_icon(&ui.painter_at(rect), rect, "trophy", ORANGE);
                        ui.label(
                            egui::RichText::new(format!("Rango: {} · {points} pts de constancia", logic::RANKS[rank].name))
                                .size(15.0)
                                .strong()
                                .color(ORANGE),
                        );
                    });
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("Tema de color").size(14.0).strong().color(TEXT));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (i, (name, rank_needed, color)) in THEMES.iter().enumerate() {
                            let unlocked = rank >= *rank_needed;
                            let selected = app.profile.theme == i as u8;
                            let label = if unlocked {
                                name.to_string()
                            } else {
                                format!("{name} · {}", logic::RANKS[*rank_needed].name)
                            };
                            let bw = text_width(ui, &label, 13.5, selected) + 48.0;
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(bw, 38.0), Sense::click());
                            let painter = ui.painter_at(rect);
                            painter.rect_filled(rect, 11.0, if selected { alpha(*color, 44) } else { PANEL2 });
                            painter.rect_stroke(
                                rect,
                                11.0,
                                Stroke::new(if selected { 2.0_f32 } else { 1.0_f32 }, if unlocked { *color } else { LINE }),
                            );
                            painter.circle_filled(Pos2::new(rect.left() + 18.0, rect.center().y), 8.0, if unlocked { *color } else { alpha(*color, 70) });
                            painter.text(
                                Pos2::new(rect.left() + 34.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                &label,
                                FontId::proportional(13.5),
                                if unlocked { TEXT } else { MUTED },
                            );
                            if unlocked && resp.clicked() {
                                app.profile.theme = i as u8;
                                set_theme(i as u8);
                                changed = true;
                            }
                            if !unlocked {
                                resp.on_hover_text(format!("Se desbloquea con el rango {}", logic::RANKS[*rank_needed].name));
                            }
                        }
                    });
                    ui.add_space(16.0);
                    ui.label(egui::RichText::new("Sonido de metrónomo").size(14.0).strong().color(TEXT));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        let sounds = [("Click", 0usize), ("Madera", 2), ("Beep", 0), ("Shaker", 4)];
                        for (i, (name, rank_needed)) in sounds.iter().enumerate() {
                            let unlocked = rank >= *rank_needed;
                            let selected = app.profile.settings.metronome_sound == i as u8;
                            let label = if unlocked {
                                name.to_string()
                            } else {
                                format!("{name} · {}", logic::RANKS[*rank_needed].name)
                            };
                            let resp = chip(ui, &label, selected && unlocked, accent());
                            if unlocked && resp.clicked() {
                                app.profile.settings.metronome_sound = i as u8;
                                app.audio.click_kind(true, i as u8);
                                changed = true;
                            }
                            if !unlocked {
                                resp.on_hover_text(format!("Se desbloquea con el rango {}", logic::RANKS[*rank_needed].name));
                            }
                        }
                    });
                    ui.add_space(14.0);
                    ui.label(egui::RichText::new("Subdivisión del metrónomo").size(14.0).strong().color(TEXT));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (value, name) in [(1u8, "Negras"), (2, "Corcheas"), (3, "Tresillos"), (4, "Semicorcheas")] {
                            if chip(ui, name, app.profile.settings.metronome_subdiv == value, accent()).clicked() {
                                app.profile.settings.metronome_subdiv = value;
                                changed = true;
                            }
                        }
                    });
                    if changed {
                        app.save_profile();
                    }
                });
            });
            ui.add_space(16.0);

            // --- Actualizaciones ---
            card_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - 36.0);
                    ui.label(egui::RichText::new("Actualizaciones").size(19.0).strong().color(TEXT));
                    ui.label(
                        egui::RichText::new(format!("Versión instalada: {}", update::CURRENT_VERSION))
                            .size(13.5)
                            .color(MUTED),
                    );
                    ui.add_space(10.0);
                    match &app.update_state {
                        UpdateState::Idle => {
                            ui.label(egui::RichText::new("Se comprueba sola al abrir Ritmia.").color(MUTED));
                        }
                        UpdateState::Checking => {
                            ui.label(egui::RichText::new("Buscando actualizaciones…").color(accent()));
                        }
                        UpdateState::UpToDate => {
                            ui.label(egui::RichText::new("Ya tienes la última versión.").color(GREEN));
                        }
                        UpdateState::Available(rel) => {
                            ui.label(egui::RichText::new(format!("Versión {} disponible.", rel.version)).color(ORANGE));
                        }
                        UpdateState::Working(s) => {
                            ui.label(egui::RichText::new(s).color(accent()));
                        }
                        UpdateState::Error(_) => {
                            ui.label(
                                egui::RichText::new("No se pudo comprobar la actualización. Revisa tu conexión y vuelve a intentarlo.")
                                    .color(RED),
                            );
                        }
                    }
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        if ghost_button(ui, "Buscar actualizaciones", 220.0).clicked() {
                            app.update_rx = Some(update::spawn_check());
                            app.update_state = UpdateState::Checking;
                        }
                        if let UpdateState::Available(rel) = &app.update_state {
                            let rel = rel.clone();
                            if primary_button(ui, "Actualizar ahora", ORANGE, 210.0).clicked() {
                                app.update_rx = Some(update::spawn_install(rel));
                                app.update_state = UpdateState::Working("Preparando descarga…".into());
                            }
                        }
                    });
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(
                            "La descarga se verifica con SHA-256 antes de instalar; si algo falla, tu instalación queda intacta. \
                             Tu progreso se guarda fuera de la app y sobrevive a la actualización.",
                        )
                        .size(13.0)
                        .color(MUTED),
                    );
                });
            });
            ui.add_space(16.0);
            ui.label(
                egui::RichText::new(format!(
                    "Ritmia {} · {:.0} FPS · {} · {}",
                    update::CURRENT_VERSION,
                    app.fps_ema,
                    friendly_midi_status(&app.midi),
                    friendly_audio_status(&app.audio.status)
                ))
                .size(12.5)
                .color(alpha(MUTED, 190)),
            );
            ui.add_space(22.0);
        });
    }

    /// Lista de dispositivos MIDI seleccionables (Ajustes y modal).
    fn device_list(&mut self, ui: &mut egui::Ui, w: f32) {
        if self.midi.ports.is_empty() {
            egui::Frame::none()
                .fill(PANEL2)
                .stroke(Stroke::new(1.0_f32, LINE))
                .rounding(12.0)
                .inner_margin(14.0)
                .show(ui, |ui| {
                    ui.set_width(w - 28.0);
                    ui.label(egui::RichText::new("No se detecta ningún instrumento").size(15.0).strong().color(TEXT));
                    ui.label(
                        egui::RichText::new(
                            "Conecta tu teclado o controlador por USB, enciéndelo y pulsa «Buscar dispositivos». \
                             Mientras tanto puedes tocar con el teclado del ordenador y el ratón.",
                        )
                        .size(13.5)
                        .color(MUTED),
                    );
                });
        } else {
            let ports = self.midi.ports.clone();
            for port in &ports {
                let connected = self.midi.connected.as_deref() == Some(port.as_str());
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 52.0), Sense::click());
                let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || connected, 0.14);
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 12.0, if connected { alpha(GREEN, 30) } else { lerp_color(PANEL2, Color32::from_rgb(44, 54, 68), t) });
                painter.rect_stroke(rect, 12.0, Stroke::new(1.0_f32, if connected { GREEN } else { LINE }));
                // Radio.
                let c = Pos2::new(rect.left() + 24.0, rect.center().y);
                painter.circle_stroke(c, 9.0, Stroke::new(2.0_f32, if connected { GREEN } else { MUTED }));
                if connected {
                    painter.circle_filled(c, 5.0, GREEN);
                }
                painter.text(
                    Pos2::new(rect.left() + 46.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    truncate(port, 52),
                    FontId::proportional(15.0),
                    TEXT,
                );
                if connected {
                    painter.text(
                        Pos2::new(rect.right() - 16.0, rect.center().y),
                        Align2::RIGHT_CENTER,
                        "Conectado",
                        FontId::proportional(13.0),
                        GREEN,
                    );
                }
                if resp.clicked() && !connected {
                    self.connect_midi(port.clone());
                }
                ui.add_space(8.0);
            }
        }
        ui.horizontal_wrapped(|ui| {
            if small_button(ui, "Buscar dispositivos", false).clicked() {
                self.midi.refresh();
                if self.midi.connected.is_none() {
                    self.midi.auto_connect(self.profile.settings.midi_port.as_deref());
                    if let Some(name) = self.midi.connected.clone() {
                        let confirmed = self
                            .profile
                            .device_maps
                            .get(&name)
                            .map(|a| a.confirmed)
                            .unwrap_or(false);
                        self.apply_connected_device(&name, !confirmed);
                    }
                }
                if self.device_setup.is_none() {
                    self.status_msg = Some(friendly_midi_status(&self.midi));
                }
            }
            if self.midi.connected.is_some() && small_button(ui, "Desconectar", false).clicked() {
                self.midi.disconnect();
                self.status_msg = Some("Instrumento desconectado. Puedes seguir con teclado y ratón.".into());
            }
        });
    }

    fn connect_midi(&mut self, port: String) {
        match self.midi.connect(&port) {
            Ok(()) => {
                self.profile.settings.midi_port = Some(port.clone());
                self.save_profile();
                // Detecta y propone la asignación; si ya la confirmaste
                // antes, entra asignado sin repetir el proceso.
                let confirmed = self
                    .profile
                    .device_maps
                    .get(&port)
                    .map(|a| a.confirmed)
                    .unwrap_or(false);
                self.apply_connected_device(&port, !confirmed);
            }
            Err(e) => {
                profile::log_line(&format!("error al conectar MIDI «{port}»: {e}"));
                self.status_msg = Some(
                    "No se pudo conectar con ese instrumento. Comprueba que está encendido, cierra otros programas que lo usen y vuelve a intentarlo."
                        .into(),
                );
            }
        }
    }

    /// Modal «Conectar instrumento»: estado claro, elegir dispositivo y
    /// probar notas en directo.
    fn instrument_modal(&mut self, ctx: &egui::Context) {
        if !self.show_instrument {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.show_instrument = false;
            return;
        }
        let screen = ctx.screen_rect();
        // Fondo oscurecido que bloquea la pantalla de detrás.
        let mut close = false;
        egui::Area::new(egui::Id::new("instrument-dim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter_at(rect).rect_filled(rect, 0.0, Color32::from_black_alpha(165));
                if resp.clicked() {
                    close = true;
                }
            });
        if close {
            self.show_instrument = false;
            return;
        }
        let connected = self.midi.connected.is_some();
        egui::Window::new("Conectar instrumento")
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(580.0)
            .max_height(screen.height() - 36.0)
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .rounding(20.0)
                    .inner_margin(24.0)
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 16.0),
                        blur: 40.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(140),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(532.0);
                egui::ScrollArea::vertical()
                    .id_salt("instrument-scroll")
                    .max_height(screen.height() - 110.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                            let painter = ui.painter_at(rect);
                            painter.rect_filled(rect, 13.0, alpha(accent(), 32));
                            draw_icon(&painter, Rect::from_center_size(rect.center(), Vec2::splat(30.0)), "instrument", accent());
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new("Conectar instrumento").size(23.0).strong().color(TEXT));
                                ui.label(
                                    egui::RichText::new("Teclado o controlador MIDI por USB")
                                        .size(13.5)
                                        .color(MUTED),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
                                let painter = ui.painter_at(rect);
                                painter.rect_filled(rect, 10.0, PANEL2);
                                draw_icon(&painter, Rect::from_center_size(rect.center(), Vec2::splat(18.0)), "x", MUTED);
                                if resp.clicked() {
                                    self.show_instrument = false;
                                }
                                resp.on_hover_text("Cerrar");
                            });
                        });
                        ui.add_space(16.0);
                        // Estado.
                        egui::Frame::none()
                            .fill(if connected { alpha(GREEN, 26) } else { PANEL2 })
                            .stroke(Stroke::new(1.0_f32, if connected { alpha(GREEN, 130) } else { LINE }))
                            .rounding(14.0)
                            .inner_margin(16.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.set_width(500.0);
                                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                                    let painter = ui.painter_at(dot);
                                    if connected {
                                        let pulse = 0.5 + 0.5 * (ui.ctx().input(|i| i.time) as f32 * 2.4).sin();
                                        painter.circle_filled(dot.center(), 8.0 + pulse * 2.4, alpha(GREEN, 60));
                                        painter.circle_filled(dot.center(), 6.0, GREEN);
                                        ui.ctx().request_repaint_after(Duration::from_millis(120));
                                    } else {
                                        painter.circle_stroke(dot.center(), 6.5, Stroke::new(2.0_f32, MUTED));
                                    }
                                    ui.vertical(|ui| {
                                        ui.label(
                                            egui::RichText::new(friendly_midi_status(&self.midi))
                                                .size(16.5)
                                                .strong()
                                                .color(TEXT),
                                        );
                                        ui.label(
                                            egui::RichText::new(if connected {
                                                "Toca una nota: debería sonar y verse abajo al instante."
                                            } else if self.midi.ports.is_empty() {
                                                "Conecta el cable USB, enciende el instrumento y pulsa «Buscar dispositivos»."
                                            } else {
                                                "Elige tu instrumento de la lista para conectarlo."
                                            })
                                            .size(13.5)
                                            .color(MUTED),
                                        );
                                    });
                                });
                            });
                        ui.add_space(16.0);
                        ui.label(egui::RichText::new("Dispositivos").size(16.0).strong().color(TEXT));
                        ui.add_space(10.0);
                        self.device_list(ui, 532.0);
                        // Detectado + asignación + latencia.
                        if let Some(name) = self.midi.connected.clone() {
                            ui.add_space(16.0);
                            let det = device::detect(&name);
                            let assignment = self.current_assignment();
                            egui::Frame::none()
                                .fill(alpha(accent(), 18))
                                .stroke(Stroke::new(1.0_f32, alpha(accent(), 90)))
                                .rounding(14.0)
                                .inner_margin(14.0)
                                .show(ui, |ui| {
                                    ui.set_width(500.0);
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Detectado: {} · {}",
                                            assignment
                                                .as_ref()
                                                .map(|a| a.model.clone())
                                                .unwrap_or_else(|| det.model.clone()),
                                            det.kind.label()
                                        ))
                                        .size(16.0)
                                        .strong()
                                        .color(TEXT),
                                    );
                                    ui.label(
                                        egui::RichText::new(match &assignment {
                                            Some(a) => format!(
                                                "{} · {} pads{} · desfase {:.0} ms{}",
                                                a.layout,
                                                a.assigned_pads(),
                                                a.key_count()
                                                    .map(|n| format!(" · {n} teclas"))
                                                    .unwrap_or_default(),
                                                self.profile
                                                    .settings
                                                    .offset_for_device(Some(&name)),
                                                match self.audio.buffer_ms() {
                                                    Some(ms) => format!(" · buffer de audio {ms:.1} ms"),
                                                    None => String::new(),
                                                }
                                            ),
                                            None => "Sin reconocer todavía: el asistente guiado lo asigna en 4 toques.".into(),
                                        })
                                        .size(13.0)
                                        .color(MUTED),
                                    );
                                    ui.add_space(10.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if primary_button(ui, "Configuración guiada", accent(), 220.0).clicked() {
                                            self.open_device_setup(&name);
                                        }
                                        if ghost_button(ui, "Calibrar latencia", 200.0).clicked() {
                                            self.start_calibration(Some(name.clone()));
                                        }
                                    });
                                });
                        }
                        ui.add_space(18.0);
                        // Prueba en directo.
                        ui.label(egui::RichText::new("Prueba en directo").size(16.0).strong().color(TEXT));
                        ui.add_space(10.0);
                        egui::Frame::none()
                            .fill(PANEL2)
                            .stroke(Stroke::new(1.0_f32, LINE))
                            .rounding(14.0)
                            .inner_margin(16.0)
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(500.0);
                                    match self.last_midi {
                                        Some((note, velocity, at)) => {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(lessons::note_name(note))
                                                        .size(34.0)
                                                        .strong()
                                                        .color(if at.elapsed() < Duration::from_millis(900) { accent() } else { TEXT }),
                                                );
                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!("Nota MIDI {note} · velocidad {velocity}"))
                                                            .size(13.5)
                                                            .color(MUTED),
                                                    );
                                                    if let Some(pad) = self.profile.pad_for_device_note(
                                                        self.midi.connected.as_deref(),
                                                        note,
                                                    ) {
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "En Pads ese golpe es el pad {} ({})",
                                                                pad + 1,
                                                                lessons::pad_sound_name(pad)
                                                            ))
                                                            .size(13.5)
                                                            .color(ORANGE),
                                                        );
                                                    }
                                                });
                                            });
                                            ui.add_space(8.0);
                                            ui.horizontal(|ui| {
                                                ui.label(egui::RichText::new("Fuerza").size(12.5).color(MUTED));
                                                progress_bar(ui, velocity as f32 / 127.0, 360.0, accent(), 9.0);
                                            });
                                        }
                                        None => {
                                            ui.label(
                                                egui::RichText::new("Todavía no ha llegado ninguna nota. Toca tu instrumento…")
                                                    .size(14.5)
                                                    .color(MUTED),
                                            );
                                        }
                                    }
                                    if !self.midi_history.is_empty() {
                                        ui.add_space(12.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(egui::RichText::new("Últimas notas:").size(12.5).color(MUTED));
                                            for (note, _) in &self.midi_history {
                                                tag(ui, &lessons::note_name(*note), accent());
                                            }
                                        });
                                    }
                                    ui.add_space(14.0);
                                    // Mini piano que se ilumina con lo que tocas.
                                    let (rect, _) = ui.allocate_exact_size(Vec2::new(500.0, 74.0), Sense::hover());
                                    let painter = ui.painter_at(rect);
                                    let whites: Vec<u8> = (48..=71u8).filter(|n| !lessons::is_black(*n)).collect();
                                    let ww = rect.width() / whites.len() as f32;
                                    let last_note = self.last_midi.map(|(n, _, _)| n);
                                    for (i, note) in whites.iter().enumerate() {
                                        let kr = Rect::from_min_size(
                                            Pos2::new(rect.left() + i as f32 * ww + 1.0, rect.top()),
                                            Vec2::new(ww - 2.0, rect.height()),
                                        );
                                        let lit = self.held_notes.contains(note) || last_note == Some(*note);
                                        painter.rect_filled(kr, 4.0, if lit { accent() } else { Color32::from_rgb(236, 234, 226) });
                                        if note % 12 == 0 {
                                            painter.text(
                                                Pos2::new(kr.center().x, kr.bottom() - 11.0),
                                                Align2::CENTER_CENTER,
                                                lessons::note_name(*note),
                                                FontId::proportional(11.0),
                                                Color32::from_rgb(90, 96, 106),
                                            );
                                        }
                                    }
                                    for note in 48..=71u8 {
                                        if !lessons::is_black(note) {
                                            continue;
                                        }
                                        let prev = (48..note).filter(|n| !lessons::is_black(*n)).count();
                                        let cx = rect.left() + prev as f32 * ww;
                                        let kr = Rect::from_min_size(
                                            Pos2::new(cx - ww * 0.32, rect.top()),
                                            Vec2::new(ww * 0.64, rect.height() * 0.6),
                                        );
                                        let lit = self.held_notes.contains(&note) || last_note == Some(note);
                                        painter.rect_filled(kr, 3.0, if lit { ORANGE } else { Color32::from_rgb(24, 27, 33) });
                                    }
                                    // Rejilla de pads que se ilumina al tocar.
                                    ui.add_space(12.0);
                                    ui.label(
                                        egui::RichText::new("Pads (se iluminan al golpear tu controlador)")
                                            .size(12.5)
                                            .color(MUTED),
                                    );
                                    ui.add_space(6.0);
                                    let (grid, _) = ui.allocate_exact_size(
                                        Vec2::new(500.0, 118.0),
                                        Sense::hover(),
                                    );
                                    let painter = ui.painter_at(grid);
                                    let flip = self.profile.settings.pad_flip;
                                    let assignment = self.current_assignment();
                                    let cell = 27.0;
                                    let origin = Pos2::new(grid.left() + 6.0, grid.top() + 2.0);
                                    for pad in 0..16u8 {
                                        let (col, row) = pad_display_pos(pad, flip);
                                        let pr = Rect::from_min_size(
                                            Pos2::new(
                                                origin.x + col as f32 * (cell + 4.0),
                                                origin.y + row as f32 * (cell + 4.0),
                                            ),
                                            Vec2::splat(cell),
                                        );
                                        let assigned = assignment
                                            .as_ref()
                                            .map(|a| a.pad_map[pad as usize].is_some())
                                            .unwrap_or(false);
                                        let held = self.held_pads.contains(&pad);
                                        painter.rect_filled(
                                            pr,
                                            5.0,
                                            if held {
                                                pad_color(pad)
                                            } else if assigned {
                                                lerp_color(PANEL2, pad_color(pad), 0.28)
                                            } else {
                                                Color32::from_rgb(52, 58, 68)
                                            },
                                        );
                                        painter.text(
                                            pr.center(),
                                            Align2::CENTER_CENTER,
                                            format!("{}", pad + 1),
                                            FontId::proportional(11.0),
                                            if held { Color32::from_rgb(9, 13, 15) } else { TEXT },
                                        );
                                    }
                                    painter.text(
                                        Pos2::new(origin.x + 4.0 * (cell + 4.0) + 16.0, grid.top() + 16.0),
                                        Align2::LEFT_CENTER,
                                        match &assignment {
                                            Some(a) => format!(
                                                "{} pads asignados\n{}\nOffset {:.0} ms",
                                                a.assigned_pads(),
                                                a.layout,
                                                self.profile.settings.offset_for_device(
                                                    self.midi.connected.as_deref()
                                                )
                                            ),
                                            None => "Sin asignación todavía".into(),
                                        },
                                        FontId::proportional(12.5),
                                        MUTED,
                                    );
                                });
                            });
                        ui.add_space(16.0);
                        ui.label(
                            egui::RichText::new(
                                "¿Sin instrumento? Keys: fila A–K (Z/X cambia de octava) y ratón sobre el piano. \
                                 Pads: 1234 / QWER / ASDF / ZXCV y ratón sobre la rejilla.",
                            )
                            .size(13.5)
                            .color(MUTED),
                        );
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            if ghost_button(ui, "Asignar pads", 220.0).clicked() {
                                self.show_instrument = false;
                                self.nav_to(Screen::Settings);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if primary_button(ui, if connected { "Listo, a tocar" } else { "Cerrar" }, accent(), 200.0).clicked() {
                                    self.show_instrument = false;
                                }
                            });
                        });
                    });
            });
    }
}


impl RitmiaApp {
    /// Modal de configuración guiada: 1) detectado, 2) comprobar en
    /// directo, 3) corregir tocando en pantalla (learn), 4) guardar por
    /// dispositivo para que la próxima vez entre ya asignado.
    fn device_setup_modal(&mut self, ctx: &egui::Context) {
        let Some(setup) = &self.device_setup else { return };
        let device_name = setup.device_name.clone();
        let detected = setup.detected.clone();
        let assignment = setup.assignment.clone();
        let step = setup.step;
        let learn_target = setup.learn_target;
        let wizard = setup.wizard.as_ref().map(|w| (w.mode, w.taps.len()));
        let tested_pads = setup.tested_pads.clone();
        let tested_notes = setup.tested_notes.clone();
        let saved = setup.saved;
        let message = setup.message.clone();
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.device_setup = None;
            return;
        }
        let screen = ctx.screen_rect();
        let mut close = false;
        egui::Area::new(egui::Id::new("setup-dim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter_at(rect).rect_filled(rect, 0.0, Color32::from_black_alpha(175));
                if resp.clicked() {
                    close = true;
                }
            });
        if close {
            self.device_setup = None;
            return;
        }
        let offset_ms = self.profile.settings.offset_for_device(Some(&device_name));
        let flip = self.profile.settings.pad_flip;
        let mut action: Option<String> = None;
        egui::Window::new("Configuración de tu instrumento")
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(720.0)
            .default_height(660.0)
            .max_height(screen.height() - 30.0)
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .rounding(20.0)
                    .inner_margin(24.0)
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 16.0),
                        blur: 40.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(150),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(672.0);
                egui::ScrollArea::vertical()
                    .id_salt("setup-scroll")
                    .max_height(screen.height() - 100.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new("Configuración de tu instrumento")
                                        .size(23.0)
                                        .strong()
                                        .color(TEXT),
                                );
                                ui.label(
                                    egui::RichText::new(&device_name).size(13.5).color(MUTED),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (rect, resp) =
                                    ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
                                let painter = ui.painter_at(rect);
                                painter.rect_filled(rect, 10.0, PANEL2);
                                draw_icon(
                                    &painter,
                                    Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
                                    "x",
                                    MUTED,
                                );
                                if resp.clicked() {
                                    action = Some("close".into());
                                }
                            });
                        });
                        ui.add_space(14.0);
                        // Indicador de pasos.
                        ui.horizontal(|ui| {
                            for (i, label) in
                                ["1 · Detectado", "2 · Comprobar", "3 · Corregir", "4 · Guardar"]
                                    .iter()
                                    .enumerate()
                            {
                                let n = i as u8 + 1;
                                let active = step == n;
                                let done = step > n || (saved && n == 4);
                                chip(
                                    ui,
                                    label,
                                    active || done,
                                    if done && !active { GREEN } else { accent() },
                                );
                                if n < 4 {
                                    ui.label(egui::RichText::new("›").color(MUTED));
                                }
                            }
                        });
                        if let Some(msg) = &message {
                            ui.add_space(12.0);
                            egui::Frame::none()
                                .fill(alpha(accent(), 22))
                                .stroke(Stroke::new(1.0_f32, alpha(accent(), 100)))
                                .rounding(12.0)
                                .inner_margin(11.0)
                                .show(ui, |ui| {
                                    ui.set_width(648.0);
                                    ui.label(egui::RichText::new(msg).size(13.5).color(TEXT));
                                });
                        }
                        ui.add_space(16.0);

                        // Asistente guiado para desconocidos (4 toques).
                        if let Some((wmode, taps)) = wizard {
                            let prompt = match wmode {
                                Mode::Pads => format!(
                                    "Toca el pad de la fila inferior, {} de 4 (de izquierda a derecha)",
                                    taps + 1
                                ),
                                Mode::Keys => [
                                    "Toca la tecla más grave de tu instrumento (1 de 4)",
                                    "Ahora la tecla más aguda (2 de 4)",
                                    "Ahora el Do central (3 de 4)",
                                    "Por último, cualquier tecla negra (4 de 4)",
                                ][taps.min(3)]
                                .to_string(),
                            };
                            egui::Frame::none()
                                .fill(alpha(ORANGE, 24))
                                .stroke(Stroke::new(1.0_f32, alpha(ORANGE, 130)))
                                .rounding(14.0)
                                .inner_margin(16.0)
                                .show(ui, |ui| {
                                    ui.set_width(640.0);
                                    ui.label(
                                        egui::RichText::new("Asistente guiado")
                                            .size(17.0)
                                            .strong()
                                            .color(ORANGE),
                                    );
                                    ui.label(
                                        egui::RichText::new(prompt).size(15.5).color(TEXT),
                                    );
                                    ui.add_space(8.0);
                                    progress_bar(ui, taps as f32 / 4.0, 420.0, ORANGE, 9.0);
                                    ui.add_space(10.0);
                                    if small_button(ui, "Cancelar asistente", false).clicked() {
                                        action = Some("wizard-cancel".into());
                                    }
                                });
                            ui.add_space(14.0);
                        }

                        match step {
                            1 => {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {}",
                                        assignment.model,
                                        detected.kind.label()
                                    ))
                                    .size(20.0)
                                    .strong()
                                    .color(TEXT),
                                );
                                ui.label(
                                    egui::RichText::new(match detected.confidence {
                                        Confidence::Exact => {
                                            "Modelo reconocido: esta es su asignación automática completa."
                                        }
                                        Confidence::Brand => {
                                            "Marca reconocida: asignación propuesta según el tipo de controlador."
                                        }
                                        Confidence::Generic => {
                                            "Asignación genérica propuesta a partir del nombre del dispositivo."
                                        }
                                        Confidence::Unknown => {
                                            "No lo reconocemos todavía: el asistente guiado deduce su asignación en 4 toques."
                                        }
                                    })
                                    .size(13.5)
                                    .color(MUTED),
                                );
                                ui.add_space(12.0);
                                egui::Frame::none()
                                    .fill(PANEL2)
                                    .stroke(Stroke::new(1.0_f32, LINE))
                                    .rounding(14.0)
                                    .inner_margin(16.0)
                                    .show(ui, |ui| {
                                        ui.set_width(640.0);
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Pads: {} ({} asignados)",
                                                assignment.layout,
                                                assignment.assigned_pads()
                                            ))
                                            .size(14.5)
                                            .color(TEXT),
                                        );
                                        ui.label(
                                            egui::RichText::new(match (
                                                assignment.key_low,
                                                assignment.key_high,
                                            ) {
                                                (Some(lo), Some(hi)) => format!(
                                                    "Teclas: {} ({} a {}), por número de nota{}",
                                                    hi - lo + 1,
                                                    lessons::note_name(lo),
                                                    lessons::note_name(hi),
                                                    if assignment.transpose != 0 {
                                                        format!(
                                                            ", transposición {:+} semitonos",
                                                            assignment.transpose
                                                        )
                                                    } else {
                                                        String::new()
                                                    }
                                                ),
                                                _ => "Teclas: sin rango detectado".into(),
                                            })
                                            .size(14.5)
                                            .color(TEXT),
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Latencia: desfase guardado {offset_ms:.0} ms para este dispositivo"
                                            ))
                                            .size(14.5)
                                            .color(TEXT),
                                        );
                                    });
                                ui.add_space(16.0);
                                ui.horizontal_wrapped(|ui| {
                                    if primary_button(ui, "Comprobar teclas y pads", accent(), 260.0)
                                        .clicked()
                                    {
                                        action = Some("step2".into());
                                    }
                                    if ghost_button(ui, "Volver a detectar", 210.0).clicked() {
                                        action = Some("redetect".into());
                                    }
                                });
                                ui.add_space(12.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new("¿No coincide o no se reconoce?")
                                            .size(13.5)
                                            .color(MUTED),
                                    );
                                    if small_button(ui, "Asistente: asignar pads", false).clicked() {
                                        action = Some("wizard-pads".into());
                                    }
                                    if small_button(ui, "Asistente: asignar teclas", false).clicked() {
                                        action = Some("wizard-keys".into());
                                    }
                                });
                            }
                            2 | 3 => {
                                ui.label(
                                    egui::RichText::new(if step == 2 {
                                        "Toca tu instrumento: cada tecla y pad debe iluminarse aquí, en su sitio."
                                    } else {
                                        "Toca en pantalla el pad o la tecla que quieras corregir y luego golpéalo en tu instrumento."
                                    })
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT),
                                );
                                if let Some(target) = learn_target {
                                    ui.add_space(8.0);
                                    ui.label(
                                        egui::RichText::new(match target {
                                            SetupTarget::Pad(pad) => format!(
                                                "Ahora toca el pad {} ({}) en tu instrumento…",
                                                pad + 1,
                                                lessons::pad_sound_name(pad)
                                            ),
                                            SetupTarget::Key(note) => format!(
                                                "Ahora toca la tecla {} en tu instrumento…",
                                                lessons::note_name(note)
                                            ),
                                        })
                                        .size(15.0)
                                        .strong()
                                        .color(ORANGE),
                                    );
                                }
                                ui.add_space(12.0);
                                // Vista previa: pads + piano en directo.
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(672.0, 238.0),
                                    Sense::hover(),
                                );
                                let painter = ui.painter_at(rect);
                                let cell = 53.0;
                                let origin = Pos2::new(rect.left() + 4.0, rect.top() + 4.0);
                                for pad in 0..16u8 {
                                    let (col, row) = pad_display_pos(pad, flip);
                                    let pr = Rect::from_min_size(
                                        Pos2::new(
                                            origin.x + col as f32 * (cell + 6.0),
                                            origin.y + row as f32 * (cell + 6.0),
                                        ),
                                        Vec2::splat(cell),
                                    );
                                    let assigned = assignment.pad_map[pad as usize];
                                    let held = self.held_pads.contains(&pad);
                                    let tested = tested_pads.contains(&pad);
                                    let wizard_target = wizard
                                        .map(|(m, taps)| {
                                            m == Mode::Pads
                                                && device::WIZARD_PAD_ORDER[taps.min(3)] == pad
                                        })
                                        .unwrap_or(false);
                                    painter.rect_filled(
                                        pr,
                                        9.0,
                                        if held {
                                            pad_color(pad)
                                        } else if assigned.is_some() {
                                            lerp_color(PANEL2, pad_color(pad), 0.30)
                                        } else {
                                            Color32::from_rgb(52, 58, 68)
                                        },
                                    );
                                    if learn_target == Some(SetupTarget::Pad(pad)) || wizard_target {
                                        let pulse = 0.5
                                            + 0.5
                                                * (ui.ctx().input(|i| i.time) as f32 * 3.4).sin();
                                        painter.rect_stroke(
                                            pr.expand(2.5),
                                            11.0,
                                            Stroke::new(
                                                2.6_f32,
                                                alpha(ORANGE, (150.0 + 100.0 * pulse) as u8),
                                            ),
                                        );
                                        ui.ctx()
                                            .request_repaint_after(Duration::from_millis(90));
                                    } else if tested {
                                        painter.rect_stroke(
                                            pr,
                                            9.0,
                                            Stroke::new(2.0_f32, GREEN),
                                        );
                                    }
                                    painter.text(
                                        Pos2::new(pr.center().x, pr.center().y - 9.0),
                                        Align2::CENTER_CENTER,
                                        format!("{} · {}", pad + 1, lessons::pad_sound_name(pad)),
                                        FontId::proportional(12.0),
                                        if held { Color32::from_rgb(9, 13, 15) } else { TEXT },
                                    );
                                    painter.text(
                                        Pos2::new(pr.center().x, pr.center().y + 11.0),
                                        Align2::CENTER_CENTER,
                                        match assigned {
                                            Some(n) => format!("MIDI {n}"),
                                            None => "sin asignar".into(),
                                        },
                                        FontId::proportional(11.0),
                                        if held { Color32::from_rgb(9, 13, 15) } else { MUTED },
                                    );
                                    if step == 3
                                        && pointer_just_pressed_in(ui, pr).is_some()
                                    {
                                        action = Some(format!("learn-pad:{pad}"));
                                    }
                                }
                                // Piano del rango detectado.
                                let (mut lo, mut hi) = (
                                    assignment.key_low.unwrap_or(48),
                                    assignment.key_high.unwrap_or(72),
                                );
                                if hi - lo > 48 {
                                    lo = 36;
                                    hi = 84;
                                }
                                let piano = Rect::from_min_max(
                                    Pos2::new(rect.left() + 292.0, rect.top() + 30.0),
                                    Pos2::new(rect.right() - 4.0, rect.top() + 178.0),
                                );
                                let whites: Vec<u8> =
                                    (lo..=hi).filter(|n| !lessons::is_black(*n)).collect();
                                let white_w = piano.width() / whites.len().max(1) as f32;
                                let key_x = |note: u8| -> (f32, f32) {
                                    if lessons::is_black(note) {
                                        let prev = (lo..note)
                                            .filter(|n| !lessons::is_black(*n))
                                            .count();
                                        let cx = piano.left() + prev as f32 * white_w;
                                        (cx - white_w * 0.32, white_w * 0.64)
                                    } else {
                                        let idx =
                                            whites.iter().position(|&n| n == note).unwrap_or(0);
                                        (piano.left() + idx as f32 * white_w, white_w)
                                    }
                                };
                                painter.text(
                                    Pos2::new(piano.left(), rect.top() + 14.0),
                                    Align2::LEFT_CENTER,
                                    format!(
                                        "Teclas {} a {}{}",
                                        lessons::note_name(lo),
                                        lessons::note_name(hi),
                                        if assignment.transpose != 0 {
                                            format!(" · transposición {:+}", assignment.transpose)
                                        } else {
                                            String::new()
                                        }
                                    ),
                                    FontId::proportional(12.5),
                                    MUTED,
                                );
                                for &note in &whites {
                                    let (x, w) = key_x(note);
                                    let kr = Rect::from_min_size(
                                        Pos2::new(x + 0.7, piano.top()),
                                        Vec2::new(w - 1.4, piano.height()),
                                    );
                                    let lit = self.held_notes.contains(&note)
                                        || tested_notes.contains(&note);
                                    painter.rect_filled(
                                        kr,
                                        4.0,
                                        if self.held_notes.contains(&note) {
                                            accent()
                                        } else if lit {
                                            lerp_color(
                                                Color32::from_rgb(236, 234, 226),
                                                accent(),
                                                0.45,
                                            )
                                        } else {
                                            Color32::from_rgb(236, 234, 226)
                                        },
                                    );
                                    if note % 12 == 0 {
                                        painter.text(
                                            Pos2::new(kr.center().x, kr.bottom() - 11.0),
                                            Align2::CENTER_CENTER,
                                            lessons::note_name(note),
                                            FontId::proportional(10.5),
                                            Color32::from_rgb(90, 96, 106),
                                        );
                                    }
                                    if step == 3
                                        && pointer_just_pressed_in(ui, kr).is_some()
                                    {
                                        action = Some(format!("learn-key:{note}"));
                                    }
                                }
                                for note in lo..=hi {
                                    if !lessons::is_black(note) {
                                        continue;
                                    }
                                    let (x, w) = key_x(note);
                                    let kr = Rect::from_min_size(
                                        Pos2::new(x, piano.top()),
                                        Vec2::new(w, piano.height() * 0.62),
                                    );
                                    painter.rect_filled(
                                        kr,
                                        3.0,
                                        if self.held_notes.contains(&note) {
                                            ORANGE
                                        } else {
                                            Color32::from_rgb(24, 27, 33)
                                        },
                                    );
                                    if step == 3
                                        && pointer_just_pressed_in(ui, kr).is_some()
                                    {
                                        action = Some(format!("learn-key:{note}"));
                                    }
                                }
                                painter.text(
                                    Pos2::new(piano.left(), piano.bottom() + 18.0),
                                    Align2::LEFT_CENTER,
                                    format!(
                                        "Comprobados: {} pads · {} teclas",
                                        tested_pads.len(),
                                        tested_notes.len()
                                    ),
                                    FontId::proportional(12.5),
                                    MUTED,
                                );
                                ui.add_space(14.0);
                                ui.horizontal_wrapped(|ui| {
                                    if step == 2 {
                                        if primary_button(ui, "Todo coincide, guardar", GREEN, 260.0)
                                            .clicked()
                                        {
                                            action = Some("save".into());
                                        }
                                        if ghost_button(ui, "Algo no coincide: corregir", 260.0)
                                            .clicked()
                                        {
                                            action = Some("step3".into());
                                        }
                                    } else {
                                        if primary_button(ui, "Revisar y guardar", GREEN, 240.0)
                                            .clicked()
                                        {
                                            action = Some("step4".into());
                                        }
                                        if ghost_button(ui, "Volver a comprobar", 220.0).clicked() {
                                            action = Some("step2".into());
                                        }
                                    }
                                    if ghost_button(ui, "Volver a detectar", 200.0).clicked() {
                                        action = Some("redetect".into());
                                    }
                                });
                            }
                            _ => {
                                // Paso 4: resumen y guardar.
                                ui.label(
                                    egui::RichText::new(if saved {
                                        "Guardado: la próxima vez entrará ya asignado, sin repetir el proceso."
                                    } else {
                                        "Resumen de la asignación para este dispositivo:"
                                    })
                                    .size(16.0)
                                    .strong()
                                    .color(if saved { GREEN } else { TEXT }),
                                );
                                ui.add_space(12.0);
                                egui::Frame::none()
                                    .fill(PANEL2)
                                    .stroke(Stroke::new(1.0_f32, LINE))
                                    .rounding(14.0)
                                    .inner_margin(16.0)
                                    .show(ui, |ui| {
                                        ui.set_width(640.0);
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} · {} · {} pads asignados",
                                                assignment.model,
                                                assignment.layout,
                                                assignment.assigned_pads()
                                            ))
                                            .size(14.5)
                                            .color(TEXT),
                                        );
                                        ui.label(
                                            egui::RichText::new(match (
                                                assignment.key_low,
                                                assignment.key_high,
                                            ) {
                                                (Some(lo), Some(hi)) => format!(
                                                    "Teclas {} a {} · transposición {:+} semitonos · desfase {offset_ms:.0} ms",
                                                    lessons::note_name(lo),
                                                    lessons::note_name(hi),
                                                    assignment.transpose
                                                ),
                                                _ => format!("Desfase {offset_ms:.0} ms"),
                                            })
                                            .size(14.5)
                                            .color(TEXT),
                                        );
                                    });
                                ui.add_space(16.0);
                                ui.horizontal_wrapped(|ui| {
                                    if !saved {
                                        if primary_button(ui, "Guardar asignación", GREEN, 250.0)
                                            .clicked()
                                        {
                                            action = Some("save".into());
                                        }
                                        if ghost_button(ui, "Volver a comprobar", 220.0).clicked() {
                                            action = Some("step2".into());
                                        }
                                    } else {
                                        if primary_button(ui, "Calibrar latencia", accent(), 240.0)
                                            .clicked()
                                        {
                                            action = Some("calibrate".into());
                                        }
                                        if ghost_button(ui, "Cerrar", 160.0).clicked() {
                                            action = Some("close".into());
                                        }
                                    }
                                });
                            }
                        }
                    });
            });

        match action.as_deref() {
            Some("close") => self.device_setup = None,
            Some("step2") => {
                if let Some(s) = &mut self.device_setup {
                    s.step = 2;
                    s.learn_target = None;
                }
            }
            Some("step3") => {
                if let Some(s) = &mut self.device_setup {
                    s.step = 3;
                }
            }
            Some("step4") => {
                if let Some(s) = &mut self.device_setup {
                    s.step = 4;
                    s.learn_target = None;
                }
            }
            Some("redetect") => {
                if let Some(s) = &mut self.device_setup {
                    s.detected = device::detect(&s.device_name);
                    s.assignment = s.detected.assignment.clone();
                    s.tested_pads.clear();
                    s.tested_notes.clear();
                    s.learn_target = None;
                    s.wizard = None;
                    s.saved = false;
                    s.step = 1;
                    s.message = Some("Detección repetida: revisa la propuesta.".into());
                }
            }
            Some("wizard-pads") => {
                if let Some(s) = &mut self.device_setup {
                    s.wizard = Some(WizardState { mode: Mode::Pads, taps: Vec::new() });
                    s.step = 2;
                }
            }
            Some("wizard-keys") => {
                if let Some(s) = &mut self.device_setup {
                    s.wizard = Some(WizardState { mode: Mode::Keys, taps: Vec::new() });
                    s.step = 2;
                }
            }
            Some("wizard-cancel") => {
                if let Some(s) = &mut self.device_setup {
                    s.wizard = None;
                }
            }
            Some("save") => {
                let mut saved_name: Option<String> = None;
                if let Some(s) = &mut self.device_setup {
                    s.assignment.confirmed = true;
                    let name = s.device_name.clone();
                    let assignment = s.assignment.clone();
                    if assignment.assigned_pads() > 0 {
                        self.profile.pad_map = assignment.pad_map;
                    }
                    self.profile.device_maps.insert(name.clone(), assignment);
                    s.saved = true;
                    s.step = 4;
                    s.learn_target = None;
                    saved_name = Some(name);
                }
                if let Some(name) = saved_name {
                    self.save_profile();
                    self.status_msg = Some(format!(
                        "Asignación guardada para {name}: entrará ya asignado la próxima vez."
                    ));
                }
            }
            Some("calibrate") => {
                self.device_setup = None;
                self.start_calibration(Some(device_name));
            }
            Some(other) => {
                if let Some(pad) = other.strip_prefix("learn-pad:") {
                    if let Ok(pad) = pad.parse::<u8>() {
                        if let Some(s) = &mut self.device_setup {
                            s.learn_target = Some(SetupTarget::Pad(pad));
                        }
                    }
                } else if let Some(note) = other.strip_prefix("learn-key:") {
                    if let Ok(note) = note.parse::<u8>() {
                        if let Some(s) = &mut self.device_setup {
                            s.learn_target = Some(SetupTarget::Key(note));
                        }
                    }
                }
            }
            None => {}
        }
    }

    /// Modal del asistente de calibración de latencia.
    fn calibration_modal(&mut self, ctx: &egui::Context) {
        let Some(cal) = &self.calibration else { return };
        let source_device = cal.source_device.clone();
        let phase = cal.phase;
        let taps = cal.session.taps();
        let estimate = cal.estimate;
        let verify_results = cal.verify_results.clone();
        let saved_ms = cal.saved_ms;
        let message = cal.message.clone();
        let started = match phase {
            CalibPhase::Listening => cal.started,
            CalibPhase::Verify => cal.verify_started,
            _ => None,
        };
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.calibration = None;
            return;
        }
        let screen = ctx.screen_rect();
        let mut close = false;
        egui::Area::new(egui::Id::new("calib-dim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter_at(rect).rect_filled(rect, 0.0, Color32::from_black_alpha(175));
                if resp.clicked() {
                    close = true;
                }
            });
        if close {
            self.calibration = None;
            return;
        }
        let current_offset = match &source_device {
            Some(name) => self.profile.settings.offset_for_device(Some(name)),
            None => self.profile.settings.offset_for_keyboard(),
        };
        let source_label = self
            .calibration
            .as_ref()
            .map(|c| c.source_label())
            .unwrap_or_default();
        let mut action: Option<String> = None;
        let mut proposed = self.calibration.as_ref().map(|c| c.proposed_ms).unwrap_or(0.0);
        let mut proposed_changed = false;
        egui::Window::new("Calibrar latencia")
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(640.0)
            .max_height(screen.height() - 30.0)
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .rounding(20.0)
                    .inner_margin(24.0)
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 16.0),
                        blur: 40.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(150),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(592.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("Calibrar latencia")
                                .size(23.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "Latencia mínima + calibración para {source_label}"
                            ))
                            .size(13.5)
                            .color(MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(rect, 10.0, PANEL2);
                        draw_icon(
                            &painter,
                            Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
                            "x",
                            MUTED,
                        );
                        if resp.clicked() {
                            action = Some("close".into());
                        }
                    });
                });
                ui.add_space(14.0);
                if let Some(msg) = &message {
                    egui::Frame::none()
                        .fill(alpha(ORANGE, 24))
                        .stroke(Stroke::new(1.0_f32, alpha(ORANGE, 120)))
                        .rounding(12.0)
                        .inner_margin(11.0)
                        .show(ui, |ui| {
                            ui.set_width(568.0);
                            ui.label(egui::RichText::new(msg).size(13.5).color(TEXT));
                        });
                    ui.add_space(12.0);
                }

                // Pulso visual sincronizado con el clic.
                let pulse_ui = |ui: &mut egui::Ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(592.0, 118.0), Sense::hover());
                    let painter = ui.painter_at(rect);
                    let c = rect.center();
                    let frac = started
                        .map(|t| {
                            (t.elapsed().as_secs_f32() * 1000.0 / CALIB_INTERVAL_MS).fract()
                        })
                        .unwrap_or(0.0);
                    let pulse = (1.0f32 - frac).powf(2.0);
                    painter.circle_filled(c, 34.0 + pulse * 16.0, alpha(accent(), 50));
                    painter.circle_filled(c, 30.0 + pulse * 8.0, accent());
                    painter.circle_stroke(
                        c,
                        44.0 + frac * 26.0,
                        Stroke::new(2.0_f32, alpha(accent(), (160.0 * (1.0 - frac)) as u8)),
                    );
                    ui.ctx().request_repaint();
                };

                match phase {
                    CalibPhase::Intro => {
                        ui.label(
                            egui::RichText::new(
                                "Sonará un clic regular a 100 BPM. Tras 4 clics de cuenta atrás, \
                                 toca con cada clic (10 veces) usando la misma tecla, pad o tecla \
                                 del ordenador que usas para jugar. Medimos el desfase de tu cadena \
                                 (instrumento, sistema y pantalla), descartamos los toques despistados \
                                 y te proponemos un offset. Después lo verificas antes de guardar.",
                            )
                            .size(14.5)
                            .color(TEXT),
                        );
                        ui.add_space(12.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "Desfase actual: {current_offset:.0} ms{}",
                                match self.audio.buffer_ms() {
                                    Some(ms) => format!(" · buffer de audio {ms:.1} ms"),
                                    None => String::new(),
                                }
                            ))
                            .size(13.5)
                            .color(MUTED),
                        );
                        ui.add_space(18.0);
                        if primary_button(ui, "Empezar: tocar al clic", accent(), 300.0).clicked() {
                            action = Some("start".into());
                        }
                    }
                    CalibPhase::Listening => {
                        pulse_ui(ui);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new(if taps == 0 {
                                    "Escucha la cuenta atrás… y toca justo con cada clic"
                                } else {
                                    "¡Eso es! Sigue tocando con cada clic"
                                })
                                .size(17.0)
                                .strong()
                                .color(TEXT),
                            );
                            ui.add_space(8.0);
                            progress_bar(
                                ui,
                                taps as f32 / CALIB_TARGET_TAPS as f32,
                                380.0,
                                accent(),
                                10.0,
                            );
                            ui.label(
                                egui::RichText::new(format!("{taps} de {CALIB_TARGET_TAPS} toques"))
                                    .size(13.5)
                                    .color(MUTED),
                            );
                            if source_device.is_none() {
                                ui.add_space(14.0);
                                if primary_button(ui, "Tocar (o pulsa Espacio)", ORANGE, 280.0)
                                    .clicked()
                                {
                                    action = Some("tap".into());
                                }
                            }
                            ui.add_space(12.0);
                            if ghost_button(ui, "Cancelar", 180.0).clicked() {
                                action = Some("close".into());
                            }
                        });
                    }
                    CalibPhase::Review => {
                        if let Some(est) = estimate {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Tu cadena tarda unos {:.0} ms en registrar el golpe.",
                                    est.offset_ms
                                ))
                                .size(18.0)
                                .strong()
                                .color(TEXT),
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} toques válidos, {} descartados por despiste · dispersión ±{:.0} ms",
                                    est.used, est.discarded, est.spread_ms
                                ))
                                .size(13.5)
                                .color(MUTED),
                            );
                        }
                        ui.add_space(16.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new("Desfase propuesto (ajuste fino)")
                                    .size(14.0)
                                    .color(TEXT),
                            );
                            if ui
                                .add(egui::Slider::new(&mut proposed, -200.0..=200.0).suffix(" ms"))
                                .changed()
                            {
                                proposed_changed = true;
                            }
                        });
                        ui.add_space(18.0);
                        ui.horizontal_wrapped(|ui| {
                            if primary_button(ui, "Verificar tocando", accent(), 240.0).clicked() {
                                action = Some("verify".into());
                            }
                            if ghost_button(ui, "Guardar sin verificar", 230.0).clicked() {
                                action = Some("save".into());
                            }
                            if ghost_button(ui, "Repetir medición", 200.0).clicked() {
                                action = Some("start".into());
                            }
                        });
                    }
                    CalibPhase::Verify => {
                        pulse_ui(ui);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new(
                                    "Verificación: toca con cada clic y mira el juicio ya corregido",
                                )
                                .size(16.0)
                                .strong()
                                .color(TEXT),
                            );
                            if let Some((delta, judgement)) = verify_results.last() {
                                let (label, color) = match judgement {
                                    Judgement::Perfect => ("¡Perfecto!", GREEN),
                                    Judgement::Early => ("Adelantado", ORANGE),
                                    Judgement::Late => ("Tarde", PURPLE),
                                    Judgement::Miss => ("Fallo", RED),
                                };
                                ui.label(
                                    egui::RichText::new(format!("{label}  {delta:+.0} ms"))
                                        .size(30.0)
                                        .strong()
                                        .color(color),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new("Escucha la cuenta atrás…")
                                        .size(15.0)
                                        .color(MUTED),
                                );
                            }
                        });
                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            for (delta, judgement) in &verify_results {
                                tag(
                                    ui,
                                    &format!("{delta:+.0} ms"),
                                    judgement_color(*judgement),
                                );
                            }
                        });
                        ui.add_space(14.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new("Desfase")
                                    .size(14.0)
                                    .color(TEXT),
                            );
                            if ui
                                .add(egui::Slider::new(&mut proposed, -200.0..=200.0).suffix(" ms"))
                                .changed()
                            {
                                proposed_changed = true;
                            }
                        });
                        ui.add_space(16.0);
                        ui.horizontal_wrapped(|ui| {
                            if primary_button(
                                ui,
                                if verify_results.len() >= 4 {
                                    "Guardar desfase"
                                } else {
                                    "Toca al menos 4 veces para guardar"
                                },
                                GREEN,
                                320.0,
                            )
                            .clicked()
                                && verify_results.len() >= 4
                            {
                                action = Some("save".into());
                            }
                            if ghost_button(ui, "Repetir verificación", 220.0).clicked() {
                                action = Some("verify".into());
                            }
                            if ghost_button(ui, "Volver", 140.0).clicked() {
                                action = Some("review".into());
                            }
                        });
                        if source_device.is_none() {
                            ui.add_space(10.0);
                            if primary_button(ui, "Tocar (o pulsa Espacio)", ORANGE, 280.0).clicked()
                            {
                                action = Some("tap".into());
                            }
                        }
                    }
                    CalibPhase::Done => {
                        ui.vertical_centered(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                            let painter = ui.painter_at(rect);
                            painter.circle_filled(rect.center(), 30.0, alpha(GREEN, 40));
                            draw_icon(
                                &painter,
                                Rect::from_center_size(rect.center(), Vec2::splat(36.0)),
                                "check",
                                GREEN,
                            );
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "Desfase guardado: {:.0} ms",
                                    saved_ms.unwrap_or(proposed)
                                ))
                                .size(22.0)
                                .strong()
                                .color(TEXT),
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "Se aplicará a cada golpe de {source_label}. Si cambias de instrumento, calibra el suyo: cada uno guarda el propio."
                                ))
                                .size(14.0)
                                .color(MUTED),
                            );
                            ui.add_space(18.0);
                            ui.horizontal(|ui| {
                                if primary_button(ui, "Cerrar", accent(), 200.0).clicked() {
                                    action = Some("close".into());
                                }
                                if ghost_button(ui, "Calibrar otra vez", 220.0).clicked() {
                                    action = Some("start".into());
                                }
                            });
                        });
                    }
                }
            });

        if proposed_changed {
            if let Some(cal) = &mut self.calibration {
                cal.proposed_ms = latency::clamp_offset(proposed);
                if cal.phase == CalibPhase::Verify {
                    // Los juicios anteriores ya no valen con el nuevo offset.
                    cal.verify_results.clear();
                    cal.verify_session = TapSession::new(CALIB_INTERVAL_MS, CALIB_COUNT_IN);
                    cal.verify_started = Some(Instant::now());
                    cal.verify_last_click = i32::MIN;
                }
            }
        }
        match action.as_deref() {
            Some("close") => self.calibration = None,
            Some("start") => {
                if let Some(cal) = &mut self.calibration {
                    cal.session = TapSession::new(CALIB_INTERVAL_MS, CALIB_COUNT_IN);
                    cal.started = Some(Instant::now());
                    cal.last_click_beat = i32::MIN;
                    cal.estimate = None;
                    cal.verify_results.clear();
                    cal.message = None;
                    cal.phase = CalibPhase::Listening;
                }
            }
            Some("verify") => {
                if let Some(cal) = &mut self.calibration {
                    cal.verify_session = TapSession::new(CALIB_INTERVAL_MS, CALIB_COUNT_IN);
                    cal.verify_started = Some(Instant::now());
                    cal.verify_last_click = i32::MIN;
                    cal.verify_results.clear();
                    cal.phase = CalibPhase::Verify;
                }
            }
            Some("review") => {
                if let Some(cal) = &mut self.calibration {
                    cal.phase = CalibPhase::Review;
                }
            }
            Some("tap") => self.calib_tap(Instant::now()),
            Some("save") => {
                let proposed = self
                    .calibration
                    .as_ref()
                    .map(|c| c.proposed_ms)
                    .unwrap_or(0.0);
                match &source_device {
                    Some(name) => self.profile.settings.set_device_offset(name, proposed),
                    None => self.profile.settings.set_keyboard_offset(proposed),
                }
                self.save_profile();
                if let Some(cal) = &mut self.calibration {
                    cal.saved_ms = Some(latency::clamp_offset(proposed));
                    cal.phase = CalibPhase::Done;
                }
                self.status_msg = Some(format!(
                    "Calibración guardada: desfase {proposed:.0} ms para {source_label}."
                ));
            }
            _ => {}
        }
    }


}

// ---------- reproductor ----------


/// Objetivos usados en el paso, en orden de primera aparición.
fn used_targets(g: &Game) -> Vec<u8> {
    let mut used: Vec<u8> = Vec::new();
    for e in &g.lesson.events {
        // En Set Loop solo los objetivos de la sección.
        if g.loop_range.map(|lr| lr.contains_beat(e.beat)).unwrap_or(true)
            && !used.contains(&e.target)
        {
            used.push(e.target);
        }
    }
    used
}

/// Guía de dedos: (objetivo, mano 0=izquierda/1=derecha, dedo 1=índice…).
/// Pads: se alternan manos empezando por los índices (kick con el índice
/// izquierdo, el siguiente sonido con el índice derecho, etc.).
/// Keys: mano según la nota (grave izquierda, aguda derecha) y dedo por
/// orden dentro de cada mano.
fn finger_guide(used: &[u8], mode: Mode) -> Vec<(u8, u8, u8)> {
    match mode {
        Mode::Pads => used
            .iter()
            .enumerate()
            .map(|(i, target)| {
                let hand = (i % 2) as u8;
                let finger = (i / 2 + 1).min(4) as u8;
                (*target, hand, finger)
            })
            .collect(),
        Mode::Keys => {
            let mut sorted = used.to_vec();
            sorted.sort_unstable();
            let mut counters = [0u8; 2];
            sorted
                .iter()
                .map(|note| {
                    let hand = if *note < 60 { 0 } else { 1 };
                    counters[hand as usize] += 1;
                    let finger = counters[hand as usize].min(4);
                    (*note, hand, finger)
                })
                .collect()
        }
    }
}

/// Posición (columna, fila) de un pad en pantalla, con espejo opcional.
fn pad_display_pos(pad: u8, flip: bool) -> (u8, u8) {
    let (col, row) = (pad % 4, pad / 4);
    (if flip { 3 - col } else { col }, row)
}

/// Mano esquemática con dedos numerados; los dedos usados van en el color
/// de su pad/tecla. `base` es el centro de la muñeca.
fn draw_hand(
    painter: &egui::Painter,
    base: Pos2,
    scale: f32,
    right_hand: bool,
    highlights: &[(u8, Color32)],
) {
    let grey = Color32::from_rgb(96, 103, 114);
    let dir = if right_hand { 1.0 } else { -1.0 };
    // Palma.
    let palm = Rect::from_center_size(
        Pos2::new(base.x, base.y - 26.0 * scale),
        Vec2::new(76.0 * scale, 58.0 * scale),
    );
    painter.rect_filled(palm, 22.0 * scale, grey);
    // Dedos 1..4 (índice..meñique): x desde el pulgar hacia fuera.
    let lengths = [46.0f32, 56.0, 50.0, 36.0];
    for finger in 1..=4u8 {
        let i = (finger - 1) as usize;
        // Índice junto al pulgar (lado interior), meñique fuera.
        let x = base.x - dir * (24.0 - i as f32 * 16.0) * scale;
        let top = Pos2::new(x, base.y - (44.0 + lengths[i]) * scale);
        let bottom = Pos2::new(x, base.y - 36.0 * scale);
        let color = highlights
            .iter()
            .find(|(f, _)| *f == finger)
            .map(|(_, c)| *c)
            .unwrap_or(grey);
        painter.line_segment([bottom, top], Stroke::new(13.0 * scale, color));
        painter.circle_filled(top, 6.5 * scale, color);
        painter.circle_filled(bottom, 6.5 * scale, color);
        if highlights.iter().any(|(f, _)| *f == finger) {
            painter.text(
                Pos2::new(top.x, top.y - 13.0 * scale),
                Align2::CENTER_CENTER,
                finger.to_string(),
                FontId::proportional(14.0 * scale),
                color,
            );
        }
    }
    // Pulgar, en diagonal hacia dentro.
    let thumb_base = Pos2::new(base.x - dir * 30.0 * scale, base.y - 26.0 * scale);
    let thumb_tip = Pos2::new(base.x - dir * 52.0 * scale, base.y - 62.0 * scale);
    painter.line_segment([thumb_base, thumb_tip], Stroke::new(13.0 * scale, grey));
    painter.circle_filled(thumb_tip, 6.5 * scale, grey);
}

const KEY_ROW: [(Key, i32, &str); 13] = [
    (Key::A, 0, "A"), (Key::W, 1, "W"), (Key::S, 2, "S"), (Key::E, 3, "E"),
    (Key::D, 4, "D"), (Key::F, 5, "F"), (Key::T, 6, "T"), (Key::G, 7, "G"),
    (Key::Y, 8, "Y"), (Key::H, 9, "H"), (Key::U, 10, "U"), (Key::J, 11, "J"),
    (Key::K, 12, "K"),
];

const PAD_KEYS: [(Key, &str); 16] = [
    (Key::Num1, "1"), (Key::Num2, "2"), (Key::Num3, "3"), (Key::Num4, "4"),
    (Key::Q, "Q"), (Key::W, "W"), (Key::E, "E"), (Key::R, "R"),
    (Key::A, "A"), (Key::S, "S"), (Key::D, "D"), (Key::F, "F"),
    (Key::Z, "Z"), (Key::X, "X"), (Key::C, "C"), (Key::V, "V"),
];

fn pad_color(pad: u8) -> Color32 {
    sound_color(lessons::pad_sound(pad))
}

/// ¿Se acaba de pulsar el ratón dentro de este rectángulo? (respuesta inmediata,
/// sin esperar a soltar como hace `clicked`).
fn pointer_just_pressed_in(ui: &egui::Ui, rect: Rect) -> Option<Pos2> {
    ui.ctx().input(|i| {
        if i.pointer.primary_pressed() {
            i.pointer.interact_pos().filter(|p| rect.contains(*p))
        } else {
            None
        }
    })
}

impl RitmiaApp {
    fn game_keyboard(&mut self, ctx: &egui::Context) {
        if self.show_instrument || self.calibration.is_some() || self.device_setup.is_some() {
            return;
        }
        let Some(mode) = self.game.as_ref().map(|g| g.lesson.mode) else { return };
        if self.game.as_ref().map(|g| g.phase) == Some(Phase::Position) {
            if ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)) {
                self.begin_from_position();
            } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.exit_game(mode);
            }
            return;
        }
        let mut inputs: Vec<(Key, u8, bool)> = Vec::new();
        let mut octave_delta = 0i32;
        // Instante del evento de teclado (egui no da timestamp por tecla:
        // se fecha al procesar el evento, antes de cualquier dibujo).
        let event_at = Instant::now();
        ctx.input(|i| {
            match mode {
                Mode::Keys => {
                    for (key, semis, _) in KEY_ROW {
                        if i.key_pressed(key) {
                            inputs.push((key, (self.octave_base as i32 + semis) as u8, true));
                        }
                        if i.key_released(key) {
                            // La nota que se disparó, no la de la octava
                            // actual si cambió con Z/X manteniendo.
                            let note = self
                                .kb_held
                                .get(&key)
                                .copied()
                                .unwrap_or((self.octave_base as i32 + semis) as u8);
                            inputs.push((key, note, false));
                        }
                    }
                    if i.key_pressed(Key::Z) {
                        octave_delta = -12;
                    }
                    if i.key_pressed(Key::X) {
                        octave_delta = 12;
                    }
                }
                Mode::Pads => {
                    for (pad, (key, _)) in PAD_KEYS.iter().enumerate() {
                        // Distribución en espejo: la tecla de la posición
                        // espejo golpea el pad lógico.
                        let logical = if self.profile.settings.pad_flip {
                            (pad / 4 * 4 + (3 - pad % 4)) as u8
                        } else {
                            pad as u8
                        };
                        if i.key_pressed(*key) {
                            inputs.push((*key, logical, true));
                        }
                        if i.key_released(*key) {
                            let pad = self.kb_held.get(key).copied().unwrap_or(logical);
                            inputs.push((*key, pad, false));
                        }
                    }
                }
            }
        });
        if octave_delta != 0 {
            self.octave_base = (self.octave_base as i32 + octave_delta).clamp(36, 60) as u8;
            self.status_msg = Some(format!("Fila A–K ahora desde {}", lessons::note_name(self.octave_base)));
        }
        for (key, target, pressed) in inputs {
            if pressed {
                self.kb_held.insert(key, target);
                self.handle_input(mode, target, 105, event_at, InputSource::KeyboardMouse);
            } else {
                self.kb_held.remove(&key);
                self.release_input(mode, target, event_at);
            }
        }
        let (esc, pause_key, restart_key, enter) = ctx.input(|i| {
            (
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Space) || i.key_pressed(Key::P),
                // En Pads la R es un pad: reiniciar con Retroceso.
                if mode == Mode::Keys { i.key_pressed(Key::R) } else { i.key_pressed(Key::Backspace) },
                i.key_pressed(Key::Enter),
            )
        });
        if esc {
            let mode = self.game.as_ref().map(|g| g.lesson.mode).unwrap_or(Mode::Keys);
            self.exit_game(mode);
        } else if pause_key || enter {
            if let Some(g) = &mut self.game {
                match g.phase {
                    Phase::Paused => g.resume(),
                    Phase::PreviewDone => g.restart(false),
                    _ if pause_key => g.pause(),
                    _ => {}
                }
            }
        } else if restart_key {
            if let Some(g) = &mut self.game {
                let preview = g.is_preview_context();
                g.restart(preview);
            }
        }
    }


    /// Sale de «Escucha y posición» y empieza (a tocar o vista previa).
    fn begin_from_position(&mut self) {
        self.listen = None;
        if let Some(g) = &mut self.game {
            let preview = g.start_preview;
            g.restart(preview);
        }
    }

    /// Reproduce el patrón del paso iluminando cada pad/tecla al sonar.
    fn start_listen(&mut self) {
        if let Some(g) = &self.game {
            // Solo la sección en Set Loop, y desde su inicio (antes una
            // sección del compás 5 tardaba 16 pulsos de silencio en sonar).
            let start = g.start_beat();
            let mut events: Vec<(f32, u8)> = g
                .lesson
                .events
                .iter()
                .filter(|e| g.loop_range.map(|lr| lr.contains_beat(e.beat)).unwrap_or(true))
                .map(|e| (e.beat - start, e.target))
                .collect();
            events.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            self.listen = Some(ListenState {
                started: Instant::now(),
                bpm: g.current_bpm(),
                mode: g.lesson.mode,
                events,
                next: 0,
                current: None,
            });
        }
    }

    fn listen_tick(&mut self, ctx: &egui::Context) {
        let mut sounds: Vec<(Mode, u8)> = Vec::new();
        let mut done = false;
        if let Some(listen) = &mut self.listen {
            let beats = listen.started.elapsed().as_secs_f32() * listen.bpm / 60.0;
            while listen.next < listen.events.len() && listen.events[listen.next].0 <= beats {
                let target = listen.events[listen.next].1;
                sounds.push((listen.mode, target));
                listen.current = Some((target, Instant::now()));
                listen.next += 1;
            }
            let last_beat = listen.events.last().map(|e| e.0).unwrap_or(0.0);
            if beats > last_beat + 1.0 {
                done = true;
            }
            ctx.request_repaint();
        }
        for (mode, target) in sounds {
            match mode {
                Mode::Keys => self.audio.piano(target, 100),
                Mode::Pads => self.audio.drum(target, 115),
            }
        }
        if done {
            self.listen = None;
        }
    }

    /// Pantalla previa: solo los pads/teclas del paso encendidos, manos
    /// guía con el dedo de cada uno y botón para escuchar el patrón.
    fn position_screen(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let width = ui.available_width();
        let (title, mode, step, used, bpm) = {
            let g = self.game.as_ref().unwrap();
            (
                g.display_title.clone(),
                g.lesson.mode,
                g.step,
                used_targets(g),
                g.current_bpm(),
            )
        };
        let flip = self.profile.settings.pad_flip;
        let fingers = finger_guide(&used, mode);
        let listening = self.listen.as_ref().and_then(|l| l.current);
        let today_min = self
            .profile
            .practice_secs
            .get(&profile::today().to_string())
            .copied()
            .unwrap_or(0) as f32
            / 60.0;

        // Cabecera: lección/paso + tiempo de hoy, en columnas de ancho
        // fijo para que el título nunca se solape con la barra de hoy
        // (antes el título largo empujaba el bloque derecho encima).
        let today_w = 220.0f32.min(width * 0.32);
        let title_w = (width - today_w - 24.0).max(180.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(title_w);
                // Título en una línea, recortado con … si no cabe entero.
                let max_chars = (title_w / 13.5) as usize;
                ui.label(
                    egui::RichText::new(truncate(&title, max_chars.max(12)))
                        .size(19.0)
                        .strong()
                        .color(TEXT),
                )
                .on_hover_text(&title);
                ui.label(
                    egui::RichText::new(if step < 4 {
                        format!("Paso {step} de 4 · {bpm:.0} BPM")
                    } else {
                        format!("Lección completa · {bpm:.0} BPM")
                    })
                    .size(13.5)
                    .color(MUTED),
                );
            });
            ui.add_space(24.0);
            ui.vertical(|ui| {
                ui.set_width(today_w);
                ui.label(
                    egui::RichText::new(format!("Hoy llevas {today_min:.1} min"))
                        .size(15.0)
                        .strong()
                        .color(accent()),
                );
                ui.add_space(4.0);
                progress_bar(
                    ui,
                    (today_min / self.profile.settings.daily_goal_min.max(1.0)).clamp(0.0, 1.0),
                    today_w,
                    accent(),
                    7.0,
                );
            });
        });
        ui.add_space(14.0);

        let mut action: Option<&str> = None;
        ui.horizontal_top(|ui| {
            // Rejilla / piano + manos guía.
            ui.vertical(|ui| {
                ui.set_width((width - 292.0).max(320.0));
                let avail_w = ui.available_width();
                let canvas_h = (ui.available_height() - 128.0).clamp(260.0, 560.0);
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(avail_w, canvas_h), Sense::hover());
                let painter = ui.painter_at(rect);
                canvas_background(&painter, rect, genre_color(
                    self.game.as_ref().map(|g| g.lesson.genre).unwrap_or(""),
                ));
                match mode {
                    Mode::Pads => {
                        let cell = ((rect.width() - 60.0) / 4.0)
                            .min((rect.height() - 40.0) / 4.0)
                            .min(118.0);
                        let grid_w = cell * 4.0 + 30.0;
                        let grid_h = cell * 4.0 + 30.0;
                        let origin = Pos2::new(
                            rect.center().x - grid_w / 2.0,
                            rect.center().y - grid_h / 2.0,
                        );
                        for pad in 0..16u8 {
                            let (col, row) = pad_display_pos(pad, flip);
                            let pr = Rect::from_min_size(
                                Pos2::new(
                                    origin.x + col as f32 * (cell + 10.0),
                                    origin.y + row as f32 * (cell + 10.0),
                                ),
                                Vec2::splat(cell),
                            );
                            let is_used = used.contains(&pad);
                            let color = pad_color(pad);
                            let sounding = listening
                                .map(|(t, at)| t == pad && at.elapsed() < Duration::from_millis(420))
                                .unwrap_or(false);
                            if is_used {
                                painter.rect_filled(pr, 5.0, color);
                                painter.text(
                                    Pos2::new(pr.left() + 10.0, pr.top() + 14.0),
                                    Align2::LEFT_CENTER,
                                    lessons::pad_sound_name(pad).to_uppercase(),
                                    FontId::proportional(13.0),
                                    Color32::from_rgb(9, 13, 15),
                                );
                                if let Some((_, _, finger)) =
                                    fingers.iter().find(|(t, _, _)| *t == pad)
                                {
                                    painter.text(
                                        Pos2::new(pr.right() - 12.0, pr.bottom() - 14.0),
                                        Align2::CENTER_CENTER,
                                        finger.to_string(),
                                        FontId::proportional(17.0),
                                        Color32::from_rgb(9, 13, 15),
                                    );
                                }
                                painter.text(
                                    Pos2::new(pr.left() + 10.0, pr.bottom() - 14.0),
                                    Align2::LEFT_CENTER,
                                    format!("Pad {}", pad + 1),
                                    FontId::proportional(11.5),
                                    alpha(Color32::from_rgb(9, 13, 15), 200),
                                );
                            } else {
                                painter.rect_filled(
                                    pr,
                                    5.0,
                                    Color32::from_rgb(108, 108, 112),
                                );
                                painter.rect_filled(
                                    Rect::from_min_max(
                                        Pos2::new(pr.left(), pr.bottom() - 7.0),
                                        pr.max,
                                    ),
                                    4.0,
                                    alpha(Color32::BLACK, 36),
                                );
                            }
                            if sounding || self.held_pads.contains(&pad) {
                                painter.rect_stroke(
                                    pr.expand(3.0),
                                    10.0,
                                    Stroke::new(3.0_f32, Color32::WHITE),
                                );
                            }
                        }
                    }
                    Mode::Keys => {
                        let piano = Rect::from_min_max(
                            Pos2::new(rect.left() + 26.0, rect.top() + 54.0),
                            Pos2::new(rect.right() - 26.0, rect.bottom() - 54.0),
                        );
                        let whites: Vec<u8> = (lessons::KEYS_LOW..=72)
                            .filter(|n| !lessons::is_black(*n))
                            .collect();
                        let white_w = piano.width() / whites.len() as f32;
                        let key_x = |note: u8| -> (f32, f32) {
                            if lessons::is_black(note) {
                                let prev = (lessons::KEYS_LOW..note)
                                    .filter(|n| !lessons::is_black(*n))
                                    .count();
                                let cx = piano.left() + prev as f32 * white_w;
                                (cx - white_w * 0.32, white_w * 0.64)
                            } else {
                                let idx = whites.iter().position(|&n| n == note).unwrap_or(0);
                                (piano.left() + idx as f32 * white_w, white_w)
                            }
                        };
                        for &note in &whites {
                            let (x, w) = key_x(note);
                            let kr = Rect::from_min_size(
                                Pos2::new(x + 1.0, piano.top()),
                                Vec2::new(w - 2.0, piano.height()),
                            );
                            let is_used = used.contains(&note);
                            painter.rect_filled(
                                kr,
                                6.0,
                                if is_used {
                                    accent()
                                } else {
                                    Color32::from_rgb(205, 207, 210)
                                },
                            );
                            if is_used {
                                painter.text(
                                    Pos2::new(kr.center().x, kr.bottom() - 34.0),
                                    Align2::CENTER_CENTER,
                                    lessons::note_name(note),
                                    FontId::proportional(13.0),
                                    Color32::from_rgb(9, 13, 15),
                                );
                                if let Some((_, _, finger)) =
                                    fingers.iter().find(|(t, _, _)| *t == note)
                                {
                                    painter.circle_filled(
                                        Pos2::new(kr.center().x, kr.bottom() - 14.0),
                                        10.0,
                                        Color32::from_rgb(9, 13, 15),
                                    );
                                    painter.text(
                                        Pos2::new(kr.center().x, kr.bottom() - 14.0),
                                        Align2::CENTER_CENTER,
                                        finger.to_string(),
                                        FontId::proportional(12.0),
                                        accent(),
                                    );
                                }
                            }
                        }
                        for note in lessons::KEYS_LOW..=72u8 {
                            if !lessons::is_black(note) {
                                continue;
                            }
                            let (x, w) = key_x(note);
                            let kr = Rect::from_min_size(
                                Pos2::new(x, piano.top()),
                                Vec2::new(w, piano.height() * 0.62),
                            );
                            let is_used = used.contains(&note);
                            painter.rect_filled(
                                kr,
                                5.0,
                                if is_used { ORANGE } else { Color32::from_rgb(52, 56, 64) },
                            );
                            if is_used {
                                if let Some((_, _, finger)) =
                                    fingers.iter().find(|(t, _, _)| *t == note)
                                {
                                    painter.text(
                                        Pos2::new(kr.center().x, kr.bottom() - 13.0),
                                        Align2::CENTER_CENTER,
                                        finger.to_string(),
                                        FontId::proportional(13.0),
                                        Color32::from_rgb(9, 13, 15),
                                    );
                                }
                            }
                        }
                    }
                }

                // Manos guía con el dedo de cada pad/tecla en su color.
                ui.add_space(8.0);
                let (hands_rect, _) =
                    ui.allocate_exact_size(Vec2::new(avail_w, 104.0), Sense::hover());
                let painter = ui.painter_at(hands_rect);
                for hand in 0..2u8 {
                    let highlights: Vec<(u8, Color32)> = fingers
                        .iter()
                        .filter(|(_, h, _)| *h == hand)
                        .map(|(target, _, finger)| {
                            let color = match mode {
                                Mode::Pads => pad_color(*target),
                                Mode::Keys => {
                                    if lessons::is_black(*target) { ORANGE } else { accent() }
                                }
                            };
                            (*finger, color)
                        })
                        .collect();
                    let cx = hands_rect.center().x + if hand == 0 { -120.0 } else { 120.0 };
                    draw_hand(
                        &painter,
                        Pos2::new(cx, hands_rect.bottom() - 24.0),
                        0.92,
                        hand == 1,
                        &highlights,
                    );
                    painter.text(
                        Pos2::new(cx, hands_rect.bottom() - 8.0),
                        Align2::CENTER_CENTER,
                        if hand == 0 { "Mano izquierda" } else { "Mano derecha" },
                        FontId::proportional(11.5),
                        MUTED,
                    );
                }
                painter.text(
                    Pos2::new(hands_rect.right() - 6.0, hands_rect.top() + 10.0),
                    Align2::RIGHT_CENTER,
                    "Dedo 1 = índice · 2 = corazón · 3 = anular · 4 = meñique",
                    FontId::proportional(11.5),
                    alpha(MUTED, 200),
                );
            });
            ui.add_space(18.0);
            // Panel derecho: pasos y acciones.
            ui.vertical(|ui| {
                ui.set_width(248.0);
                ui.label(
                    egui::RichText::new("Escucha y posición")
                        .size(21.0)
                        .strong()
                        .color(ORANGE),
                );
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(match mode {
                        Mode::Pads => format!(
                            "En este paso solo usas {} pad(s), encendidos en su color. \
                             Coloca los dedos como en las manos de abajo.",
                            used.len()
                        ),
                        Mode::Keys => format!(
                            "En este paso solo usas {} tecla(s), encendidas en su color. \
                             Coloca los dedos como en las manos de abajo.",
                            used.len()
                        ),
                    })
                    .size(13.5)
                    .color(MUTED),
                );
                ui.add_space(14.0);
                // Pasos de la lección: el actual encendido (referencia).
                for n in 1..=4u8 {
                    let current = n == step;
                    egui::Frame::none()
                        .fill(if current { PANEL2 } else { PANEL })
                        .stroke(Stroke::new(
                            if current { 1.6_f32 } else { 1.0_f32 },
                            if current { ORANGE } else { LINE },
                        ))
                        .rounding(8.0)
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.set_width(228.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("{n}"))
                                        .size(15.0)
                                        .strong()
                                        .color(if current { ORANGE } else { MUTED }),
                                );
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(logic::STEP_NAMES[(n - 1) as usize])
                                            .size(13.5)
                                            .strong()
                                            .color(if current { TEXT } else { MUTED }),
                                    );
                                    ui.label(
                                        egui::RichText::new(if current {
                                            "Este paso: coloca las manos"
                                        } else if n < step {
                                            "Ya lo tienes"
                                        } else {
                                            "Después"
                                        })
                                        .size(11.5)
                                        .color(MUTED),
                                    );
                                });
                            });
                        });
                    ui.add_space(8.0);
                }
                ui.add_space(6.0);
                if primary_button(
                    ui,
                    if self.listen.is_some() { "Escuchando… (repetir)" } else { "Escuchar el paso" },
                    accent(),
                    248.0,
                )
                .clicked()
                {
                    action = Some("listen");
                }
                ui.add_space(10.0);
                if ghost_button(
                    ui,
                    match mode {
                        Mode::Pads => "Editar distribución de pads",
                        Mode::Keys => "Asignación del instrumento",
                    },
                    248.0,
                )
                .clicked()
                {
                    action = Some("edit-layout");
                }
                if mode == Mode::Pads {
                    ui.add_space(10.0);
                    if chip(ui, "Girar distribución (espejo)", flip, ORANGE).clicked() {
                        action = Some("flip");
                    }
                }
                ui.add_space(22.0);
                if primary_button(ui, "Empezar a tocar", BLUE, 248.0).clicked() {
                    action = Some("begin");
                }
                ui.add_space(10.0);
                if ghost_button(ui, "Salir", 248.0).clicked() {
                    action = Some("exit");
                }
                ui.add_space(16.0);
                let mut show = self.profile.settings.show_position_screen;
                if ui
                    .checkbox(&mut show, "Mostrar antes de cada lección")
                    .changed()
                {
                    self.profile.settings.show_position_screen = show;
                    self.save_profile();
                }
                ui.label(
                    egui::RichText::new("Intro o Espacio también empieza.")
                        .size(12.0)
                        .color(alpha(MUTED, 190)),
                );
            });
            ui.add_space(18.0);

        });

        match action {
            Some("listen") => self.start_listen(),
            Some("begin") => self.begin_from_position(),
            Some("flip") => {
                self.profile.settings.pad_flip = !self.profile.settings.pad_flip;
                self.save_profile();
            }
            Some("edit-layout") => {
                if let Some(name) = self.midi.connected.clone() {
                    self.open_device_setup(&name);
                } else {
                    self.show_instrument = true;
                }
            }
            Some("exit") => {
                self.exit_game(mode);
            }
            _ => {}
        }
    }

    fn game_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Sin foco en botones: Espacio es pausa, no «pulsar el botón enfocado».
        if !self.show_instrument {
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
        }
        self.game_keyboard(ctx);
        if self.game.is_none() {
            return;
        }
        if self.game.as_ref().map(|g| g.phase) == Some(Phase::Position) {
            self.position_screen(ui, ctx);
            return;
        }
        let mut action: Option<&str> = None;
        let mut new_bpm: Option<f32> = None;
        let mut metro_toggle: Option<bool> = None;
        let mut subdiv_change: Option<u8> = None;
        let metro_on = self.profile.settings.metronome;
        let music_on = self.profile.settings.music_enabled;
        let music_vol = self.profile.settings.music_volume;
        let mut music_toggle: Option<bool> = None;
        let mut music_vol_change: Option<f32> = None;
        let metro_subdiv = self.profile.settings.metronome_subdiv;
        let width = ui.available_width();
        let short_window = ctx.screen_rect().height() < 700.0;

        {
            let g = self.game.as_ref().unwrap();
            let color = genre_color(g.lesson.genre);
            // Cabecera de la partida.
            ui.horizontal(|ui| {
                ui.set_width(width);
                if small_button(ui, "Salir", false).clicked() {
                    action = Some("exit");
                }
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(truncate(&g.display_title, 36))
                                .size(16.5)
                                .strong()
                                .color(TEXT),
                        );
                        tag(ui, g.lesson.mode.label(), accent());
                        tag(ui, g.lesson.genre, color);
                        tag(ui, g.play_mode.label(), if g.play_mode == PlayMode::Practica { ORANGE } else { MUTED });
                        if g.lesson.drill {
                            tag(ui, "Drill · bucle", ORANGE);
                        }
                        ui.label(
                            egui::RichText::new(format!("{:.0} BPM", g.current_bpm()))
                                .size(12.5)
                                .strong()
                                .color(MUTED),
                        );
                        let beats_now = g.display_beats();
                        ui.label(
                            egui::RichText::new(if g.beats_now() < g.start_beat() {
                                "· Cuenta atrás".to_string()
                            } else {
                                format!(
                                    "· Compás {} de {}",
                                    logic::bar_of(beats_now.max(0.0)).min(g.total_bars() - 1) + 1,
                                    g.total_bars()
                                )
                            })
                            .size(12.5)
                            .color(MUTED),
                        );
                        if g.loops > 0 {
                            ui.label(
                                egui::RichText::new(format!("· Vuelta {}", g.loops + 1))
                                    .size(12.5)
                                    .color(ORANGE),
                            );
                        }
                        if let Some(lr) = g.loop_range {
                            ui.label(
                                egui::RichText::new(format!(
                                    "· Loop {}–{}",
                                    lr.start_bar + 1,
                                    lr.end_bar
                                ))
                                .size(12.5)
                                .color(accent()),
                            );
                        }
                    });
                });
                ui.add_space((ui.available_width() - 330.0).max(0.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.vertical(|ui| {
                        // Combo que crece al acertar.
                        let pop = g
                            .combo_at
                            .map(|at| (1.0 - at.elapsed().as_secs_f32() / 0.28).clamp(0.0, 1.0))
                            .unwrap_or(0.0);
                        let combo_color = if g.combo >= 20 {
                            ORANGE
                        } else if g.combo >= 10 {
                            GREEN
                        } else {
                            accent()
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{} pts", g.score))
                                    .size(15.0)
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.label(
                                egui::RichText::new(format!("Combo x{}", g.combo))
                                    .size(16.0 + pop * 8.0)
                                    .strong()
                                    .color(combo_color),
                            );
                            ui.label(
                                egui::RichText::new(format!("{:.0}%", g.precision()))
                                    .size(15.0)
                                    .strong()
                                    .color(accent()),
                            );
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "Perfectas {} · Fallos {}",
                                g.perfect,
                                g.miss + g.wrong
                            ))
                            .size(11.5)
                            .color(MUTED),
                        );
                    });
                });
            });
            ui.add_space(3.0);

            // Metrónomo visual integrado en la fila de controles (abajo).
            let beats = g.display_beats();
            // Controles principales.
            ui.horizontal_wrapped(|ui| {
                match g.phase {
                    Phase::Paused => {
                        if small_button(ui, "Reanudar", true).clicked() {
                            action = Some("resume");
                        }
                    }
                    Phase::PreviewDone => {
                        if small_button(ui, "Jugar ahora (Intro)", true).clicked() {
                            action = Some("play");
                        }
                        if small_button(ui, "Repetir vista previa", false).clicked() {
                            action = Some("preview");
                        }
                    }
                    _ => {
                        if small_button(ui, "Pausa", false).clicked() {
                            action = Some("pause");
                        }
                    }
                }
                if small_button(
                    ui,
                    "Reiniciar",
                    false,
                )
                .clicked()
                {
                    action = Some("restart");
                }
                if g.phase == Phase::Playing || g.phase == Phase::Paused {
                    if small_button(ui, "Vista previa", false).clicked() {
                        action = Some("preview");
                    }
                }
                if chip(ui, "Bucle", g.loop_on, ORANGE).clicked() {
                    action = Some(if g.loop_on { "loop-off" } else { "loop-on" });
                }
                if chip(ui, "Metrónomo", metro_on, accent()).clicked() {
                    metro_toggle = Some(!metro_on);
                }
                if chip(ui, "Música", music_on, GREEN).clicked() {
                    music_toggle = Some(!music_on);
                }
                {
                    ui.spacing_mut().slider_width = 84.0;
                    let mut vol = music_vol;
                    if ui
                        .add(egui::Slider::new(&mut vol, 0.0..=1.0).show_value(false))
                        .on_hover_text("Volumen de la música de fondo")
                        .changed()
                    {
                        music_vol_change = Some(vol);
                    }
                }
                for (value, name) in [(1u8, "Negras"), (2, "Corcheas"), (3, "Tresillos"), (4, "Semicorcheas")] {
                    if chip(ui, name, metro_subdiv == value, PURPLE).clicked() {
                        subdiv_change = Some(value);
                    }
                }
                // Enlace: desfase manual contra el reproductor oficial.
                if matches!(
                    self.song_playback.as_ref().map(|p| &p.kind),
                    Some(PlaybackKind::Link { .. })
                ) {
                    let offset = self
                        .song_playback
                        .as_ref()
                        .and_then(|p| self.songs.library.get(&p.entry_id))
                        .map(|e| e.offset_ms)
                        .unwrap_or(0.0);
                    ui.label(
                        egui::RichText::new(format!("Desfase {offset:+.0} ms"))
                            .size(13.0)
                            .color(PURPLE),
                    );
                    if small_button(ui, "−100 ms", false)
                        .on_hover_text("La música va adelantada: el chart se adelanta")
                        .clicked()
                    {
                        action = Some("link-offset-minus");
                    }
                    if small_button(ui, "+100 ms", false)
                        .on_hover_text("La música va tarde: el chart se retrasa")
                        .clicked()
                    {
                        action = Some("link-offset-plus");
                    }
                }
                if (g.phase == Phase::Playing && g.beats_now() >= g.start_beat())
                    || (g.phase == Phase::Paused
                        && g.paused_from == Phase::Playing
                        && g.frozen_beats >= g.start_beat())
                {
                    if small_button(ui, "Terminar", false).on_hover_text("Terminar y ver resultados").clicked() {
                        action = Some("finish");
                    }
                }
                // Metrónomo visual: 4 puntos, el 1 en naranja.
                ui.add_space(6.0);
                let current = beats.floor() as i32;
                for i in 0..4 {
                    let active =
                        beats >= -4.0 && current.rem_euclid(4) == i && g.phase != Phase::Paused;
                    let frac = beats.fract().abs();
                    let r = if active { 7.5 - frac * 2.0 } else { 5.0 };
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    let painter = ui.painter_at(rect.expand(6.0));
                    let c = if i == 0 { ORANGE } else { accent() };
                    if active {
                        painter.circle_filled(rect.center(), r + 3.5, alpha(c, 80));
                        painter.circle_filled(rect.center(), r, c);
                    } else {
                        painter.circle_filled(rect.center(), r, Color32::from_rgb(48, 48, 52));
                    }
                }
            });

            // Panel de Práctica.
            if g.play_mode == PlayMode::Practica {
                ui.add_space(4.0);
                egui::Frame::none()
                    .fill(alpha(ORANGE, 40))
                    .stroke(Stroke::new(1.0_f32, alpha(ORANGE, 80)))
                    .rounding(8.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.set_width(width - 24.0);
                            ui.label(egui::RichText::new("Práctica").size(14.5).strong().color(ORANGE));
                            ui.label(egui::RichText::new("BPM").size(13.5).color(MUTED));
                            let mut bpm = g.current_bpm();
                            if ui.add(egui::Slider::new(&mut bpm, 40.0..=200.0).suffix(" BPM")).changed() {
                                new_bpm = Some(bpm);
                            }
                            if chip(ui, "Auto BPM +10", g.auto_bpm.enabled, ORANGE).clicked() {
                                action = Some(if g.auto_bpm.enabled { "auto-off" } else { "auto-on" });
                            }
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:.0} / obj. {:.0} BPM{}",
                                    g.auto_bpm.current,
                                    g.auto_bpm.target,
                                    if g.auto_bpm.reached_target() { " · objetivo alcanzado" } else { "" }
                                ))
                                .size(13.0)
                                .color(if g.auto_bpm.enabled { ORANGE } else { MUTED }),
                            );
                            if chip(ui, "Wait Mode", g.wait_mode, TEAL).clicked() {
                                action = Some(if g.wait_mode { "wait-off" } else { "wait-on" });
                            }
                            if chip(ui, "Set Loop", g.loop_range.is_some(), PURPLE).clicked() {
                                action = Some(if g.loop_range.is_some() { "setloop-off" } else { "setloop-on" });
                            }
                            if let Some(lr) = g.loop_range {
                                ui.label(
                                    egui::RichText::new(format!("Compases {}–{}", lr.start_bar + 1, lr.end_bar))
                                        .size(13.0)
                                        .color(TEXT),
                                );
                                if small_button(ui, "− inicio", false).clicked() {
                                    action = Some("loop-start-down");
                                }
                                if small_button(ui, "+ inicio", false).clicked() {
                                    action = Some("loop-start-up");
                                }
                                if small_button(ui, "− fin", false).clicked() {
                                    action = Some("loop-end-down");
                                }
                                if small_button(ui, "+ fin", false).clicked() {
                                    action = Some("loop-end-up");
                                }
                            }
                        });
                    });
            }

            // Estado + feedback breve (se omite en ventana baja: ya lo dicen los juicios flotantes).
            let show_state = !short_window
                && (g.phase != Phase::Playing
                    || g.waiting
                    || g.feedback
                        .as_ref()
                        .map(|(_, _, at)| at.elapsed() < Duration::from_millis(1600))
                        .unwrap_or(false));
            if show_state {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let state = match g.phase {
                    Phase::Position => "Escucha y posición",
                    Phase::Preview => "Vista previa: escucha y mira, sin puntuar",
                    Phase::PreviewDone => "Vista previa terminada: pulsa Intro para jugar",
                    Phase::Paused => "En pausa",
                    Phase::Playing if g.beats_now() < g.start_beat() => "Prepárate…",
                    Phase::Playing if g.waiting => "Wait Mode: toca la nota de la línea",
                    Phase::Playing => "Toca cuando la nota llegue a la línea",
                };
                ui.label(egui::RichText::new(state).size(13.5).strong().color(MUTED));
                if let Some((text, color, at)) = &g.feedback {
                    if at.elapsed() < Duration::from_millis(1600) {
                        ui.label(egui::RichText::new(text).size(13.5).strong().color(*color));
                    }
                }
            });
            }
            ui.add_space(4.0);
        }

        match action {
            Some("pause") => {
                if let Some(g) = &mut self.game {
                    g.pause();
                }
            }
            Some("resume") => {
                if let Some(g) = &mut self.game {
                    g.resume();
                }
            }
            Some("restart") => {
                if let Some(g) = &mut self.game {
                    let preview = g.is_preview_context();
                    g.restart(preview);
                }
            }
            Some("preview") => {
                if let Some(g) = &mut self.game {
                    g.restart(true);
                }
            }
            Some("play") => {
                if let Some(g) = &mut self.game {
                    g.restart(false);
                }
            }
            Some("loop-on") => {
                if let Some(g) = &mut self.game {
                    g.loop_on = true;
                }
            }
            Some("loop-off") => {
                if let Some(g) = &mut self.game {
                    g.loop_on = false;
                }
            }
            Some("auto-on") => {
                if let Some(g) = &mut self.game {
                    g.auto_bpm.enabled = true;
                    g.auto_bpm.current = g.current_bpm().min(g.auto_bpm.target);
                }
            }
            Some("auto-off") => {
                if let Some(g) = &mut self.game {
                    g.auto_bpm.enabled = false;
                }
            }
            Some("wait-on") => {
                if let Some(g) = &mut self.game {
                    g.wait_mode = true;
                    g.used_wait = true;
                }
            }
            Some("wait-off") => {
                if let Some(g) = &mut self.game {
                    g.wait_mode = false;
                    if g.waiting {
                        g.waiting = false;
                        g.offset_beats = g.frozen_beats;
                        g.origin = Instant::now();
                    }
                }
            }
            Some("setloop-on") => {
                if let Some(g) = &mut self.game {
                    let bar = logic::bar_of(g.beats_now().max(0.0))
                        .min(g.total_bars().saturating_sub(1));
                    g.loop_range = Some(LoopRange::new(bar, (bar + 2).min(g.total_bars())));
                    g.restart(false);
                    g.feedback = Some(("Set Loop activado".into(), accent(), Instant::now()));
                }
            }
            Some("setloop-off") => {
                if let Some(g) = &mut self.game {
                    g.loop_range = None;
                    g.restart(false);
                }
            }
            Some(act) if act.starts_with("loop-") => {
                if let Some(g) = &mut self.game {
                    if let Some(lr) = g.loop_range {
                        let (mut start, mut end) = (lr.start_bar, lr.end_bar);
                        match act {
                            "loop-start-down" => start = start.saturating_sub(1),
                            "loop-start-up" => start = (start + 1).min(end.saturating_sub(1)),
                            "loop-end-down" => end = end.saturating_sub(1).max(start + 1),
                            "loop-end-up" => end = (end + 1).min(g.total_bars()),
                            _ => {}
                        }
                        g.loop_range = Some(LoopRange::new(start, end));
                        g.restart(false);
                    }
                }
            }
            Some("link-offset-plus") | Some("link-offset-minus") => {
                let delta_ms = if action == Some("link-offset-plus") {
                    100.0
                } else {
                    -100.0
                };
                if let Some(g) = &mut self.game {
                    // Música tarde (+): el chart espera (pulso menor).
                    g.offset_beats -= delta_ms / 1000.0 * g.beats_per_sec();
                }
                if let Some(entry_id) =
                    self.song_playback.as_ref().map(|p| p.entry_id.clone())
                {
                    if let Some(entry) = self.songs.library.get_mut(&entry_id) {
                        entry.offset_ms =
                            (entry.offset_ms + delta_ms).clamp(-5000.0, 5000.0);
                    }
                    self.save_songs();
                }
            }
            Some("finish") => {
                self.finish_game();
                return;
            }
            Some("exit") => {
                let mode = self.game.as_ref().map(|g| g.lesson.mode).unwrap_or(Mode::Keys);
                self.exit_game(mode);
                return;
            }
            _ => {}
        }
        if let Some(bpm) = new_bpm {
            if let Some(g) = &mut self.game {
                g.set_bpm(bpm);
                if g.auto_bpm.enabled {
                    g.auto_bpm.current = bpm.min(g.auto_bpm.target);
                }
            }
        }
        if let Some(m) = metro_toggle {
            self.profile.settings.metronome = m;
            self.save_profile();
        }
        if let Some(sd) = subdiv_change {
            self.profile.settings.metronome_subdiv = sd;
            self.save_profile();
        }
        if let Some(m) = music_toggle {
            self.profile.settings.music_enabled = m;
            self.apply_music_volume();
            self.save_profile();
        }
        if let Some(v) = music_vol_change {
            self.profile.settings.music_volume = v;
            self.apply_music_volume();
            self.save_profile();
        }

        // Lienzo inmersivo a la altura disponible.
        let mode = self.game.as_ref().unwrap().lesson.mode;
        let canvas_h = (ui.available_height() - 4.0).clamp(240.0, 900.0);
        let canvas_rect = match mode {
            Mode::Keys => self.keys_canvas(ui, canvas_h),
            Mode::Pads => self.pads_canvas(ui, canvas_h),
        };

        // Overlays sobre el lienzo.
        let overlay_action = self.game_overlays(ui, ctx, canvas_rect);
        match overlay_action.as_deref() {
            Some("resume") => {
                if let Some(g) = &mut self.game {
                    g.resume();
                }
            }
            Some("restart") => {
                if let Some(g) = &mut self.game {
                    let preview = g.is_preview_context();
                    g.restart(preview);
                }
            }
            Some("play") => {
                if let Some(g) = &mut self.game {
                    g.restart(false);
                }
            }
            Some("preview") => {
                if let Some(g) = &mut self.game {
                    g.restart(true);
                }
            }
            Some("finish") => {
                self.finish_game();
                return;
            }
            Some("exit") => {
                self.exit_game(mode);
                return;
            }
            _ => {}
        }

        let _ = short_window;
    }

    /// Cuenta atrás grande, pausa y fin de vista previa sobre el lienzo.
    fn game_overlays(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, canvas: Rect) -> Option<String> {
        let g = self.game.as_ref()?;
        let beats = g.beats_now();
        let painter = ui.painter_at(canvas);
        if matches!(g.phase, Phase::Playing | Phase::Preview) && beats < g.start_beat() {
            // Cuenta atrás circular 4-3-2-1 central con anillo de
            // progreso del pulso. Todo lo demás sigue quieto hasta t=0
            // (display_beats congelado): solo baja el número.
            painter.rect_filled(canvas, 0.0, alpha(BG, 120));
            let (n, progress) = countdown_state(beats, g.start_beat()).unwrap_or((1, 0.0));
            let c = Pos2::new(canvas.center().x, canvas.center().y - 24.0);
            painter.circle_filled(c, 58.0, alpha(Color32::from_rgb(38, 38, 40), 238));
            draw_ring(&painter, c, 52.0, progress, PLAYHEAD, 5.0);
            // Pop al entrar cada número, asentándose durante el pulso.
            let scale = 1.0 + 0.22 * (1.0 - progress).powi(2);
            painter.text(c, Align2::CENTER_CENTER, n.to_string(), FontId::proportional(58.0 * scale), TEXT);
            // Puntos 1-2-3-4: se encienden según avanza la cuenta.
            for i in 0..4i32 {
                let dc = Pos2::new(c.x + (i as f32 - 1.5) * 24.0, c.y + 80.0);
                let lit = i >= 4 - n;
                painter.circle_filled(
                    dc,
                    if lit { 6.5 } else { 5.0 },
                    if lit { PLAYHEAD } else { Color32::from_rgb(62, 62, 66) },
                );
            }
            painter.text(
                Pos2::new(canvas.center().x, c.y + 106.0),
                Align2::CENTER_CENTER,
                "Prepárate… manos en posición",
                FontId::proportional(15.0),
                MUTED,
            );
            return None;
        }
        if g.phase == Phase::Preview {
            // Distintivo de vista previa.
            let badge = Rect::from_min_size(Pos2::new(canvas.left() + 16.0, canvas.top() + 14.0), Vec2::new(238.0, 36.0));
            painter.rect_filled(badge, 18.0, alpha(BG, 185));
            painter.rect_stroke(badge, 18.0, Stroke::new(1.0_f32, alpha(accent(), 140)));
            draw_icon(
                &painter,
                Rect::from_min_size(Pos2::new(badge.left() + 12.0, badge.center().y - 10.0), Vec2::splat(20.0)),
                "eye",
                accent(),
            );
            painter.text(
                Pos2::new(badge.left() + 42.0, badge.center().y),
                Align2::LEFT_CENTER,
                "Vista previa · sin puntuar",
                FontId::proportional(14.0),
                TEXT,
            );
            return None;
        }
        if g.waiting {
            let needed = g
                .lesson
                .events
                .iter()
                .enumerate()
                .find(|(i, _)| g.states[*i] == EventState::Pending)
                .map(|(_, e)| match g.lesson.mode {
                    Mode::Keys => lessons::note_name(e.target),
                    Mode::Pads => format!("pad {} ({})", e.target + 1, lessons::pad_sound_name(e.target)),
                })
                .unwrap_or_default();
            let text = format!("Wait Mode · toca {needed}");
            let tw = text_width(ui, &text, 16.0, true) + 56.0;
            let badge = Rect::from_center_size(Pos2::new(canvas.center().x, canvas.top() + 34.0), Vec2::new(tw, 42.0));
            let pulse = 0.5 + 0.5 * (ctx.input(|i| i.time) as f32 * 3.0).sin();
            painter.rect_filled(badge, 21.0, alpha(BG, 205));
            painter.rect_stroke(badge, 21.0, Stroke::new(1.6_f32, alpha(accent(), (140.0 + 90.0 * pulse) as u8)));
            painter.text(badge.center(), Align2::CENTER_CENTER, text, FontId::proportional(16.0), TEXT);
            return None;
        }
        // Aviso de mitad de lección: toast breve con gráfico circular,
        // sin parar la música ni bloquear la entrada.
        if g.phase == Phase::Playing {
            if let Some(at) = g.half_at {
                let age = Instant::now().saturating_duration_since(at).as_secs_f32();
                if age < 3.0 {
                    let fade = if age < 0.25 {
                        age / 0.25
                    } else if age > 2.5 {
                        (3.0 - age) / 0.5
                    } else {
                        1.0
                    }
                    .clamp(0.0, 1.0);
                    let panel = Rect::from_center_size(
                        canvas.center(),
                        Vec2::new(460.0f32.min(canvas.width() - 40.0), 270.0),
                    );
                    painter.rect_filled(panel, 12.0, alpha(BG, (238.0 * fade) as u8));
                    square_pattern(&painter, panel, 7);
                    painter.rect_stroke(
                        panel,
                        12.0,
                        Stroke::new(1.0_f32, alpha(LINE, (220.0 * fade) as u8)),
                    );
                    painter.text(
                        Pos2::new(panel.center().x, panel.top() + 52.0),
                        Align2::CENTER_CENTER,
                        "¡YA PASASTE LA MITAD!",
                        FontId::proportional(19.0),
                        alpha(TEAL, (255.0 * fade) as u8),
                    );
                    // Semicírculo de progreso: la mitad, literal.
                    let cc = Pos2::new(panel.center().x, panel.center().y + 34.0);
                    painter.circle_stroke(
                        cc,
                        52.0,
                        Stroke::new(2.0_f32, alpha(TEXT, (90.0 * fade) as u8)),
                    );
                    let mut pts = vec![cc];
                    for i in 0..=24 {
                        let a = -std::f32::consts::FRAC_PI_2
                            + std::f32::consts::PI * i as f32 / 24.0;
                        pts.push(Pos2::new(cc.x + a.cos() * 52.0, cc.y + a.sin() * 52.0));
                    }
                    painter.add(egui::Shape::convex_polygon(
                        pts,
                        alpha(TEAL, (255.0 * fade) as u8),
                        Stroke::NONE,
                    ));
                    painter.text(
                        Pos2::new(panel.center().x, panel.bottom() - 26.0),
                        Align2::CENTER_CENTER,
                        format!("Precisión {:.0}% · sigue así", g.precision()),
                        FontId::proportional(13.5),
                        alpha(MUTED, (255.0 * fade) as u8),
                    );
                }
            }
        }
        if g.phase == Phase::Paused || g.phase == Phase::PreviewDone {
            painter.rect_filled(canvas, 0.0, alpha(BG, 190));
            let paused = g.phase == Phase::Paused;
            let mut clicked: Option<String> = None;
            let card_w = 400.0f32.min(canvas.width() - 32.0);
            egui::Area::new(egui::Id::new("game-overlay"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::new(canvas.center().x - card_w / 2.0, canvas.center().y - 150.0))
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(PANEL)
                        .stroke(Stroke::new(1.0_f32, LINE))
                        .rounding(20.0)
                        .inner_margin(26.0)
                        .shadow(egui::epaint::Shadow {
                            offset: Vec2::new(0.0, 16.0),
                            blur: 40.0,
                            spread: 0.0,
                            color: Color32::from_black_alpha(150),
                        })
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.set_width(card_w - 52.0);
                                let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
                                let painter = ui.painter_at(rect);
                                painter.circle_filled(rect.center(), 26.0, alpha(accent(), 36));
                                draw_icon(
                                    &painter,
                                    Rect::from_center_size(rect.center(), Vec2::splat(30.0)),
                                    if paused { "pause" } else { "eye" },
                                    accent(),
                                );
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(if paused { "En pausa" } else { "Vista previa terminada" })
                                        .size(26.0)
                                        .strong()
                                        .color(TEXT),
                                );
                                ui.label(
                                    egui::RichText::new(if paused {
                                        "Respira. Cuando quieras, seguimos donde ibas."
                                    } else {
                                        "Ya sabes cómo suena. Ahora tócala tú."
                                    })
                                    .size(14.0)
                                    .color(MUTED),
                                );
                                ui.add_space(18.0);
                                if primary_button(
                                    ui,
                                    if paused { "Reanudar" } else { "Jugar ahora" },
                                    accent(),
                                    card_w - 52.0,
                                )
                                .clicked()
                                {
                                    clicked = Some(if paused { "resume".into() } else { "play".into() });
                                }
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    if ghost_button(ui, if paused { "Reiniciar" } else { "Repetir vista previa" }, 150.0).clicked() {
                                        clicked = Some(if paused { "restart".into() } else { "preview".into() });
                                    }
                                    if paused
                                        && g.paused_from == Phase::Playing
                                        && g.frozen_beats >= g.start_beat()
                                        && ghost_button(ui, "Terminar", 130.0).clicked()
                                    {
                                        clicked = Some("finish".into());
                                    }
                                    if ghost_button(ui, "Salir", 86.0).clicked() {
                                        clicked = Some("exit".into());
                                    }
                                });
                            });
                        });
                });
            return clicked;
        }
        None
    }
}


// ---------- lienzos de juego ----------

/// Fondo del lienzo: gradiente vertical sobrio + resplandor del género.
fn canvas_background(painter: &egui::Painter, rect: Rect, _color: Color32) {
    // Negro casi puro plano: los carriles ponen su propio gris.
    painter.rect_filled(rect, 0.0, Color32::from_rgb(16, 16, 17));
}

/// Líneas de pulso/compás que se desplazan hacia la línea de golpeo.
fn beat_lines(painter: &egui::Painter, rect: Rect, hit_y: f32, fall_h: f32, beats: f32) {
    let px_per_beat = (fall_h - 18.0) / 4.0;
    let first = (beats - 0.6).floor() as i32;
    for b in first..=(beats + 4.2).ceil() as i32 {
        let dt = b as f32 - beats;
        let y = hit_y - dt * px_per_beat;
        if y < rect.top() + 6.0 || y > hit_y + 2.0 {
            continue;
        }
        let is_bar = b.rem_euclid(4) == 0 && b >= 0;
        painter.line_segment(
            [Pos2::new(rect.left() + 10.0, y), Pos2::new(rect.right() - 10.0, y)],
            Stroke::new(
                if is_bar { 1.6_f32 } else { 1.0_f32 },
                if is_bar { alpha(TEXT, 105) } else { alpha(TEXT, 48) },
            ),
        );
        if is_bar && y > rect.top() + 34.0 {
            painter.text(
                Pos2::new(rect.left() + 16.0, y - 10.0),
                Align2::LEFT_CENTER,
                format!("Compás {}", b / 4 + 1),
                FontId::proportional(11.5),
                alpha(MUTED, 190),
            );
        }
    }
}

/// Línea de golpeo con brillo que pulsa con el beat.
fn hit_line(painter: &egui::Painter, rect: Rect, hit_y: f32, beats: f32, flash: Option<(u8, Judgement, Instant)>) {
    let phase = beats.fract().abs();
    let pulse = (1.0 - phase).powf(2.0);
    let mut color = accent();
    if let Some((_, j, at)) = flash {
        if at.elapsed() < Duration::from_millis(260) {
            color = judgement_color(j);
        }
    }
    for (dy, a, wdt) in [(0.0f32, 70u8, 7.0f32), (0.0, 255, 2.2)] {
        let alpha_v = if a == 255 { 255 } else { (a as f32 * (0.45 + 0.55 * pulse)) as u8 };
        painter.line_segment(
            [Pos2::new(rect.left() + 10.0, hit_y + dy), Pos2::new(rect.right() - 10.0, hit_y + dy)],
            Stroke::new(wdt + pulse * 2.0, alpha(color, alpha_v)),
        );
    }
}

/// Nota que cae con estela y resplandor.
fn falling_note(painter: &egui::Painter, note_rect: Rect, color: Color32, label: &str, dim: f32) {
    let a = |v: u8| (v as f32 * dim) as u8;
    // Estela continua hacia arriba, desvaneciéndose.
    for i in 0..9 {
        let t = i as f32 / 9.0;
        let trail = Rect::from_min_size(
            Pos2::new(
                note_rect.left() + note_rect.width() * 0.18 * t,
                note_rect.top() - (i as f32 + 1.0) * 7.0,
            ),
            Vec2::new(note_rect.width() * (1.0 - 0.36 * t), 7.5),
        );
        painter.rect_filled(trail, 3.0, alpha(color, a((58.0 * (1.0 - t)) as u8)));
    }
    // Resplandor.
    painter.rect_filled(note_rect.expand(5.0), 10.0, alpha(color, a(52)));
    painter.rect_filled(note_rect.expand(2.0), 8.0, alpha(color, a(90)));
    // Cuerpo con degradado sencillo (base + luz arriba + sombra abajo).
    painter.rect_filled(note_rect, 7.0, alpha(color, a(255)));
    painter.rect_filled(
        Rect::from_min_size(note_rect.min, Vec2::new(note_rect.width(), note_rect.height() * 0.42)),
        7.0,
        alpha(Color32::WHITE, a(64)),
    );
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(note_rect.left(), note_rect.bottom() - 4.0),
            note_rect.max,
        ),
        3.0,
        alpha(Color32::BLACK, a(70)),
    );
    if !label.is_empty() {
        painter.text(
            note_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.5),
            alpha(Color32::from_rgb(9, 13, 15), a(255)),
        );
    }
}

/// Juicios flotantes animados (suben, crecen y se desvanecen).
fn draw_popups(painter: &egui::Painter, g: &Game, hit_y: f32, x_for: impl Fn(u8) -> f32, canvas: Rect) {
    for popup in &g.popups {
        let age = popup.at.elapsed().as_secs_f32();
        if age > 0.95 {
            continue;
        }
        let t = age / 0.95;
        let rise = t * 74.0;
        let alpha_v = if t < 0.65 { 255 } else { (255.0 * (1.0 - (t - 0.65) / 0.35)) as u8 };
        let size = (if popup.big { 27.0 } else { 20.0 }) * (1.0 + 0.35 * (1.0 - (age / 0.16).min(1.0)));
        let x = x_for(popup.target).clamp(canvas.left() + 86.0, canvas.right() - 86.0);
        let pos = Pos2::new(x, hit_y - 52.0 - rise);
        // Sombra para legibilidad.
        painter.text(
            Pos2::new(pos.x + 2.0, pos.y + 2.0),
            Align2::CENTER_CENTER,
            &popup.text,
            FontId::proportional(size),
            Color32::from_black_alpha((alpha_v as f32 * 0.65) as u8),
        );
        painter.text(pos, Align2::CENTER_CENTER, &popup.text, FontId::proportional(size), alpha(popup.color, alpha_v));
    }
}

/// Partículas y onda expansiva al acertar/fallar.
fn draw_bursts(painter: &egui::Painter, g: &Game, pos_for: impl Fn(u8) -> Pos2) {
    for burst in &g.bursts {
        let age = burst.at.elapsed().as_secs_f32();
        if age > 0.55 {
            continue;
        }
        let t = age / 0.55;
        let c = pos_for(burst.target);
        // Onda expansiva.
        painter.circle_stroke(c, 12.0 + t * 52.0, Stroke::new(3.0 * (1.0 - t) + 0.6, alpha(burst.color, (190.0 * (1.0 - t)) as u8)));
        painter.circle_stroke(c, 6.0 + t * 30.0, Stroke::new(2.0 * (1.0 - t) + 0.5, alpha(Color32::WHITE, (130.0 * (1.0 - t)) as u8)));
        // Partículas deterministas.
        let mut rng = burst.seed | 1;
        for _ in 0..12 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            let ang = (rng % 628) as f32 / 100.0;
            let speed = 46.0 + (rng % 70) as f32;
            let dist = speed * age;
            let p = Pos2::new(
                c.x + ang.cos() * dist,
                c.y + ang.sin() * dist + 130.0 * age * age,
            );
            painter.circle_filled(p, 3.2 * (1.0 - t) + 0.8, alpha(burst.color, (235.0 * (1.0 - t)) as u8));
        }
    }
}

/// Reparto del reproductor Pads: timeline a la izquierda y rejilla 4×4
/// GRANDE a la derecha (protagonista, como en v2/posición; en v3.0.0
/// solo quedaban mini-rejillas de ~20 px junto a los carriles).
/// Devuelve (timeline, rejilla, lado de celda).
fn pads_layout(rect: Rect) -> (Rect, Rect, f32) {
    // Franja superior fina (pestañas + minimapa) y etiquetas estrechas:
    // el timeline ocupa casi toda la pantalla como en la referencia,
    // con la rejilla 4×4 grande integrada a la derecha sin robarlo.
    let top_h = 30.0;
    let rail_w = 38.0;
    let label_w = 88.0;
    let grid_w = (rect.width() * 0.32).clamp(248.0, 384.0);
    let grid = Rect::from_min_max(
        Pos2::new(rect.right() - grid_w - 8.0, rect.top() + top_h),
        Pos2::new(rect.right() - 8.0, rect.bottom() - 8.0),
    );
    let timeline = Rect::from_min_max(
        Pos2::new(rect.left() + rail_w + label_w, rect.top() + top_h),
        Pos2::new(grid.left() - 10.0, rect.bottom() - 4.0),
    );
    let cell = ((grid.width() - 18.0) / 4.0).min((grid.height() - 12.0) / 4.0);
    (timeline, grid, cell.max(40.0))
}

impl RitmiaApp {
    fn keys_canvas(&mut self, ui: &mut egui::Ui, height: f32) -> Rect {
        let width = ui.available_width();
        let (rect, _response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let Some(g) = &self.game else { return rect };
        let genre_c = genre_color(g.lesson.genre);
        canvas_background(&painter, rect, genre_c);
        // Minimapa superior (mismo lenguaje que Pads): todas las notas
        // como puntos por estado y ventana visible marcada.
        let minimap = Rect::from_min_max(
            Pos2::new(rect.left() + 6.0, rect.top() + 4.0),
            Pos2::new(rect.right() - 6.0, rect.top() + 25.0),
        );
        draw_minimap(&painter, minimap, g, g.display_beats(), 0.7, 4.0);
        let fall_top = rect.top() + 30.0;
        let hit_y = rect.top() + height * 0.70;
        let fall_h = hit_y - fall_top;
        let piano_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 6.0, hit_y + 4.0),
            Pos2::new(rect.right() - 6.0, rect.bottom() - 4.0),
        );
        let whites: Vec<u8> = (lessons::KEYS_LOW..=72).filter(|n| !lessons::is_black(*n)).collect();
        let white_w = piano_rect.width() / whites.len() as f32;
        let key_x = |note: u8| -> (f32, f32) {
            if lessons::is_black(note) {
                let prev_white = (lessons::KEYS_LOW..note).filter(|n| !lessons::is_black(*n)).count();
                let cx = piano_rect.left() + prev_white as f32 * white_w;
                (cx - white_w * 0.32, white_w * 0.64)
            } else {
                let idx = whites.iter().position(|&n| n == note).unwrap_or(0);
                (piano_rect.left() + idx as f32 * white_w, white_w)
            }
        };
        let beats = g.display_beats();

        // Carriles verticales: uno por tecla, de arriba abajo hasta su
        // tecla. El carril se ilumina según se acerca su nota (intensidad
        // por proximidad) y lleva el nombre de la nota arriba, para leer
        // de un vistazo a qué tecla va cada nota que cae.
        let next_targets: Vec<u8> = g
            .lesson
            .events
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                g.states[*i] == EventState::Pending && e.beat - beats >= -0.1 && e.beat - beats < 1.0
            })
            .map(|(_, e)| e.target)
            .collect();
        let lane_intensity = |target: u8| -> f32 {
            g.lesson
                .events
                .iter()
                .enumerate()
                .filter(|(i, e)| {
                    g.states[*i] == EventState::Pending
                        && e.target == target
                        && (-0.15..=2.0).contains(&(e.beat - beats))
                })
                .map(|(_, e)| (1.0 - ((e.beat - beats).max(0.0) / 2.0)).clamp(0.0, 1.0))
                .fold(0.0f32, f32::max)
        };
        let draw_lane = |x: f32, w: f32, color: Color32, intensity: f32, alternate: bool| {
            // Relleno en franjas: más luz cerca de la línea de golpeo.
            let strips = 7;
            for i in 0..strips {
                let t = i as f32 / (strips - 1) as f32;
                let y0 = fall_top + (hit_y - fall_top) * i as f32 / strips as f32;
                let y1 = fall_top + (hit_y - fall_top) * (i + 1) as f32 / strips as f32;
                let lane_rect =
                    Rect::from_min_max(Pos2::new(x, y0), Pos2::new(x + w, y1 + 1.0));
                if intensity > 0.02 {
                    let a = (26.0 + 120.0 * intensity * t) as u8;
                    painter.rect_filled(lane_rect, 0.0, alpha(color, a));
                } else if alternate {
                    painter.rect_filled(lane_rect, 0.0, alpha(TEXT, 22));
                }
            }
            // Líneas laterales nítidas del carril.
            for lx in [x, x + w] {
                painter.line_segment(
                    [Pos2::new(lx, fall_top), Pos2::new(lx, hit_y)],
                    Stroke::new(
                        if intensity > 0.4 { 1.8_f32 } else { 1.0_f32 },
                        if intensity > 0.4 {
                            alpha(color, (120.0 + 110.0 * intensity) as u8)
                        } else {
                            alpha(TEXT, 34)
                        },
                    ),
                );
            }
        };
        for (i, note) in whites.iter().enumerate() {
            let x = piano_rect.left() + i as f32 * white_w;
            let intensity = lane_intensity(*note);
            draw_lane(x, white_w, accent(), intensity, i % 2 == 0);
            if intensity > 0.45 {
                // Nombre de la nota que viene, arriba del carril.
                let label = lessons::note_name(*note);
                let pill = Rect::from_center_size(
                    Pos2::new(x + white_w / 2.0, fall_top + 16.0),
                    Vec2::new((white_w - 4.0).max(30.0), 20.0),
                );
                painter.rect_filled(pill, 10.0, alpha(accent(), 235));
                painter.text(
                    pill.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(11.5),
                    Color32::from_rgb(9, 13, 15),
                );
            }
        }
        // Carriles de teclas negras (estrechos, sobre los blancos).
        for note in lessons::KEYS_LOW..=72u8 {
            if !lessons::is_black(note) {
                continue;
            }
            let (x, w) = key_x(note);
            let intensity = lane_intensity(note);
            if intensity <= 0.02 {
                let lane = Rect::from_min_max(
                    Pos2::new(x, fall_top),
                    Pos2::new(x + w, hit_y),
                );
                painter.rect_filled(lane, 0.0, alpha(Color32::BLACK, 46));
            }
            draw_lane(x, w, ORANGE, intensity, false);
            if intensity > 0.45 {
                let pill = Rect::from_center_size(
                    Pos2::new(x + w / 2.0, fall_top + 16.0),
                    Vec2::new(38.0, 20.0),
                );
                painter.rect_filled(pill, 10.0, alpha(ORANGE, 240));
                painter.text(
                    pill.center(),
                    Align2::CENTER_CENTER,
                    lessons::note_name(note),
                    FontId::proportional(11.0),
                    Color32::from_rgb(9, 13, 15),
                );
            }
        }
        beat_lines(
            &painter,
            Rect::from_min_max(Pos2::new(rect.left(), fall_top), Pos2::new(rect.right(), hit_y)),
            hit_y,
            fall_h,
            beats,
        );

        // Notas-línea cayendo: su longitud es su duración. La cabeza
        // (abajo) marca el ataque y la cola (arriba) el final: hay que
        // mantener la tecla mientras la línea cruza la zona de golpeo;
        // al cruzar, la parte ya pasada se «consume» y solo queda la
        // que falta por mantener.
        let px_per_beat = (fall_h - 18.0) / 4.0;
        for (i, e) in g.lesson.events.iter().enumerate() {
            let duration = g.durations[i];
            let dt = e.beat - beats;
            if dt > 4.0 || dt + duration < -0.7 {
                continue;
            }
            let (x, w) = key_x(e.target);
            let head_y = hit_y - dt * px_per_beat;
            let bar_h = (duration * px_per_beat).max(22.0);
            let is_long = duration >= LONG_NOTE_BEATS;
            let holding = g.active_holds.iter().any(|(idx, _, _, _)| *idx == i);
            let (color, dim) = match g.states[i] {
                EventState::Pending => {
                    (if lessons::is_black(e.target) { ORANGE } else { accent() }, 1.0)
                }
                EventState::Hit(j) => {
                    if holding {
                        (GREEN, 1.0)
                    } else if g.hold_failed[i] {
                        (ORANGE, (1.0 + dt * 1.4).clamp(0.0, 1.0))
                    } else {
                        (judgement_color(j), (1.0 + (dt + duration) * 1.2).clamp(0.0, 1.0))
                    }
                }
                EventState::Missed => {
                    (RED, (0.9 + dt + duration).clamp(0.2, 0.9))
                }
                EventState::Previewed => (GREEN, 0.95),
            };
            if dim <= 0.02 {
                continue;
            }
            // Parte visible: si la cabeza ya cruzó y se está manteniendo,
            // la línea se consume hasta la línea de golpeo.
            let bottom = if holding || (g.states[i] != EventState::Pending && head_y > hit_y && !matches!(g.states[i], EventState::Missed)) {
                head_y.min(hit_y)
            } else {
                head_y
            };
            let top = bottom - bar_h + (head_y - bottom);
            let inset = (w * 0.30).max(2.0);
            let note_rect = Rect::from_min_max(
                Pos2::new(x + inset, top),
                Pos2::new(x + w - inset, bottom),
            );
            if note_rect.height() < 6.0 {
                continue;
            }
            let a = |v: u8| (v as f32 * dim) as u8;
            // Resplandor y cuerpo de la línea.
            painter.rect_filled(note_rect, 4.0, alpha(color, a(255)));
            // Destello breve al acertar (escala visual sin mover la nota).
            if let Some((at, j)) = g.note_anim[i] {
                if j != Judgement::Miss && at.elapsed() < Duration::from_millis(300) {
                    let t = at.elapsed().as_secs_f32() / 0.3;
                    painter.rect_filled(
                        note_rect.expand2(Vec2::new(5.0 * (1.0 - t), 2.0)),
                        8.0,
                        alpha(Color32::WHITE, (170.0 * (1.0 - t)) as u8),
                    );
                }
            }
            painter.rect_filled(
                Rect::from_min_size(
                    note_rect.min,
                    Vec2::new(note_rect.width() * 0.34, note_rect.height()),
                ),
                4.0,
                alpha(Color32::WHITE, a(85)),
            );
            if is_long {
                // Borde claro: se lee que es de mantener.
                painter.rect_stroke(
                    note_rect,
                    6.0,
                    Stroke::new(1.8_f32, alpha(Color32::WHITE, a(190))),
                );
                // Marca de fin (cola) y de ataque (cabeza).
                painter.line_segment(
                    [
                        Pos2::new(note_rect.left(), note_rect.top() + 2.0),
                        Pos2::new(note_rect.right(), note_rect.top() + 2.0),
                    ],
                    Stroke::new(3.0_f32, alpha(Color32::WHITE, a(220))),
                );
            }
            // Cabeza con el nombre de la nota.
            let head_rect = Rect::from_min_max(
                Pos2::new(note_rect.left(), (bottom - 30.0).max(note_rect.top())),
                note_rect.max,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(head_rect.left(), head_rect.bottom() - 5.0),
                    head_rect.max,
                ),
                3.0,
                alpha(Color32::BLACK, a(70)),
            );
            let name = lessons::note_name(e.target);
            let label = if note_rect.width() < 40.0 {
                name.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
            } else {
                name
            };
            if head_rect.height() >= 24.0 && note_rect.height() >= 34.0 {
                painter.text(
                    head_rect.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(12.5),
                    alpha(Color32::from_rgb(9, 13, 15), a(255)),
                );
            }
            if holding {
                // Anillo en la línea de golpeo mientras se mantiene.
                let c = Pos2::new(x + w / 2.0, hit_y);
                painter.circle_stroke(c, 15.0, Stroke::new(3.0_f32, GREEN));
                painter.circle_filled(c, 5.0, GREEN);
            }
        }

        hit_line(&painter, rect, hit_y, beats, g.flash);
        for (i, note) in whites.iter().enumerate() {
            let cx = piano_rect.left() + (i as f32 + 0.5) * white_w;
            let intensity = lane_intensity(*note);
            let r = 3.0 + 3.5 * intensity;
            let c = Pos2::new(cx, hit_y);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x, c.y - r),
                    Pos2::new(c.x + r, c.y),
                    Pos2::new(c.x, c.y + r),
                    Pos2::new(c.x - r, c.y),
                ],
                if intensity > 0.4 { accent() } else { alpha(TEXT, 90) },
                Stroke::NONE,
            ));
        }
        draw_bursts(&painter, g, |target| {
            let (x, w) = key_x(target);
            Pos2::new(x + w / 2.0, hit_y)
        });
        draw_popups(&painter, g, hit_y, |target| {
            let (x, w) = key_x(target);
            x + w / 2.0
        }, rect);

        // Piano con sombras y degradados.
        let flash = g.flash;
        painter.rect_filled(piano_rect.translate(Vec2::new(0.0, 7.0)), 10.0, Color32::from_black_alpha(110));
        for &note in &whites {
            let (x, w) = key_x(note);
            let kr = Rect::from_min_size(Pos2::new(x + 1.0, piano_rect.top()), Vec2::new(w - 2.0, piano_rect.height()));
            let mut color = Color32::from_rgb(238, 236, 229);
            if self.held_notes.contains(&note) {
                color = accent();
            }
            if let Some((t, j, at)) = flash {
                if t == note && at.elapsed() < Duration::from_millis(380) {
                    color = judgement_color(j);
                }
            }
            let rounding = egui::Rounding { nw: 2.0, ne: 2.0, sw: 7.0, se: 7.0 };
            painter.rect_filled(kr, rounding, color);
            // Sombra superior (bajo la línea) y luz inferior.
            painter.rect_filled(
                Rect::from_min_size(kr.min, Vec2::new(kr.width(), kr.height() * 0.16)),
                2.0,
                alpha(Color32::BLACK, 42),
            );
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(kr.left(), kr.bottom() - 7.0), kr.max),
                rounding,
                alpha(Color32::BLACK, 30),
            );
            // Objetivo cercano: contorno pulsante.
            if next_targets.contains(&note) {
                let pulse = 0.5 + 0.5 * (beats * std::f32::consts::TAU).sin();
                painter.rect_stroke(kr, rounding, Stroke::new(2.4_f32, alpha(accent(), (150.0 + 90.0 * pulse) as u8)));
            }
            let short_piano = kr.height() < 96.0;
            painter.text(
                Pos2::new(kr.center().x, kr.bottom() - if short_piano { 24.0 } else { 30.0 }),
                Align2::CENTER_CENTER,
                lessons::note_name(note),
                FontId::proportional(12.5),
                Color32::from_rgb(62, 68, 78),
            );
            if let Some((_, _, label)) = KEY_ROW.iter().find(|(_, semis, _)| self.octave_base as i32 + semis == note as i32) {
                let chip_r = Rect::from_center_size(
                    Pos2::new(kr.center().x, kr.bottom() - if short_piano { 10.0 } else { 13.0 }),
                    Vec2::new(19.0, 16.0),
                );
                painter.rect_filled(chip_r, 4.0, alpha(Color32::BLACK, 36));
                painter.text(chip_r.center(), Align2::CENTER_CENTER, *label, FontId::proportional(11.0), Color32::from_rgb(96, 104, 116));
            }
        }
        for note in lessons::KEYS_LOW..=72u8 {
            if !lessons::is_black(note) {
                continue;
            }
            let (x, w) = key_x(note);
            let kr = Rect::from_min_size(Pos2::new(x, piano_rect.top()), Vec2::new(w, piano_rect.height() * 0.62));
            let mut color = Color32::from_rgb(26, 29, 36);
            if self.held_notes.contains(&note) {
                color = ORANGE;
            }
            if let Some((t, j, at)) = flash {
                if t == note && at.elapsed() < Duration::from_millis(380) {
                    color = judgement_color(j);
                }
            }
            let rounding = egui::Rounding { nw: 2.0, ne: 2.0, sw: 6.0, se: 6.0 };
            painter.rect_filled(kr.translate(Vec2::new(0.0, 4.0)), rounding, Color32::from_black_alpha(120));
            painter.rect_filled(kr, rounding, color);
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(kr.left() + 3.0, kr.top() + 3.0), Vec2::new(kr.width() - 6.0, kr.height() * 0.3)),
                4.0,
                alpha(Color32::WHITE, 26),
            );
            if next_targets.contains(&note) {
                let pulse = 0.5 + 0.5 * (beats * std::f32::consts::TAU).sin();
                painter.rect_stroke(kr, rounding, Stroke::new(2.4_f32, alpha(ORANGE, (160.0 + 90.0 * pulse) as u8)));
            }
            if let Some((_, _, label)) = KEY_ROW.iter().find(|(_, semis, _)| self.octave_base as i32 + semis == note as i32) {
                painter.text(
                    Pos2::new(kr.center().x, kr.bottom() - 11.0),
                    Align2::CENTER_CENTER,
                    *label,
                    FontId::proportional(11.0),
                    MUTED,
                );
            }
        }

        // Ratón sobre el piano: pulsar ataca y soltar suelta (notas largas).
        if ui.ctx().input(|i| i.pointer.primary_released()) {
            if let Some(note) = self.mouse_held_note.take() {
                self.release_input(Mode::Keys, note, Instant::now());
            }
        }
        if let Some(pos) = pointer_just_pressed_in(ui, piano_rect) {
            let mut hit: Option<u8> = None;
            for note in lessons::KEYS_LOW..=72u8 {
                if lessons::is_black(note) {
                    let (x, w) = key_x(note);
                    let kr = Rect::from_min_size(Pos2::new(x, piano_rect.top()), Vec2::new(w, piano_rect.height() * 0.62));
                    if kr.contains(pos) {
                        hit = Some(note);
                    }
                }
            }
            if hit.is_none() {
                let idx = ((pos.x - piano_rect.left()) / white_w) as usize;
                hit = whites.get(idx.min(whites.len() - 1)).copied();
            }
            if let Some(note) = hit {
                self.handle_input(Mode::Keys, note, 105, Instant::now(), InputSource::KeyboardMouse);
                self.mouse_held_note = Some(note);
            }
        }
        rect
    }

    /// Reproductor de Pads: línea de tiempo horizontal que se desplaza
    /// hacia una línea vertical de golpeo fija (playhead con triángulo),
    /// líneas verticales de compás/beat y un carril horizontal por pad
    /// usado, con su mini-rejilla 4×4 y etiqueta a la izquierda.
    fn pads_canvas(&mut self, ui: &mut egui::Ui, height: f32) -> Rect {
        let width = ui.available_width();
        let (rect, _response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let Some(g) = &self.game else { return rect };
        let genre_c = genre_color(g.lesson.genre);
        canvas_background(&painter, rect, genre_c);
        let beats = g.display_beats();
        let flip = self.profile.settings.pad_flip;

        // Carriles: UNO POR SONIDO presente (clap/hat/snare/kick de
        // arriba abajo), agrupando los pads del mismo sonido. Antes
        // había un carril por pad (16 en «Toda la rejilla»): regresión.
        let used_pads = used_targets(g);
        let mut lanes = pad_lanes_from_targets(&used_pads);
        if lanes.is_empty() {
            lanes = vec![0];
        }

        // Zonas: pestañas+minimapa arriba, rail de botones a la izquierda,
        // etiquetas + timeline, y rejilla 4×4 GRANDE a la derecha.
        let rail_w = 38.0;
        let (timeline, grid_rect, grid_cell) = pads_layout(rect);
        // Playhead amarillo fijo al ~28% del timeline.
        let playhead_x = timeline.left() + timeline.width() * 0.28;
        // Se ven ~6 pulsos por delante del playhead.
        let px_per_beat = (timeline.width() * 0.72 / 6.0).max(36.0);
        let lane_h = timeline.height() / lanes.len() as f32;
        let lanes_h = lane_h * lanes.len() as f32;
        let lanes_top = timeline.top() + (timeline.height() - lanes_h) / 2.0;
        let lane_y = |pad: u8| -> f32 {
            let sound = lessons::pad_sound(pad);
            let idx = lanes.iter().position(|s| *s == sound).unwrap_or(0);
            lanes_top + (idx as f32 + 0.5) * lane_h
        };
        let next_targets: Vec<u8> = g
            .lesson
            .events
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                g.states[*i] == EventState::Pending && e.beat - beats >= -0.1 && e.beat - beats < 1.0
            })
            .map(|(_, e)| e.target)
            .collect();

        // --- Pestañas Tocar/Práctica + progreso ---
        let tab_y = rect.top() + 4.0;
        let mut tab_action: Option<PlayMode> = None;
        for (i, (label, mode)) in [("Tocar", PlayMode::Tocar), ("Práctica", PlayMode::Practica)]
            .iter()
            .enumerate()
        {
            let tab = Rect::from_min_size(
                Pos2::new(rect.left() + 8.0 + i as f32 * 84.0, tab_y),
                Vec2::new(80.0, 21.0),
            );
            let active = g.play_mode == *mode;
            painter.rect_filled(
                tab,
                egui::Rounding { nw: 5.0, ne: 5.0, sw: 0.0, se: 0.0 },
                if active { accent() } else { Color32::from_rgb(44, 44, 48) },
            );
            painter.text(
                tab.center(),
                Align2::CENTER_CENTER,
                *label,
                FontId::proportional(12.0),
                if active { Color32::from_rgb(9, 13, 15) } else { TEXT },
            );
            if pointer_just_pressed_in(ui, tab).is_some() && !active {
                tab_action = Some(*mode);
            }
        }
        // Minimapa superior: todas las notas como puntos por estado y
        // la ventana visible del timeline marcada.
        let minimap = Rect::from_min_max(
            Pos2::new(rect.left() + 182.0, tab_y),
            Pos2::new(rect.right() - 6.0, tab_y + 21.0),
        );
        if minimap.width() > 120.0 {
            let behind = (playhead_x - timeline.left()) / px_per_beat;
            let ahead = (timeline.right() - playhead_x) / px_per_beat;
            draw_minimap(&painter, minimap, g, beats, behind, ahead);
        }

        // --- Fondo de carriles + líneas verticales de beat/compás ---
        for (idx, sound) in lanes.iter().enumerate() {
            let y0 = lanes_top + idx as f32 * lane_h;
            let lane_rect = Rect::from_min_max(
                Pos2::new(timeline.left(), y0),
                Pos2::new(timeline.right(), y0 + lane_h),
            );
            // Carriles altos de gris neutro alterno, vacíos (referencia).
            painter.rect_filled(
                lane_rect,
                0.0,
                if idx % 2 == 0 {
                    Color32::from_rgb(38, 38, 40)
                } else {
                    Color32::from_rgb(31, 31, 33)
                },
            );
            if next_targets.iter().any(|t| lessons::pad_sound(*t) == *sound) {
                painter.rect_filled(lane_rect, 0.0, alpha(sound_color(*sound), 13));
            }
            // Línea horizontal del carril.
            painter.line_segment(
                [
                    Pos2::new(timeline.left(), y0 + lane_h / 2.0),
                    Pos2::new(timeline.right(), y0 + lane_h / 2.0),
                ],
                Stroke::new(1.0_f32, alpha(TEXT, 55)),
            );
        }
        let first_beat = (beats - (playhead_x - timeline.left()) / px_per_beat).floor() as i32;
        let last_beat = (beats + (timeline.right() - playhead_x) / px_per_beat).ceil() as i32;
        for b in first_beat..=last_beat {
            let x = playhead_x + (b as f32 - beats) * px_per_beat;
            if x < timeline.left() || x > timeline.right() {
                continue;
            }
            let is_bar = b.rem_euclid(4) == 0 && b >= 0;
            // Subdivisión de corchea, muy discreta.
            let sub_x = x + px_per_beat / 2.0;
            if sub_x <= timeline.right() {
                painter.line_segment(
                    [Pos2::new(sub_x, lanes_top), Pos2::new(sub_x, lanes_top + lanes_h)],
                    Stroke::new(1.0_f32, alpha(TEXT, 34)),
                );
            }
            painter.line_segment(
                [Pos2::new(x, lanes_top), Pos2::new(x, lanes_top + lanes_h)],
                Stroke::new(
                    if is_bar { 2.0_f32 } else { 1.0_f32 },
                    if is_bar { alpha(TEXT, 150) } else { alpha(TEXT, 62) },
                ),
            );
            if is_bar {
                painter.text(
                    Pos2::new(x + 5.0, lanes_top + 9.0),
                    Align2::LEFT_CENTER,
                    format!("{}", b / 4 + 1),
                    FontId::proportional(10.0),
                    alpha(MUTED, 190),
                );
            }
        }

        // --- Notas: cuadrados del color de su pad hacia el playhead ---
        for (i, e) in g.lesson.events.iter().enumerate() {
            let x = playhead_x + (e.beat - beats) * px_per_beat;
            if x < timeline.left() - 24.0 || x > timeline.right() + 24.0 {
                continue;
            }
            let y = lane_y(e.target);
            // Animación breve al juzgarse: acierto crece con destello,
            // fallo se sacude y encoge.
            let (anim_scale, shake, flash_a) = match g.note_anim[i] {
                Some((at, j)) if at.elapsed() < Duration::from_millis(300) => {
                    let t = at.elapsed().as_secs_f32() / 0.3;
                    if j == Judgement::Miss {
                        (1.0 - 0.25 * t, (t * 22.0).sin() * 4.0 * (1.0 - t), 0.0)
                    } else {
                        (1.0 + 0.5 * (1.0 - t), 0.0, 190.0 * (1.0 - t))
                    }
                }
                _ => (1.0, 0.0, 0.0),
            };
            let size = 14.0 * anim_scale;
            let note_rect =
                Rect::from_center_size(Pos2::new(x + shake, y), Vec2::splat(size));
            let (color, dim) = match g.states[i] {
                EventState::Pending => (pad_color(e.target), 1.0),
                EventState::Hit(j) => {
                    (judgement_color(j), (1.0 + (e.beat - beats) * 1.2).clamp(0.0, 1.0))
                }
                EventState::Missed => {
                    (RED, (0.9 + (e.beat - beats)).clamp(0.2, 0.9))
                }
                EventState::Previewed => (GREEN, 0.95),
            };
            if dim <= 0.02 {
                continue;
            }
            let near = (1.0 - ((e.beat - beats).abs() / 1.5)).clamp(0.0, 1.0);
            if near > 0.55 && g.states[i] == EventState::Pending {
                painter.rect_stroke(
                    note_rect.expand(3.0),
                    3.0,
                    Stroke::new(1.4_f32, alpha(color, (190.0 * near) as u8)),
                );
            }
            painter.rect_filled(note_rect, 2.0, alpha(color, (255.0 * dim) as u8));
            if flash_a > 1.0 {
                painter.rect_filled(
                    note_rect.expand(3.0),
                    3.0,
                    alpha(Color32::WHITE, flash_a as u8),
                );
            }
        }

        // --- Playhead vertical fijo con triángulo, pulsa con el beat ---
        let phase = beats.fract().abs();
        let pulse = (1.0 - phase).powf(2.0);
        let mut head_color = PLAYHEAD;
        if let Some((_, j, at)) = g.flash {
            if at.elapsed() < Duration::from_millis(260) {
                head_color = judgement_color(j);
            }
        }
        for (wdt, a) in [(7.0f32, 52u8), (1.8, 255)] {
            let alpha_v = if a == 255 { 255 } else { (a as f32 * (0.45 + 0.55 * pulse)) as u8 };
            painter.line_segment(
                [
                    Pos2::new(playhead_x, lanes_top - 6.0),
                    Pos2::new(playhead_x, lanes_top + lanes_h + 6.0),
                ],
                Stroke::new(wdt + pulse * 1.6, alpha(head_color, alpha_v)),
            );
        }
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(playhead_x - 6.0, lanes_top - 11.0),
                Pos2::new(playhead_x + 6.0, lanes_top - 11.0),
                Pos2::new(playhead_x, lanes_top - 2.0),
            ],
            head_color,
            Stroke::NONE,
        ));

        // --- Etiquetas de carril: sonido + mini-rejilla + pads usados ---
        // (la rejilla 4×4 GRANDE y clicable va a la derecha, sin encoger)
        let mut clicked_pad: Option<u8> = None;
        for (idx, sound_id) in lanes.iter().enumerate() {
            let y = lanes_top + (idx as f32 + 0.5) * lane_h;
            let color = sound_color(*sound_id);
            let sound = ["KICK", "SNARE", "HAT", "CLAP"][*sound_id as usize];
            let pads_of_sound: Vec<u8> = used_pads
                .iter()
                .copied()
                .filter(|pad| lessons::pad_sound(*pad) == *sound_id)
                .collect();
            let is_next_lane = next_targets
                .iter()
                .any(|t| lessons::pad_sound(*t) == *sound_id);
            let label_x = rect.left() + rail_w + 8.0;
            painter.text(
                Pos2::new(label_x, y - lane_h * 0.22),
                Align2::LEFT_CENTER,
                sound,
                FontId::proportional(12.5),
                if is_next_lane { color } else { TEXT },
            );
            // Mini-rejilla 4×4: qué pads de este sonido se usan.
            let mini = 7.0f32;
            let mini_gap = 2.0f32;
            let mini_origin = Pos2::new(label_x, y - lane_h * 0.22 + 12.0);
            for pad in 0..16u8 {
                let (col, row) = pad_display_pos(pad, flip);
                let cell = Rect::from_min_size(
                    Pos2::new(
                        mini_origin.x + col as f32 * (mini + mini_gap),
                        mini_origin.y + row as f32 * (mini + mini_gap),
                    ),
                    Vec2::splat(mini),
                );
                if pads_of_sound.contains(&pad) {
                    painter.rect_filled(cell, 2.0, color);
                } else {
                    painter.rect_filled(cell, 2.0, alpha(TEXT, 34));
                }
            }
            let pads_text = pads_of_sound
                .iter()
                .map(|pad| format!("{}", pad + 1))
                .collect::<Vec<_>>()
                .join("·");
            painter.text(
                Pos2::new(label_x + 4.0 * (mini + mini_gap) + 6.0, mini_origin.y + 16.0),
                Align2::LEFT_CENTER,
                pads_text,
                FontId::proportional(11.0),
                alpha(MUTED, 200),
            );
            // Ratón: clic en el carril golpea el pad pendiente más
            // cercano de ese sonido (o el primero usado si no hay).
            let lane_click = Rect::from_min_max(
                Pos2::new(rect.left() + rail_w, y - lane_h / 2.0),
                Pos2::new(timeline.right(), y + lane_h / 2.0),
            );
            if pointer_just_pressed_in(ui, lane_click).is_some() {
                let nearest = g
                    .lesson
                    .events
                    .iter()
                    .enumerate()
                    .filter(|(i, e)| {
                        g.states[*i] == EventState::Pending
                            && lessons::pad_sound(e.target) == *sound_id
                    })
                    .min_by(|(_, a), (_, b)| {
                        (a.beat - beats)
                            .abs()
                            .partial_cmp(&(b.beat - beats).abs())
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(_, e)| e.target);
                clicked_pad = nearest.or_else(|| pads_of_sound.first().copied());
            }
        }

        // --- Rejilla 4×4 GRANDE: protagonista junto al timeline ---
        // Pad con su color y nombre; el que toca lleva marco blanco
        // pulsante, el tocado se ilumina y todos son clicables.
        {
            let used = used_targets(g);
            let earliest = g
                .lesson
                .events
                .iter()
                .enumerate()
                .filter(|(i, _)| g.states[*i] == EventState::Pending)
                .map(|(_, e)| e.beat)
                .fold(f32::INFINITY, f32::min);
            let gap = 6.0;
            let grid_side = grid_cell * 4.0 + gap * 3.0;
            let origin = Pos2::new(
                grid_rect.center().x - grid_side / 2.0,
                grid_rect.center().y - grid_side / 2.0,
            );
            let pulse = 0.5 + 0.5 * (beats * std::f32::consts::TAU).sin();
            for pad in 0..16u8 {
                let (col, row) = pad_display_pos(pad, flip);
                let pr = Rect::from_min_size(
                    Pos2::new(
                        origin.x + col as f32 * (grid_cell + gap),
                        origin.y + row as f32 * (grid_cell + gap),
                    ),
                    Vec2::splat(grid_cell),
                );
                let color = pad_color(pad);
                let is_used = used.contains(&pad);
                let is_next = next_targets.contains(&pad)
                    || g.lesson.events.iter().enumerate().any(|(i, e)| {
                        g.states[i] == EventState::Pending
                            && e.target == pad
                            && (e.beat - earliest).abs() < 0.001
                    });
                let held = self.held_pads.contains(&pad);
                let flash = g
                    .flash
                    .filter(|(t, _, at)| *t == pad && at.elapsed() < Duration::from_millis(380));
                // En vista previa, el pad que suena ahora se ilumina.
                let sounding = g.phase == Phase::Preview
                    && g.lesson.events.iter().enumerate().any(|(i, e)| {
                        g.states[i] == EventState::Previewed
                            && e.target == pad
                            && (beats - e.beat).abs() < 0.18
                    });
                if is_next && !held {
                    painter.rect_filled(
                        pr.expand(3.0 + 2.0 * pulse),
                        8.0,
                        alpha(color, (110.0 + 70.0 * pulse) as u8),
                    );
                }
                // En reposo: gris oscuro con franja de su color (como la
                // rejilla de posición de la referencia). Pleno color
                // solo el que toca, el tocado y el que suena.
                let fill = if held || sounding {
                    Color32::WHITE
                } else if let Some((_, j, _)) = flash {
                    judgement_color(j)
                } else if is_next {
                    shade(color, 0.62)
                } else if is_used {
                    lerp_color(Color32::from_rgb(42, 42, 45), color, 0.17)
                } else {
                    Color32::from_rgb(52, 52, 55)
                };
                painter.rect_filled(pr, 6.0, fill);
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(pr.left(), pr.bottom() - 5.0),
                        pr.max,
                    ),
                    3.0,
                    alpha(color, if is_used { 235 } else { 120 }),
                );
                if is_next || held {
                    painter.rect_stroke(
                        pr.expand(1.5),
                        7.0,
                        Stroke::new(2.4_f32, Color32::WHITE),
                    );
                } else {
                    painter.rect_stroke(
                        pr,
                        6.0,
                        Stroke::new(1.0_f32, alpha(color, if is_used { 200 } else { 90 })),
                    );
                }
                let ink = if held || sounding || flash.is_some() {
                    Color32::from_rgb(9, 13, 15)
                } else if is_used {
                    color
                } else {
                    alpha(TEXT, 165)
                };
                painter.text(
                    Pos2::new(pr.left() + 9.0, pr.top() + 15.0),
                    Align2::LEFT_CENTER,
                    lessons::pad_sound_name(pad).to_uppercase(),
                    FontId::proportional((grid_cell * 0.17).clamp(10.0, 14.0)),
                    ink,
                );
                painter.text(
                    Pos2::new(pr.left() + 9.0, pr.bottom() - 14.0),
                    Align2::LEFT_CENTER,
                    if grid_cell >= 68.0 {
                        format!("Pad {}", pad + 1)
                    } else {
                        format!("{}", pad + 1)
                    },
                    FontId::proportional(11.5),
                    alpha(ink, 210),
                );
                painter.text(
                    Pos2::new(pr.right() - 9.0, pr.bottom() - 14.0),
                    Align2::RIGHT_CENTER,
                    PAD_KEYS[pad as usize].1,
                    FontId::proportional(11.5),
                    alpha(ink, 210),
                );
                if pointer_just_pressed_in(ui, pr).is_some() {
                    clicked_pad = Some(pad);
                }
            }
        }

        // --- Botones circulares: atrás / pausa / reiniciar ---
        let mut rail_action: Option<&str> = None;
        let paused = g.phase == Phase::Paused;
        for (i, (icon, action, color)) in [
            ("back", "exit", ORANGE),
            (if paused { "play" } else { "pause" }, "pause", accent()),
            ("repeat", "restart", accent()),
        ]
        .iter()
        .enumerate()
        {
            let c = Pos2::new(
                rect.left() + rail_w / 2.0,
                rect.bottom() - 40.0 - (2 - i) as f32 * 46.0,
            );
            painter.circle_stroke(c, 16.0, Stroke::new(2.0_f32, *color));
            painter.circle_filled(c, 16.0, alpha(*color, 60));
            draw_icon(
                &painter,
                Rect::from_center_size(c, Vec2::splat(18.0)),
                icon,
                *color,
            );
            let hit = Rect::from_center_size(c, Vec2::splat(38.0));
            if pointer_just_pressed_in(ui, hit).is_some() {
                rail_action = Some(action);
            }
        }

        // Juicios y partículas sobre el playhead, sin tapar la timeline.
        draw_bursts(&painter, g, |target| Pos2::new(playhead_x, lane_y(target)));
        draw_popups(&painter, g, lanes_top + 64.0, |_| playhead_x, rect);

        if let Some(mode) = tab_action {
            if let Some(g) = &mut self.game {
                let preview = g.is_preview_context();
                g.restart_mode(preview, mode);
            }
        }
        match rail_action {
            Some("exit") => {
                self.exit_game(Mode::Pads);
            }
            Some("pause") => {
                if let Some(g) = &mut self.game {
                    if g.phase == Phase::Paused {
                        g.resume();
                    } else {
                        g.pause();
                    }
                }
            }
            Some("restart") => {
                if let Some(g) = &mut self.game {
                    let preview = g.is_preview_context();
                    g.restart(preview);
                }
            }
            _ => {}
        }
        if let Some(pad) = clicked_pad {
            let phase = self.game.as_ref().map(|g| g.phase);
            if matches!(phase, Some(Phase::Playing) | Some(Phase::Preview)) {
                self.handle_input(Mode::Pads, pad, 112, Instant::now(), InputSource::KeyboardMouse);
                self.release_input(Mode::Pads, pad, Instant::now());
            }
        }
        rect
    }

}


// ---------- «Mis canciones» ----------

/// Abre una URL en el navegador del sistema, sin dependencias.
fn open_external(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("No se pudo abrir el navegador: {e}"))
}

/// Selector de archivos nativo del sistema, sin dependencias nuevas:
/// `osascript` en Mac, PowerShell/WinForms en Windows y `zenity` en
/// Linux. Bloquea hasta que el usuario elige o cancela: llamarlo
/// siempre desde un hilo aparte. Cancelar = Ok(None), sin error.
fn pick_file_native() -> Result<Option<std::path::PathBuf>, String> {
    #[cfg(target_os = "macos")]
    {
        // Sin «of type»: con UTIs/extensiones a medias, Finder deja en
        // gris archivos válidos (p. ej. .m4a) y parece que no se puede
        // subir nada. Sin filtro se elige lo que sea y el importador ya
        // dice en español si el formato no vale. La app no va firmada
        // ni en sandbox, así que osascript no necesita permisos extra.
        let script = "POSIX path of (choose file with prompt \
                      \"Elige una canción (MIDI o audio MP3, WAV, OGG, FLAC, M4A)\")";
        let out = std::process::Command::new("osascript")
            .args(["-e", script])
            .output()
            .map_err(|e| {
                profile::log_line(&format!("selector de archivos (osascript): {e}"));
                "No se pudo abrir el selector de archivos. Arrastra el archivo a la ventana o pega su ruta.".to_string()
            })?;
        if out.status.success() {
            // Stdout tal cual (solo cae el salto final): espacios y
            // acentos de la ruta quedan intactos.
            return Ok(songs::picker_output_path(&String::from_utf8_lossy(&out.stdout)));
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        // Cancelar en AppleScript: error -128 «User canceled».
        if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("cancel") {
            return Ok(None);
        }
        profile::log_line(&format!("selector de archivos (osascript): {stderr}"));
        return Err(
            "No se pudo abrir el selector de archivos. Arrastra el archivo a la ventana o pega su ruta."
                .into(),
        );
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // Script fijo, sin datos del usuario que escapar. OutputEncoding
        // a UTF-8 para que una ruta con acentos no llegue rota.
        let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.OpenFileDialog
$d.Title = 'Elige una canción para Ritmia'
$d.Filter = 'Canciones (MIDI y audio)|*.mid;*.midi;*.mp3;*.wav;*.wave;*.ogg;*.oga;*.flac;*.m4a;*.aac|Todos los archivos|*.*'
$d.Multiselect = $false
if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { [Console]::Out.Write($d.FileName) }
"#;
        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-STA", "-Command", script])
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW: sin consola fugaz
        let out = cmd.output().map_err(|e| {
            profile::log_line(&format!("selector de archivos (powershell): {e}"));
            "No se pudo abrir el selector de archivos. Arrastra el archivo a la ventana o pega su ruta.".to_string()
        })?;
        if out.status.success() {
            // Vacío = canceló el diálogo.
            return Ok(songs::picker_output_path(&String::from_utf8_lossy(&out.stdout)));
        }
        profile::log_line(&format!(
            "selector de archivos (powershell): {}",
            String::from_utf8_lossy(&out.stderr)
        ));
        return Err(
            "No se pudo abrir el selector de archivos. Arrastra el archivo a la ventana o pega su ruta."
                .into(),
        );
    }
    #[cfg(target_os = "linux")]
    {
        let out = std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--title=Elige una canción para Ritmia",
                "--file-filter=Canciones (MIDI y audio) | *.mid *.midi *.mp3 *.wav *.wave *.ogg *.oga *.flac *.m4a *.aac",
                "--file-filter=Todos los archivos | *",
            ])
            .output()
            .map_err(|e| {
                profile::log_line(&format!("selector de archivos (zenity): {e}"));
                if e.kind() == std::io::ErrorKind::NotFound {
                    "No se encontró «zenity», que es lo que abre el selector de archivos en Linux. Instálalo o, mientras tanto, arrastra el archivo a la ventana o pega su ruta.".to_string()
                } else {
                    "No se pudo abrir el selector de archivos. Arrastra el archivo a la ventana o pega su ruta.".to_string()
                }
            })?;
        if out.status.success() {
            return Ok(songs::picker_output_path(&String::from_utf8_lossy(&out.stdout)));
        }
        // Zenity devuelve 1 al cancelar (a veces con avisos Gtk en stderr).
        if out.status.code() == Some(1) {
            return Ok(None);
        }
        profile::log_line(&format!(
            "selector de archivos (zenity): {}",
            String::from_utf8_lossy(&out.stderr)
        ));
        return Err(
            "No se pudo abrir el selector de archivos. Arrastra el archivo a la ventana o pega su ruta."
                .into(),
        );
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Err("En este sistema no hay selector de archivos: arrastra el archivo a la ventana o pega su ruta.".into())
    }
}

fn file_title(path: &std::path::Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Canción importada")
        .replace(['_', '-'], " ")
}

impl RitmiaApp {
    fn save_songs(&mut self) {
        if self.demo {
            return; // capturas demo: nunca se guarda nada
        }
        if let Err(e) = self.songs.library.save() {
            self.songs.error = Some(e);
        }
    }

    /// Salir de una partida: a «Mis canciones» si era una canción
    /// importada; si no, a la biblioteca del modo.
    fn exit_game(&mut self, mode: Mode) {
        self.listen = None;
        self.game = None;
        self.mouse_held_note = None;
        self.held_notes.clear();
        self.held_pads.clear();
        self.audio.clear_music();
        self.audio.stop_sample();
        self.flush_practice_time();
        if self.song_playback.take().is_some() {
            self.nav_to(Screen::Songs);
        } else {
            self.open_library(Some(mode), None);
        }
    }

    // ----- importación de archivos -----

    /// Botón «Elegir archivo…» (y clic en la zona de arrastre): abre el
    /// selector nativo en un hilo aparte y, al elegir, entra por el
    /// mismo flujo que arrastrar/pegar. Cancelar no dice nada.
    fn open_file_picker(&mut self) {
        if self.songs.picker_rx.is_some() {
            return; // ya hay un selector abierto: no apilar ventanas
        }
        if self.songs.busy.is_some() {
            self.songs.error =
                Some("Espera a que termine la importación en curso.".into());
            return;
        }
        self.songs.error = None;
        self.songs.notice = None;
        self.songs.busy = Some("Eligiendo archivo…".into());
        let (tx, rx) = std::sync::mpsc::channel();
        self.songs.picker_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(pick_file_native());
        });
    }

    fn start_import_path(&mut self, path: std::path::PathBuf) {
        if self.songs.busy.is_some() {
            self.songs.error =
                Some("Espera a que termine la importación en curso.".into());
            return;
        }
        // Ruta pegada mal o archivo movido: mensaje claro al momento,
        // sin esperar al hilo ni enseñar el error crudo del sistema.
        if path.is_dir() {
            self.songs.error = Some(format!(
                "«{}» es una carpeta: elige el archivo de la canción.",
                path.display()
            ));
            return;
        }
        if !path.exists() {
            self.songs.error = Some(format!(
                "No encuentro «{}»: el archivo ya no está ahí. Revisa la ruta o pulsa «Elegir archivo…».",
                path.display()
            ));
            return;
        }
        self.songs.error = None;
        self.songs.notice = None;
        self.songs.busy = Some(format!(
            "Importando «{}»…",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("archivo")
        ));
        let (tx, rx) = std::sync::mpsc::channel();
        self.songs.job_rx = Some(rx);
        std::thread::spawn(move || {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let title = file_title(&path);
            let result = match ext.as_str() {
                "mid" | "midi" => songs::parse_midi_file(&path).map(|midi| {
                    let track = midi
                        .tracks
                        .iter()
                        .enumerate()
                        .max_by_key(|(_, t)| t.notes.len())
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    let mode = midi
                        .tracks
                        .get(track)
                        .map(|t| t.suggested_mode())
                        .unwrap_or(SongMode::Keys);
                    PendingImport::Midi {
                        src: path,
                        title,
                        midi,
                        track,
                        mode,
                        difficulty: ChartDifficulty::Normal,
                    }
                }),
                "wav" | "wave" | "mp3" | "ogg" | "oga" | "flac" | "m4a" | "aac" => {
                    songs::decode_audio_file(&path).map(|wav| {
                        let wav = std::sync::Arc::new(wav);
                        let (analysis, error) = match songs::analyze_audio(
                            &wav,
                            SongMode::Pads,
                            ChartDifficulty::Normal,
                            0.5,
                        ) {
                            Ok(a) => (Some(a), None),
                            Err(e) => (None, Some(e)),
                        };
                        PendingImport::Audio {
                            src: path,
                            title,
                            wav,
                            mode: SongMode::Pads,
                            difficulty: ChartDifficulty::Normal,
                            sensitivity: 0.5,
                            analysis,
                            error,
                            dirty: false,
                        }
                    })
                }
                _ => Err(if ext.is_empty() {
                    "El archivo no tiene extensión; elige un MIDI (.mid) o audio MP3, WAV, OGG, FLAC o M4A.".into()
                } else {
                    format!(
                        "Formato .{ext} no soportado; elige un MIDI (.mid) o audio MP3, WAV, OGG, FLAC o M4A."
                    )
                }),
            };
            let _ = tx.send(SongJob::Import(result));
        });
    }

    fn reanalyze_pending_audio(&mut self) {
        if self.songs.busy.is_some() {
            return; // p. ej. selector de archivos abierto (no es modal en Mac)
        }
        let Some(PendingImport::Audio { wav, mode, difficulty, sensitivity, .. }) =
            &self.songs.pending
        else {
            return;
        };
        let (wav, mode, difficulty, sensitivity) =
            (wav.clone(), *mode, *difficulty, *sensitivity);
        self.songs.busy = Some("Analizando el audio…".into());
        let (tx, rx) = std::sync::mpsc::channel();
        self.songs.job_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(SongJob::Analyze(songs::analyze_audio(
                &wav, mode, difficulty, sensitivity,
            )));
        });
    }

    fn save_pending_import(&mut self) {
        // Primero se construye la entrada sin consumir el borrador: si
        // algo falla, el panel sigue ahí para corregirlo.
        let built = match &self.songs.pending {
            Some(PendingImport::Midi { src, title, midi, track, mode, difficulty }) => {
                match songs::chart_from_midi(midi, Some(*track), Some(*mode), *difficulty) {
                    Ok(chart) => {
                        let mut entry = SongEntry::new(
                            title.trim().to_string(),
                            SongOrigin::ArchivoMidi,
                            *mode,
                            chart.bpm,
                        );
                        entry.difficulty = *difficulty;
                        entry.chart = Some(chart);
                        Ok((src.clone(), entry))
                    }
                    Err(e) => Err(e),
                }
            }
            Some(PendingImport::Audio {
                src,
                title,
                mode,
                difficulty,
                analysis,
                dirty,
                ..
            }) => {
                if *dirty {
                    Err("Has cambiado modo/dificultad/sensibilidad: pulsa «Volver a analizar» antes de guardar.".into())
                } else if let Some(a) = analysis {
                    let mut entry = SongEntry::new(
                        title.trim().to_string(),
                        SongOrigin::ArchivoAudio,
                        *mode,
                        a.bpm,
                    );
                    entry.difficulty = *difficulty;
                    entry.offset_ms = a.offset_secs * 1000.0;
                    entry.chart = Some(a.chart.clone());
                    Ok((src.clone(), entry))
                } else {
                    Err("Todavía no hay chart: ajusta la sensibilidad y vuelve a analizar.".into())
                }
            }
            None => return,
        };
        let (src, mut entry) = match built {
            Ok(v) => v,
            Err(e) => {
                self.songs.error = Some(e);
                return;
            }
        };
        if entry.title.is_empty() {
            entry.title = file_title(&src);
        }
        // Copia a la biblioteca: la canción no depende de la ruta original.
        if self.demo {
            entry.path = Some(src.display().to_string());
        } else {
            match songs::copy_import_to_library(&src) {
                Ok(dest) => entry.path = Some(dest.display().to_string()),
                Err(e) => {
                    self.songs.error = Some(e);
                    return;
                }
            }
        }
        let title = entry.title.clone();
        self.songs.library.add(entry);
        self.songs.pending = None;
        self.songs.error = None;
        self.save_songs();
        self.songs.notice = Some(format!(
            "«{title}» guardada en Mis canciones (archivo copiado a tu biblioteca)."
        ));
    }

    // ----- enlaces Spotify / YouTube -----

    fn start_link_import(&mut self) {
        if self.songs.busy.is_some() {
            self.songs.error = Some("Espera a que termine el trabajo en curso.".into());
            return;
        }
        let link = match songs::parse_link(&self.songs.link_input) {
            Ok(l) => l,
            Err(e) => {
                self.songs.error = Some(e);
                return;
            }
        };
        self.songs.error = None;
        self.songs.notice = None;
        self.songs.busy = Some("Consultando el enlace (oEmbed oficial)…".into());
        let (tx, rx) = std::sync::mpsc::channel();
        self.songs.job_rx = Some(rx);
        std::thread::spawn(move || {
            let result = songs::fetch_oembed(&link);
            let _ = tx.send(SongJob::OEmbed { link, result });
        });
    }

    fn save_link_draft(&mut self) {
        let Some(draft) = self.songs.link_draft.take() else { return };
        let origin = match draft.link.platform {
            LinkPlatform::Spotify => SongOrigin::LinkSpotify,
            LinkPlatform::YouTube => SongOrigin::LinkYouTube,
        };
        let mut entry = SongEntry::new(
            if draft.title.trim().is_empty() {
                "Canción enlazada".to_string()
            } else {
                draft.title.trim().to_string()
            },
            origin,
            draft.mode,
            draft.bpm,
        );
        entry.url = Some(draft.link.canonical_url.clone());
        entry.platform_id = Some(draft.link.id.clone());
        if !draft.author.trim().is_empty() {
            entry.author = Some(draft.author.trim().to_string());
        }
        entry.offset_ms = draft.offset_ms;
        if let Some(other_id) = &draft.associate {
            if let Some(other) = self.songs.library.get(other_id) {
                if let Some(chart) = &other.chart {
                    entry.mode = chart.mode;
                    entry.tempo_bpm = chart.bpm;
                    entry.chart = Some(chart.clone());
                }
            }
        }
        let title = entry.title.clone();
        let has_chart = entry.chart.is_some();
        self.songs.library.add(entry);
        self.songs.link_input.clear();
        self.save_songs();
        self.songs.notice = Some(if has_chart {
            format!("«{title}» guardada con su chart. Al tocarla se abre el reproductor oficial en tu navegador.")
        } else {
            format!("«{title}» guardada sin chart: graba los golpes con «Grabar golpes» mientras suena.")
        });
    }

    // ----- trabajos en segundo plano -----

    fn poll_song_jobs(&mut self, ctx: &egui::Context) {
        // Selector de archivos: al elegir, mismo flujo que arrastrar;
        // cancelar es silencio (ni error ni aviso).
        let picked = self.songs.picker_rx.as_ref().map(|rx| rx.try_recv());
        match picked {
            Some(Ok(result)) => {
                self.songs.picker_rx = None;
                self.songs.busy = None;
                match result {
                    Ok(Some(path)) => self.start_import_path(path),
                    Ok(None) => {}
                    Err(e) => self.songs.error = Some(e),
                }
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.songs.picker_rx = None;
                self.songs.busy = None;
                self.songs.error = Some(
                    "No se pudo abrir el selector de archivos. Arrastra el archivo a la ventana o pega su ruta."
                        .into(),
                );
            }
            _ => {}
        }
        let mut jobs = Vec::new();
        if let Some(rx) = &self.songs.job_rx {
            while let Ok(job) = rx.try_recv() {
                jobs.push(job);
            }
        }
        if jobs.is_empty() {
            if self.songs.busy.is_some() {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
            return;
        }
        for job in jobs {
            self.songs.busy = None;
            match job {
                SongJob::Import(Ok(pending)) => {
                    self.songs.pending = Some(pending);
                    self.go(Screen::Songs);
                }
                SongJob::Import(Err(e)) => self.songs.error = Some(e),
                SongJob::Analyze(result) => {
                    if let Some(PendingImport::Audio { analysis, error, dirty, .. }) =
                        &mut self.songs.pending
                    {
                        match result {
                            Ok(a) => {
                                *analysis = Some(a);
                                *error = None;
                            }
                            Err(e) => {
                                *analysis = None;
                                *error = Some(e);
                            }
                        }
                        *dirty = false;
                    }
                }
                SongJob::OEmbed { link, result } => {
                    let (title, author) = match result {
                        Ok(info) => (info.title, info.author),
                        Err(_) => {
                            self.songs.notice = Some(
                                "No se pudo consultar el título (¿sin conexión?): ponlo a mano y guarda igual."
                                    .into(),
                            );
                            (
                                match link.platform {
                                    LinkPlatform::Spotify => "Canción de Spotify".into(),
                                    LinkPlatform::YouTube => "Vídeo de YouTube".into(),
                                },
                                String::new(),
                            )
                        }
                    };
                    self.songs.link_draft = Some(LinkDraft {
                        link,
                        title,
                        author,
                        mode: SongMode::Pads,
                        bpm: 120.0,
                        offset_ms: 0.0,
                        associate: None,
                    });
                }
            }
        }
    }

    // ----- jugar una canción -----

    fn start_song(&mut self, entry_id: &str, play_mode: PlayMode, preview: bool) {
        self.start_song_loop(entry_id, play_mode, preview, None);
    }

    fn start_song_loop(
        &mut self,
        entry_id: &str,
        play_mode: PlayMode,
        preview: bool,
        loop_range: Option<LoopRange>,
    ) {
        let Some(entry) = self.songs.library.get(entry_id).cloned() else { return };
        let Some(chart) = entry.chart.clone().filter(|c| !c.events.is_empty()) else {
            self.songs.error = Some(
                "Esta canción aún no tiene chart: graba los golpes o asóciale uno al importar el enlace."
                    .into(),
            );
            return;
        };
        self.songs.error = None;
        let kind = match entry.origin {
            SongOrigin::ArchivoAudio => {
                let decoded = entry
                    .path
                    .as_deref()
                    .ok_or_else(|| "La canción no tiene archivo guardado.".to_string())
                    .and_then(|p| songs::decode_audio_file(std::path::Path::new(p)));
                match decoded {
                    Ok(wav) => PlaybackKind::Audio {
                        samples: std::sync::Arc::new(wav.samples),
                        sample_rate: wav.sample_rate,
                        offset_secs: entry.offset_ms / 1000.0,
                    },
                    Err(e) => {
                        self.songs.notice = Some(format!(
                            "No se pudo reproducir el archivo ({e}); suena la base generada."
                        ));
                        PlaybackKind::Generated
                    }
                }
            }
            SongOrigin::LinkSpotify | SongOrigin::LinkYouTube => {
                let url = entry.url.clone().unwrap_or_default();
                if let Err(e) = open_external(&url) {
                    self.songs.error = Some(e);
                    return;
                }
                self.songs.notice = Some(
                    "Reproductor oficial abierto en tu navegador: dale al play durante la cuenta atrás y ajusta el desfase con −100/+100 ms si hace falta."
                        .into(),
                );
                // Sin pantalla de posición: la cuenta atrás manda.
                self.suppress_position = true;
                PlaybackKind::Link { url }
            }
            SongOrigin::ArchivoMidi | SongOrigin::Grabada => PlaybackKind::Generated,
        };
        self.song_playback = Some(SongPlayback {
            entry_id: entry.id.clone(),
            kind,
            sample_playing: false,
            last_beats: -4.0,
            last_tempo_pct: 100.0,
        });
        // Lección sintética: id/título filtrados a 'static (una copia
        // pequeña por partida, como permite el diseño de Lesson).
        let lesson = Lesson {
            id: Box::leak(entry.id.clone().into_boxed_str()),
            mode: chart.mode.to_mode(),
            title: Box::leak(entry.title.clone().into_boxed_str()),
            desc: Box::leak(
                format!("Mis canciones · {}", entry.origin.label()).into_boxed_str(),
            ),
            bpm: if chart.bpm > 0.0 { chart.bpm } else { entry.tempo_bpm },
            difficulty: match entry.difficulty {
                ChartDifficulty::Facil => 2,
                ChartDifficulty::Normal => 3,
                ChartDifficulty::Completo => 4,
            },
            drill: false,
            genre: "mis canciones",
            events: chart.to_events(),
        };
        let link_offset_ms = if matches!(
            self.song_playback.as_ref().map(|p| &p.kind),
            Some(PlaybackKind::Link { .. })
        ) {
            entry.offset_ms
        } else {
            0.0
        };
        self.start_lesson(lesson, preview, play_mode, 4, loop_range);
        if link_offset_ms != 0.0 {
            if let Some(g) = &mut self.game {
                g.offset_beats -= link_offset_ms / 1000.0 * g.beats_per_sec();
            }
        }
    }

    // ----- grabación a golpes (tap recording) -----

    fn open_tap_new(&mut self) {
        self.songs.tap = Some(TapUi {
            target_id: None,
            title: "Canción grabada a golpes".into(),
            mode: SongMode::Pads,
            bpm: 120.0,
            offset_ms: 0.0,
            recorder: TapRecorder::new(SongMode::Pads, 120.0),
            started: None,
            source: TapSource::Metronome,
            last_click_beat: i32::MIN,
            quantize: true,
        });
    }

    fn open_tap_for_entry(&mut self, entry_id: &str) {
        let Some(entry) = self.songs.library.get(entry_id).cloned() else { return };
        let source = match entry.origin {
            SongOrigin::ArchivoAudio => TapSource::AudioFile {
                path: entry.path.clone().unwrap_or_default(),
                offset_secs: entry.offset_ms / 1000.0,
            },
            SongOrigin::LinkSpotify | SongOrigin::LinkYouTube => TapSource::Link {
                url: entry.url.clone().unwrap_or_default(),
            },
            _ => TapSource::Metronome,
        };
        self.songs.tap = Some(TapUi {
            target_id: Some(entry.id.clone()),
            title: entry.title.clone(),
            mode: entry.mode,
            bpm: entry.tempo_bpm.clamp(40.0, 220.0),
            offset_ms: 0.0,
            recorder: TapRecorder::new(entry.mode, entry.tempo_bpm),
            started: None,
            source,
            last_click_beat: i32::MIN,
            quantize: true,
        });
    }

    fn tap_start(&mut self) {
        let Some(tap) = &mut self.songs.tap else { return };
        tap.recorder = TapRecorder::new(tap.mode, tap.bpm)
            .with_offset(tap.offset_ms / 1000.0);
        tap.last_click_beat = i32::MIN;
        let source = tap.source.clone();
        tap.started = Some(Instant::now());
        match source {
            TapSource::AudioFile { path, offset_secs } => {
                match songs::decode_audio_file(std::path::Path::new(&path)) {
                    Ok(wav) => {
                        self.audio.play_sample(
                            std::sync::Arc::new(wav.samples),
                            wav.sample_rate,
                            offset_secs,
                            0.0,
                            1.0,
                        );
                    }
                    Err(e) => {
                        self.songs.error = Some(format!(
                            "No se pudo reproducir el archivo para grabar ({e}); suena el metrónomo."
                        ));
                        if let Some(tap) = &mut self.songs.tap {
                            tap.source = TapSource::Metronome;
                        }
                    }
                }
            }
            TapSource::Link { url } => {
                if let Err(e) = open_external(&url) {
                    self.songs.error = Some(e);
                } else {
                    self.songs.notice = Some(
                        "Reproductor oficial abierto en tu navegador: dale al play y toca los golpes encima; ajusta el desfase si van corridos."
                            .into(),
                    );
                }
            }
            TapSource::Metronome => {}
        }
    }

    fn tap_stop(&mut self) {
        if let Some(tap) = &mut self.songs.tap {
            tap.started = None;
        }
        self.audio.stop_sample();
    }

    /// Golpe durante la grabación (MIDI, teclado o ratón). Suena siempre;
    /// se graba solo si la grabación está en marcha y el modo coincide.
    fn tap_hit(&mut self, mode: Mode, target: u8, velocity: u8, at: Instant) {
        match mode {
            Mode::Keys => self.audio.piano(target, velocity),
            Mode::Pads => self.audio.drum(target, velocity),
        }
        if let Some(tap) = &mut self.songs.tap {
            if tap.mode.to_mode() != mode {
                return;
            }
            if let Some(started) = tap.started {
                let secs = at.duration_since(started).as_secs_f32();
                tap.recorder.offset_secs = tap.offset_ms / 1000.0;
                tap.recorder.bpm = tap.bpm;
                tap.recorder.tap_at_secs(secs, target, velocity);
            }
        }
    }

    fn tap_tick(&mut self, ctx: &egui::Context) {
        let mut click: Option<bool> = None;
        if let Some(tap) = &mut self.songs.tap {
            if let Some(started) = tap.started {
                ctx.request_repaint();
                if matches!(tap.source, TapSource::Metronome) {
                    let beats = started.elapsed().as_secs_f32() * tap.bpm / 60.0;
                    let beat = beats.floor() as i32;
                    if beat != tap.last_click_beat {
                        tap.last_click_beat = beat;
                        click = Some(beat.rem_euclid(4) == 0);
                    }
                }
            }
        }
        if let Some(accent_click) = click {
            self.audio.click(accent_click);
        }
    }

    /// Teclado para grabar golpes (solo en Mis canciones, sin campo de
    /// texto enfocado para no robar teclas al escribir).
    fn tap_keyboard(&mut self, ctx: &egui::Context) {
        if self.screen != Screen::Songs {
            return;
        }
        let Some(tap) = &self.songs.tap else { return };
        if tap.started.is_none() || ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let mode = tap.mode.to_mode();
        let mut hits: Vec<u8> = Vec::new();
        ctx.input(|i| match mode {
            Mode::Keys => {
                for (key, semis, _) in KEY_ROW {
                    if i.key_pressed(key) {
                        hits.push((self.octave_base as i32 + semis) as u8);
                    }
                }
            }
            Mode::Pads => {
                for (pad, (key, _)) in PAD_KEYS.iter().enumerate() {
                    if i.key_pressed(*key) {
                        let logical = if self.profile.settings.pad_flip {
                            (pad / 4 * 4 + (3 - pad % 4)) as u8
                        } else {
                            pad as u8
                        };
                        hits.push(logical);
                    }
                }
            }
        });
        for target in hits {
            self.tap_hit(mode, target, 105, Instant::now());
        }
    }

    fn save_tap(&mut self) {
        self.tap_stop();
        let Some(tap) = self.songs.tap.take() else { return };
        let chart = tap
            .recorder
            .to_chart(if tap.quantize { Some(0.25) } else { None });
        if chart.events.is_empty() {
            self.songs.error =
                Some("No grabaste ningún golpe: pulsa Empezar y toca encima de la música.".into());
            self.songs.tap = Some(tap);
            return;
        }
        let notes = chart.events.len();
        match &tap.target_id {
            Some(id) => {
                if let Some(entry) = self.songs.library.get_mut(id) {
                    entry.mode = chart.mode;
                    entry.tempo_bpm = chart.bpm;
                    entry.chart = Some(chart);
                }
                self.save_songs();
                self.songs.notice =
                    Some(format!("Chart guardado ({notes} golpes) en «{}».", tap.title));
            }
            None => {
                let mut entry = SongEntry::new(
                    if tap.title.trim().is_empty() {
                        "Canción grabada a golpes".to_string()
                    } else {
                        tap.title.trim().to_string()
                    },
                    SongOrigin::Grabada,
                    chart.mode,
                    chart.bpm,
                );
                entry.chart = Some(chart);
                self.songs.library.add(entry);
                self.save_songs();
                self.songs.notice =
                    Some(format!("«{}» guardada con {notes} golpes.", tap.title));
            }
        }
    }

    // ----- pantalla -----

    fn songs_screen(&mut self, ui: &mut egui::Ui) {
        self.page(ui, "songs-scroll", 1180.0, |app, ui, w| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "Tus canciones, jugables: importa un MIDI o un archivo de audio (MP3, WAV, OGG, FLAC, M4A), \
                     pega un enlace de Spotify o YouTube, o graba los golpes tú. Todo gratis y en tu equipo: \
                     de Spotify/YouTube nunca se descarga audio, suena su reproductor oficial.",
                )
                .size(14.5)
                .color(MUTED),
            );
            ui.add_space(14.0);

            if let Some(err) = app.songs.error.clone() {
                egui::Frame::none()
                    .fill(alpha(RED, 24))
                    .stroke(Stroke::new(1.0_f32, alpha(RED, 120)))
                    .rounding(12.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.set_width(w - 24.0);
                        ui.label(egui::RichText::new(err).size(14.0).color(RED));
                    });
                ui.add_space(12.0);
            }
            if let Some(notice) = app.songs.notice.clone() {
                egui::Frame::none()
                    .fill(alpha(accent(), 20))
                    .stroke(Stroke::new(1.0_f32, alpha(accent(), 100)))
                    .rounding(12.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.set_width(w - 24.0);
                        ui.label(egui::RichText::new(notice).size(14.0).color(TEXT));
                    });
                ui.add_space(12.0);
            }
            if let Some(busy) = app.songs.busy.clone() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(egui::RichText::new(busy).size(14.0).color(accent()));
                });
                ui.add_space(12.0);
            }

            // Importar archivo + enlace, lado a lado si caben.
            let two = w >= 860.0;
            let col_w = if two { (w - 16.0) / 2.0 } else { w };
            let import_card = |app: &mut Self, ui: &mut egui::Ui| {
                card_frame().show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(col_w - 36.0);
                        section_title(
                            ui,
                            "Importar archivo",
                            Some("MIDI (.mid) o audio MP3, WAV, OGG, FLAC, M4A. Se copia a tu biblioteca."),
                        );
                        // Lo normal: clicar y que salga el selector del
                        // sistema. Botón grande, a todo el ancho.
                        if primary_button(ui, "Elegir archivo…", accent(), col_w - 36.0)
                            .clicked()
                        {
                            app.open_file_picker();
                        }
                        ui.add_space(10.0);
                        // Zona de arrastre (el soltar se captura en la
                        // ventana) y también clicable: abre el selector.
                        let (rect, drop_resp) = ui.allocate_exact_size(
                            Vec2::new(col_w - 36.0, 64.0),
                            Sense::click(),
                        );
                        let drop_resp =
                            drop_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(
                            rect,
                            12.0,
                            alpha(accent(), if drop_resp.hovered() { 34 } else { 16 }),
                        );
                        painter.rect_stroke(
                            rect,
                            7.0,
                            Stroke::new(
                                1.4_f32,
                                alpha(accent(), if drop_resp.hovered() { 200 } else { 130 }),
                            ),
                        );
                        painter.text(
                            rect.center() - Vec2::new(0.0, 10.0),
                            Align2::CENTER_CENTER,
                            "Arrastra aquí tu archivo desde el explorador",
                            FontId::proportional(14.5),
                            TEXT,
                        );
                        painter.text(
                            rect.center() + Vec2::new(0.0, 12.0),
                            Align2::CENTER_CENTER,
                            "o haz clic para elegirlo",
                            FontId::proportional(12.5),
                            MUTED,
                        );
                        if drop_resp.clicked() {
                            app.open_file_picker();
                        }
                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new("O pega la ruta del archivo:")
                                .size(13.0)
                                .color(MUTED),
                        );
                        ui.add_space(4.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut app.songs.import_path)
                                .hint_text("/ruta/a/tu/cancion.mp3")
                                .desired_width(col_w - 36.0)
                                .font(FontId::proportional(14.0)),
                        );
                        ui.add_space(8.0);
                        let go = primary_button(ui, "Importar", accent(), 150.0).clicked()
                            || (resp.lost_focus()
                                && ui.ctx().input(|i| i.key_pressed(Key::Enter)));
                        if go && !app.songs.import_path.trim().is_empty() {
                            // Tolerante: comillas envolventes, ~/ y
                            // file:// con %20 se entienden igual.
                            let path =
                                songs::normalize_import_path(&app.songs.import_path);
                            if !path.as_os_str().is_empty() {
                                app.start_import_path(path);
                            }
                        }
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(
                                "El chart de audio se genera automático y es aproximado; el de MIDI sale de las notas del archivo.",
                            )
                            .size(12.5)
                            .color(MUTED),
                        );
                    });
                });
            };
            let link_card = |app: &mut Self, ui: &mut egui::Ui| {
                card_frame().show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(col_w - 36.0);
                        section_title(
                            ui,
                            "Enlace de Spotify o YouTube",
                            Some("Sin descargar nada: suena el reproductor oficial."),
                        );
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut app.songs.link_input)
                                .hint_text("https://open.spotify.com/track/… o youtube.com/watch?v=…")
                                .desired_width(col_w - 36.0)
                                .font(FontId::proportional(14.0)),
                        );
                        ui.add_space(8.0);
                        let go = primary_button(ui, "Añadir enlace", PURPLE, 170.0)
                            .clicked()
                            || (resp.lost_focus()
                                && ui.ctx().input(|i| i.key_pressed(Key::Enter)));
                        if go && !app.songs.link_input.trim().is_empty() {
                            app.start_link_import();
                        }
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(
                                "En la app, el reproductor oficial se abre en tu navegador y el chart va encima en Ritmia; en la web va incrustado en la página. El título y el autor salen del oEmbed oficial.",
                            )
                            .size(12.5)
                            .color(MUTED),
                        );
                        ui.add_space(12.0);
                        if ghost_button(ui, "Grabar a golpes con metrónomo", 280.0)
                            .clicked()
                        {
                            app.open_tap_new();
                        }
                    });
                });
            };
            if two {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        import_card(app, ui);
                    });
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        link_card(app, ui);
                    });
                });
            } else {
                import_card(app, ui);
                ui.add_space(14.0);
                link_card(app, ui);
            }
            ui.add_space(16.0);

            app.pending_import_panel(ui, w);
            app.link_draft_panel(ui, w);
            app.tap_panel(ui, w);
            app.song_library_panel(ui, w);
            ui.add_space(22.0);
        });
    }

    fn pending_import_panel(&mut self, ui: &mut egui::Ui, w: f32) {
        if self.songs.pending.is_none() {
            return;
        }
        let mut action: Option<&str> = None;
        card_frame().show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(w - 36.0);
                match &mut self.songs.pending {
                    Some(PendingImport::Midi {
                        title,
                        midi,
                        track,
                        mode,
                        difficulty,
                        ..
                    }) => {
                        section_title(
                            ui,
                            "Importar MIDI: elige pista y modo",
                            Some(&format!(
                                "Tempo del archivo: {:.0} BPM · {} pista(s)",
                                midi.bpm,
                                midi.tracks.len()
                            )),
                        );
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Título").size(13.5).color(MUTED));
                            ui.add(
                                egui::TextEdit::singleline(title)
                                    .desired_width(320.0)
                                    .font(FontId::proportional(15.0)),
                            );
                        });
                        ui.add_space(10.0);
                        let summaries: Vec<(usize, String, usize, bool, SongMode)> = midi
                            .tracks
                            .iter()
                            .map(|t| {
                                (
                                    t.index,
                                    if t.name.is_empty() {
                                        format!("Pista {}", t.index + 1)
                                    } else {
                                        t.name.clone()
                                    },
                                    t.notes.len(),
                                    t.is_percussion,
                                    t.suggested_mode(),
                                )
                            })
                            .collect();
                        for (index, name, notes, perc, suggested) in summaries {
                            let active = *track == index;
                            egui::Frame::none()
                                .fill(if active { alpha(accent(), 26) } else { PANEL2 })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if active { accent() } else { LINE },
                                ))
                                .rounding(10.0)
                                .inner_margin(10.0)
                                .show(ui, |ui| {
                                    ui.set_width(w - 56.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if chip(
                                            ui,
                                            &truncate(&name, 34),
                                            active,
                                            accent(),
                                        )
                                        .clicked()
                                            && notes > 0
                                        {
                                            *track = index;
                                            *mode = suggested;
                                        }
                                        tag(
                                            ui,
                                            if perc { "Percusión" } else { "Melodía" },
                                            if perc { ORANGE } else { TEAL },
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{notes} notas · modo sugerido: {}",
                                                suggested.label()
                                            ))
                                            .size(13.0)
                                            .color(MUTED),
                                        );
                                    });
                                });
                            ui.add_space(6.0);
                        }
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new("Modo").size(13.5).strong().color(MUTED));
                            for m in [SongMode::Keys, SongMode::Pads] {
                                if chip(ui, m.label(), *mode == m, accent()).clicked() {
                                    *mode = m;
                                }
                            }
                            ui.add_space(12.0);
                            ui.label(
                                egui::RichText::new("Dificultad").size(13.5).strong().color(MUTED),
                            );
                            for d in [
                                ChartDifficulty::Facil,
                                ChartDifficulty::Normal,
                                ChartDifficulty::Completo,
                            ] {
                                if chip(ui, d.label(), *difficulty == d, ORANGE).clicked() {
                                    *difficulty = d;
                                }
                            }
                        });
                    }
                    Some(PendingImport::Audio {
                        title,
                        wav,
                        mode,
                        difficulty,
                        sensitivity,
                        analysis,
                        error,
                        dirty,
                        ..
                    }) => {
                        section_title(
                            ui,
                            "Importar audio: chart automático",
                            Some(&format!(
                                "Duración {:.0} s · {} Hz. El chart es aproximado: se detectan golpes y tempo en tu equipo, sin servicios externos.",
                                wav.duration_secs(),
                                wav.sample_rate
                            )),
                        );
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Título").size(13.5).color(MUTED));
                            ui.add(
                                egui::TextEdit::singleline(title)
                                    .desired_width(320.0)
                                    .font(FontId::proportional(15.0)),
                            );
                        });
                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new("Modo").size(13.5).strong().color(MUTED));
                            for m in [SongMode::Keys, SongMode::Pads] {
                                if chip(ui, m.label(), *mode == m, accent()).clicked()
                                    && *mode != m
                                {
                                    *mode = m;
                                    *dirty = true;
                                }
                            }
                            ui.add_space(12.0);
                            ui.label(
                                egui::RichText::new("Dificultad").size(13.5).strong().color(MUTED),
                            );
                            for d in [
                                ChartDifficulty::Facil,
                                ChartDifficulty::Normal,
                                ChartDifficulty::Completo,
                            ] {
                                if chip(ui, d.label(), *difficulty == d, ORANGE).clicked()
                                    && *difficulty != d
                                {
                                    *difficulty = d;
                                    *dirty = true;
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("Sensibilidad").size(13.5).color(MUTED),
                            );
                            if ui
                                .add(
                                    egui::Slider::new(sensitivity, 0.0..=1.0)
                                        .show_value(false),
                                )
                                .on_hover_text("Más sensibilidad = más golpes detectados")
                                .changed()
                            {
                                *dirty = true;
                            }
                            ui.label(
                                egui::RichText::new(format!("{:.0}%", *sensitivity * 100.0))
                                    .size(13.0)
                                    .color(MUTED),
                            );
                            if *dirty
                                && small_button(ui, "Volver a analizar", true).clicked()
                            {
                                action = Some("reanalyze");
                            }
                        });
                        ui.add_space(8.0);
                        if let Some(a) = analysis {
                            ui.horizontal_wrapped(|ui| {
                                tag(ui, &format!("{:.0} BPM detectados", a.bpm), accent());
                                tag(
                                    ui,
                                    &format!("{} golpes en el chart", a.chart.events.len()),
                                    ORANGE,
                                );
                                tag(
                                    ui,
                                    &format!("Primer pulso a {:.2} s", a.offset_secs),
                                    PURPLE,
                                );
                                if a.tempo_confidence < 0.25 {
                                    tag(ui, "Tempo poco seguro: puede ir corrido", RED);
                                }
                            });
                        }
                        if let Some(e) = error {
                            ui.label(egui::RichText::new(e.clone()).size(13.5).color(RED));
                        }
                    }
                    None => {}
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Guardar en Mis canciones", GREEN, 260.0)
                        .clicked()
                    {
                        action = Some("save");
                    }
                    if ghost_button(ui, "Cancelar", 130.0).clicked() {
                        action = Some("cancel");
                    }
                });
            });
        });
        ui.add_space(16.0);
        match action {
            Some("save") => self.save_pending_import(),
            Some("cancel") => self.songs.pending = None,
            Some("reanalyze") => self.reanalyze_pending_audio(),
            _ => {}
        }
    }

    fn link_draft_panel(&mut self, ui: &mut egui::Ui, w: f32) {
        if self.songs.link_draft.is_none() {
            return;
        }
        let with_chart: Vec<(String, String)> = self
            .songs
            .library
            .entries
            .iter()
            .filter(|e| e.chart.as_ref().map(|c| !c.events.is_empty()).unwrap_or(false))
            .map(|e| (e.id.clone(), e.title.clone()))
            .collect();
        let mut action: Option<&str> = None;
        card_frame().show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(w - 36.0);
                let Some(draft) = &mut self.songs.link_draft else { return };
                section_title(
                    ui,
                    match draft.link.platform {
                        LinkPlatform::Spotify => "Enlace de Spotify",
                        LinkPlatform::YouTube => "Enlace de YouTube",
                    },
                    Some(
                        "Se guarda el enlace oficial, nunca el audio. Al tocarlo se abre el reproductor oficial en tu navegador (en la web va incrustado).",
                    ),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Título").size(13.5).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.title)
                            .desired_width(300.0)
                            .font(FontId::proportional(15.0)),
                    );
                    ui.label(egui::RichText::new("Autor").size(13.5).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.author)
                            .desired_width(220.0)
                            .font(FontId::proportional(15.0)),
                    );
                });
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Modo").size(13.5).strong().color(MUTED));
                    for m in [SongMode::Keys, SongMode::Pads] {
                        if chip(ui, m.label(), draft.mode == m, accent()).clicked() {
                            draft.mode = m;
                        }
                    }
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("Tempo").size(13.5).color(MUTED));
                    ui.add(
                        egui::Slider::new(&mut draft.bpm, 50.0..=200.0)
                            .suffix(" BPM")
                            .show_value(true),
                    );
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new("Desfase inicial").size(13.5).color(MUTED),
                    );
                    ui.add(
                        egui::Slider::new(&mut draft.offset_ms, -2000.0..=2000.0)
                            .suffix(" ms")
                            .show_value(true),
                    );
                    ui.label(
                        egui::RichText::new(
                            "Positivo si la música entra tarde respecto al chart; se puede ajustar jugando.",
                        )
                        .size(12.5)
                        .color(MUTED),
                    );
                });
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(
                        "Chart: sin chart (lo grabas a golpes después) o copiar el de una canción ya importada:",
                    )
                    .size(13.5)
                    .color(MUTED),
                );
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if chip(ui, "Sin chart", draft.associate.is_none(), PURPLE).clicked() {
                        draft.associate = None;
                    }
                    for (id, title) in &with_chart {
                        if chip(
                            ui,
                            &truncate(title, 26),
                            draft.associate.as_deref() == Some(id.as_str()),
                            accent(),
                        )
                        .clicked()
                        {
                            draft.associate = Some(id.clone());
                        }
                    }
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Guardar enlace", GREEN, 200.0).clicked() {
                        action = Some("save");
                    }
                    if ghost_button(ui, "Cancelar", 130.0).clicked() {
                        action = Some("cancel");
                    }
                });
            });
        });
        ui.add_space(16.0);
        match action {
            Some("save") => self.save_link_draft(),
            Some("cancel") => self.songs.link_draft = None,
            _ => {}
        }
    }

    fn tap_panel(&mut self, ui: &mut egui::Ui, w: f32) {
        if self.songs.tap.is_none() {
            return;
        }
        let mut action: Option<String> = None;
        let mut hit: Option<(Mode, u8)> = None;
        card_frame().show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(w - 36.0);
                let Some(tap) = &mut self.songs.tap else { return };
                let recording = tap.started.is_some();
                section_title(
                    ui,
                    if tap.target_id.is_some() {
                        "Grabar golpes para esta canción"
                    } else {
                        "Grabar a golpes con metrónomo"
                    },
                    Some(match &tap.source {
                        TapSource::Metronome => {
                            "Suena el metrónomo: toca tu patrón con MIDI, teclado o ratón y se convierte en chart."
                        }
                        TapSource::AudioFile { .. } => {
                            "Suena tu archivo: toca los golpes encima con MIDI, teclado o ratón."
                        }
                        TapSource::Link { .. } => {
                            "Se abre el reproductor oficial en tu navegador: dale al play y toca los golpes encima."
                        }
                    }),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Título").size(13.5).color(MUTED));
                    ui.add_enabled(
                        tap.target_id.is_none(),
                        egui::TextEdit::singleline(&mut tap.title)
                            .desired_width(280.0)
                            .font(FontId::proportional(15.0)),
                    );
                    ui.label(egui::RichText::new("Modo").size(13.5).strong().color(MUTED));
                    for m in [SongMode::Keys, SongMode::Pads] {
                        if chip(ui, m.label(), tap.mode == m, accent()).clicked()
                            && !recording
                            && tap.mode != m
                        {
                            tap.mode = m;
                            tap.recorder = TapRecorder::new(m, tap.bpm);
                        }
                    }
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Tempo").size(13.5).color(MUTED));
                    ui.add(
                        egui::Slider::new(&mut tap.bpm, 50.0..=200.0)
                            .suffix(" BPM")
                            .show_value(true),
                    );
                    ui.label(egui::RichText::new("Desfase").size(13.5).color(MUTED));
                    ui.add(
                        egui::Slider::new(&mut tap.offset_ms, -1000.0..=1000.0)
                            .suffix(" ms")
                            .show_value(true),
                    );
                    ui.checkbox(&mut tap.quantize, "Ajustar a semicorchea");
                });
                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    if recording {
                        if primary_button(ui, "Parar", RED, 140.0).clicked() {
                            action = Some("stop".into());
                        }
                    } else if primary_button(ui, "Empezar a grabar", GREEN, 210.0)
                        .clicked()
                    {
                        action = Some("start".into());
                    }
                    if small_button(ui, "Deshacer golpe", false).clicked() {
                        action = Some("undo".into());
                    }
                    let elapsed = tap
                        .started
                        .map(|s| s.elapsed().as_secs_f32())
                        .unwrap_or(0.0);
                    tag(
                        ui,
                        &format!(
                            "{} golpe{} grabado{}",
                            tap.recorder.len(),
                            if tap.recorder.len() == 1 { "" } else { "s" },
                            if tap.recorder.len() == 1 { "" } else { "s" }
                        ),
                        if recording { RED } else { accent() },
                    );
                    if recording {
                        ui.label(
                            egui::RichText::new(format!("Grabando… {elapsed:.1} s"))
                                .size(14.0)
                                .strong()
                                .color(RED),
                        );
                    }
                });
                ui.add_space(12.0);
                // Ratón: pads o teclas clicables para grabar sin instrumento.
                match tap.mode {
                    SongMode::Pads => {
                        for row in 0..4u8 {
                            ui.horizontal(|ui| {
                                for col in 0..4u8 {
                                    let pad = row * 4 + col;
                                    let label = format!(
                                        "{} {}",
                                        lessons::pad_sound_name(pad),
                                        pad + 1
                                    );
                                    if small_button(ui, &label, false).clicked() {
                                        hit = Some((Mode::Pads, pad));
                                    }
                                }
                            });
                            ui.add_space(4.0);
                        }
                        ui.label(
                            egui::RichText::new(
                                "Teclado: 1234 / QWER / ASDF / ZXCV · MIDI: tus pads asignados.",
                            )
                            .size(12.5)
                            .color(MUTED),
                        );
                    }
                    SongMode::Keys => {
                        ui.horizontal_wrapped(|ui| {
                            for (_, semis, key_label) in KEY_ROW {
                                let note = (self.octave_base as i32 + semis) as u8;
                                let label =
                                    format!("{} ({})", lessons::note_name(note), key_label);
                                if small_button(ui, &label, false).clicked() {
                                    hit = Some((Mode::Keys, note));
                                }
                            }
                        });
                        ui.label(
                            egui::RichText::new("Teclado: fila A–K · MIDI: tu piano.")
                                .size(12.5)
                                .color(MUTED),
                        );
                    }
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Guardar chart", accent(), 190.0).clicked() {
                        action = Some("save".into());
                    }
                    if ghost_button(ui, "Cancelar", 130.0).clicked() {
                        action = Some("cancel".into());
                    }
                });
            });
        });
        ui.add_space(16.0);
        if let Some((mode, target)) = hit {
            self.tap_hit(mode, target, 112, Instant::now());
            if let Some(id) = ui.ctx().memory(|m| m.focused()) {
                ui.ctx().memory_mut(|m| m.surrender_focus(id));
            }
        }
        match action.as_deref() {
            Some("start") => {
                if let Some(id) = ui.ctx().memory(|m| m.focused()) {
                    ui.ctx().memory_mut(|m| m.surrender_focus(id));
                }
                self.tap_start()
            }
            Some("stop") => self.tap_stop(),
            Some("undo") => {
                if let Some(tap) = &mut self.songs.tap {
                    tap.recorder.undo();
                }
            }
            Some("save") => self.save_tap(),
            Some("cancel") => {
                self.tap_stop();
                self.songs.tap = None;
            }
            _ => {}
        }
    }

    fn song_library_panel(&mut self, ui: &mut egui::Ui, w: f32) {
        let entries = self.songs.library.entries.clone();
        section_title(
            ui,
            "Tu biblioteca",
            Some(&format!(
                "{} canción{} guardada{} en tu equipo",
                entries.len(),
                if entries.len() == 1 { "" } else { "es" },
                if entries.len() == 1 { "" } else { "s" }
            )),
        );
        if entries.is_empty() {
            card_frame().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.set_width(w - 36.0);
                    ui.add_space(18.0);
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                    draw_icon(&ui.painter_at(rect), rect, "disc", accent());
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new("Todavía no hay canciones")
                            .size(19.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.label(
                        egui::RichText::new(
                            "Pulsa «Elegir archivo…» o arrastra un MIDI o audio (MP3, M4A…) a la ventana, pega un enlace de Spotify/YouTube o graba un patrón a golpes.",
                        )
                        .size(14.0)
                        .color(MUTED),
                    );
                    ui.add_space(18.0);
                });
            });
            return;
        }
        enum Act {
            Play(String, PlayMode),
            Preview(String),
            Tap(String),
            OpenLink(String),
            RenameStart(String, String),
            RenameSave,
            RenameCancel,
            DeleteAsk(String),
            DeleteConfirm(String),
            DeleteCancel,
            SetOffset(String, f32),
        }
        let mut action: Option<Act> = None;
        for entry in &entries {
            let notes = entry.chart.as_ref().map(|c| c.events.len()).unwrap_or(0);
            let color = match entry.origin {
                SongOrigin::ArchivoAudio => PURPLE,
                SongOrigin::ArchivoMidi => TEAL,
                SongOrigin::LinkSpotify => GREEN,
                SongOrigin::LinkYouTube => RED,
                SongOrigin::Grabada => ORANGE,
            };
            card_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - 36.0);
                    if self.songs.rename_id.as_deref() == Some(entry.id.as_str()) {
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.songs.rename_text)
                                    .desired_width(340.0)
                                    .font(FontId::proportional(16.0)),
                            );
                            if small_button(ui, "Guardar nombre", true).clicked() {
                                action = Some(Act::RenameSave);
                            }
                            if small_button(ui, "Cancelar", false).clicked() {
                                action = Some(Act::RenameCancel);
                            }
                        });
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                            draw_icon(&ui.painter_at(rect), rect, "disc", color);
                            ui.label(
                                egui::RichText::new(truncate(&entry.title, 52))
                                    .size(19.0)
                                    .strong()
                                    .color(TEXT),
                            );
                            if let Some(author) = &entry.author {
                                ui.label(
                                    egui::RichText::new(format!("· {author}"))
                                        .size(14.0)
                                        .color(MUTED),
                                );
                            }
                        });
                    }
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        tag(ui, entry.origin.label(), color);
                        tag(ui, entry.mode.label(), accent());
                        tag(ui, &format!("{:.0} BPM", entry.tempo_bpm), MUTED);
                        if notes > 0 {
                            tag(ui, &format!("{notes} notas"), ORANGE);
                            if let Some(chart) = &entry.chart {
                                let secs = chart.duration_secs();
                                tag(
                                    ui,
                                    &format!(
                                        "{}:{:02}",
                                        (secs / 60.0) as u32,
                                        (secs % 60.0) as u32
                                    ),
                                    MUTED,
                                );
                            }
                        } else {
                            tag(ui, "Sin chart todavía", RED);
                        }
                        tag(ui, entry.difficulty.label(), PURPLE);
                    });
                    if matches!(
                        entry.origin,
                        SongOrigin::LinkSpotify | SongOrigin::LinkYouTube
                    ) {
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new("Desfase").size(13.0).color(MUTED),
                            );
                            let mut offset = entry.offset_ms;
                            if ui
                                .add(
                                    egui::Slider::new(&mut offset, -2000.0..=2000.0)
                                        .suffix(" ms")
                                        .show_value(true),
                                )
                                .changed()
                            {
                                action = Some(Act::SetOffset(entry.id.clone(), offset));
                            }
                            ui.label(
                                egui::RichText::new(
                                    "En la app suena en tu navegador; en la web, incrustado.",
                                )
                                .size(12.5)
                                .color(MUTED),
                            );
                        });
                    }
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        if notes > 0 {
                            if primary_button(ui, "Tocar", accent(), 120.0).clicked() {
                                action = Some(Act::Play(entry.id.clone(), PlayMode::Tocar));
                            }
                            if ghost_button(ui, "Práctica", 120.0).clicked() {
                                action =
                                    Some(Act::Play(entry.id.clone(), PlayMode::Practica));
                            }
                            if ghost_button(ui, "Vista previa", 140.0).clicked() {
                                action = Some(Act::Preview(entry.id.clone()));
                            }
                        }
                        if ghost_button(
                            ui,
                            if notes > 0 { "Regrabar golpes" } else { "Grabar golpes" },
                            160.0,
                        )
                        .clicked()
                        {
                            action = Some(Act::Tap(entry.id.clone()));
                        }
                        if matches!(
                            entry.origin,
                            SongOrigin::LinkSpotify | SongOrigin::LinkYouTube
                        ) && ghost_button(ui, "Abrir enlace", 140.0).clicked()
                        {
                            action = Some(Act::OpenLink(entry.id.clone()));
                        }
                        if small_button(ui, "Renombrar", false).clicked() {
                            action = Some(Act::RenameStart(
                                entry.id.clone(),
                                entry.title.clone(),
                            ));
                        }
                        if self.songs.delete_id.as_deref() == Some(entry.id.as_str()) {
                            if small_button(ui, "Sí, borrar", true).clicked() {
                                action = Some(Act::DeleteConfirm(entry.id.clone()));
                            }
                            if small_button(ui, "No", false).clicked() {
                                action = Some(Act::DeleteCancel);
                            }
                        } else if small_button(ui, "Borrar", false).clicked() {
                            action = Some(Act::DeleteAsk(entry.id.clone()));
                        }
                    });
                });
            });
            ui.add_space(12.0);
        }
        match action {
            Some(Act::Play(id, mode)) => self.start_song(&id, mode, false),
            Some(Act::Preview(id)) => self.start_song(&id, PlayMode::Tocar, true),
            Some(Act::Tap(id)) => self.open_tap_for_entry(&id),
            Some(Act::OpenLink(id)) => {
                if let Some(url) = self
                    .songs
                    .library
                    .get(&id)
                    .and_then(|e| e.url.clone())
                {
                    if let Err(e) = open_external(&url) {
                        self.songs.error = Some(e);
                    }
                }
            }
            Some(Act::RenameStart(id, title)) => {
                self.songs.rename_id = Some(id);
                self.songs.rename_text = title;
            }
            Some(Act::RenameSave) => {
                if let Some(id) = self.songs.rename_id.take() {
                    let title = self.songs.rename_text.trim().to_string();
                    if !title.is_empty() {
                        self.songs.library.rename(&id, title);
                        self.save_songs();
                    }
                }
            }
            Some(Act::RenameCancel) => self.songs.rename_id = None,
            Some(Act::DeleteAsk(id)) => self.songs.delete_id = Some(id),
            Some(Act::DeleteCancel) => self.songs.delete_id = None,
            Some(Act::DeleteConfirm(id)) => {
                self.songs.delete_id = None;
                // Borra también la copia importada, solo si vive dentro
                // de la carpeta de la biblioteca (nunca rutas ajenas).
                if !self.demo {
                    if let Some(path) = self
                        .songs
                        .library
                        .get(&id)
                        .and_then(|e| e.path.clone())
                    {
                        let p = std::path::Path::new(&path);
                        // Canonicaliza: una ruta con «..» en un songs.json
                        // tocado no debe borrar fuera de la biblioteca.
                        let dentro = match (
                            p.canonicalize(),
                            songs::songs_files_dir().canonicalize(),
                        ) {
                            (Ok(real), Ok(base)) => real.starts_with(&base),
                            _ => false,
                        };
                        if dentro {
                            let _ = std::fs::remove_file(p);
                        }
                    }
                }
                self.songs.library.remove(&id);
                self.save_songs();
                self.songs.notice = Some("Canción borrada de tu biblioteca.".into());
            }
            Some(Act::SetOffset(id, offset)) => {
                if let Some(entry) = self.songs.library.get_mut(&id) {
                    entry.offset_ms = offset;
                }
                self.save_songs();
            }
            None => {}
        }
    }
}


// ---------- bucle principal ----------

impl eframe::App for RitmiaApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_practice_time();
        if self.profile_dirty && !self.demo {
            self.profile.save();
            self.profile_dirty = false;
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.flush_profile_save();
        self.poll_midi();
        self.poll_update(ctx);
        self.poll_song_jobs(ctx);
        self.calib_tick(ctx);
        self.listen_tick(ctx);
        self.tap_tick(ctx);
        self.tap_keyboard(ctx);
        // Arrastrar y soltar un archivo en cualquier pantalla lo importa
        // en «Mis canciones» (uno a uno, para elegir pista/modo).
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if let Some(first) = dropped.first() {
            if dropped.len() > 1 {
                self.songs.notice = Some(
                    "Importo el primer archivo; suelta los demás de uno en uno para elegir pista y modo."
                        .into(),
                );
            }
            let path = first.clone();
            self.nav_to(Screen::Songs);
            self.start_import_path(path);
        }
        if self.screen != Screen::Game {
            self.audio.clear_music();
        }
        // Toque de teclado en la calibración de teclado/ratón (Espacio o
        // cualquier tecla de la fila de juego), fechado al procesar el evento.
        let calib_keyboard_tap = self
            .calibration
            .as_ref()
            .map(|c| {
                c.source_device.is_none()
                    && matches!(c.phase, CalibPhase::Listening | CalibPhase::Verify)
            })
            .unwrap_or(false);
        if calib_keyboard_tap
            && ctx.input(|i| {
                i.key_pressed(Key::Space)
                    || KEY_ROW.iter().any(|(k, _, _)| i.key_pressed(*k))
            })
        {
            self.calib_tap(Instant::now());
        }
        // Tiempo de práctica: solo tocando/practicando, no menús.
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(1.0);
        self.last_tick = now;
        self.frame_count += 1;
        // Solo demo de captura: RITMIA_DEMO_SIZE=900x620 fuerza el tamaño.
        if self.demo && self.frame_count == 1 {
            if let Ok(v) = std::env::var("RITMIA_DEMO_SIZE") {
                if let Some((w, h)) = v.split_once('x') {
                    if let (Ok(w), Ok(h)) = (w.parse::<f32>(), h.parse::<f32>()) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(w, h)));
                    }
                }
            }
        }
        if dt > 0.0005 && dt < 0.1 {
            let fps = (1.0 / dt).min(240.0);
            self.fps_ema = self.fps_ema * 0.92 + fps * 0.08;
        }
        if self.demo && self.frame_count % 180 == 0 {
            eprintln!("RITMIA_DEMO fps={:.1}", self.fps_ema);
        }
        if self.screen == Screen::Game {
            // Cambiar de app / abrir un modal no debe comerse la lección:
            // pausa automática (en Mac es fácil perder el foco).
            let modal_open =
                self.show_instrument || self.calibration.is_some() || self.device_setup.is_some();
            let focused = ctx.input(|i| i.focused);
            if focused {
                self.was_focused = true;
            }
            if modal_open || (self.was_focused && !focused && !self.demo) {
                if let Some(g) = &mut self.game {
                    g.pause();
                }
                if !focused {
                    self.was_focused = false;
                }
            }
            let playing = self
                .game
                .as_ref()
                .map(|g| {
                    g.phase == Phase::Playing
                        && !g.waiting
                        && g.beats_now() >= g.start_beat()
                })
                .unwrap_or(false);
            if playing {
                self.practice_accum += dt;
                if self.practice_accum >= 10.0 {
                    self.flush_practice_time();
                }
            }
            self.advance_game();
            ctx.request_repaint();
        }

        let screen_w = ctx.screen_rect().width();
        let compact_sidebar = screen_w < 1040.0;
        let compact_header = screen_w < 1120.0;
        // Reproductor inmersivo (y onboarding): sin sidebar ni cabecera,
        // la pantalla es para tocar. Salida clara con Esc o el botón
        // circular de atrás / «Salir» del propio reproductor.
        let immersive = matches!(self.screen, Screen::Game | Screen::Onboarding | Screen::Results);

        if !immersive {
        egui::SidePanel::left("sidebar")
            .exact_width(78.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::none().fill(SIDEBAR).inner_margin(0.0))
            .show(ctx, |ui| {
                // Borde derecho sutil.
                let rect = ui.max_rect();
                ui.painter_at(rect).line_segment(
                    [Pos2::new(rect.right() - 0.5, rect.top()), Pos2::new(rect.right() - 0.5, rect.bottom())],
                    Stroke::new(1.0_f32, LINE),
                );
                self.sidebar(ui, compact_sidebar);
            });

        egui::TopBottomPanel::top("header")
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(18.0, 7.0)))
            .show(ctx, |ui| {
                self.header(ui, compact_header);
            });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(if immersive {
                egui::Margin::symmetric(10.0, 6.0)
            } else {
                egui::Margin::symmetric(18.0, 6.0)
            }))
            .show(ctx, |ui| {
                // Fondo negro casi puro, plano (referencia). El patrón
                // de cuadraditos solo vive en celebración/onboarding.
                let bg_rect = ui.max_rect().expand(22.0);
                ui.painter_at(bg_rect).rect_filled(bg_rect, 0.0, BG);

                match self.screen {
                    Screen::Onboarding => self.onboarding_screen(ui),
                    Screen::Home => self.home_screen(ui),
                    Screen::Lessons(mode) => self.lessons_screen(ui, mode),
                    Screen::Game => self.game_screen(ui, ctx),
                    Screen::Results => self.results_screen(ui),
                    Screen::Settings => self.settings_screen(ui),
                    Screen::Achievements => self.achievements_screen(ui),
                    Screen::Courses => self.courses_screen(ui),
                    Screen::CourseDetail => self.course_detail_screen(ui),
                    Screen::Review => self.review_screen(ui),
                    Screen::Calendar => self.calendar_screen(ui),
                    Screen::Songs => self.songs_screen(ui),
                }

                // Transición suave entre pantallas (fundido corto).
                let nav_age = self.nav_at.elapsed().as_secs_f32();
                if nav_age < 0.26 && self.screen != Screen::Game {
                    let t = nav_age / 0.26;
                    let rect = ui.max_rect().expand(22.0);
                    ui.painter_at(rect).rect_filled(
                        rect,
                        0.0,
                        Color32::from_black_alpha((95.0 * (1.0 - t) * (1.0 - t)) as u8),
                    );
                    ctx.request_repaint();
                }
            });

        // Aviso al arrastrar un archivo sobre la ventana.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let rect = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop-overlay"),
            ));
            painter.rect_filled(rect, 0.0, alpha(BG, 170));
            painter.rect_stroke(
                rect.shrink(18.0),
                18.0,
                Stroke::new(2.4_f32, accent()),
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Suelta para importar en Mis canciones",
                FontId::proportional(26.0),
                TEXT,
            );
            ctx.request_repaint();
        }

        // Solo demo de captura: RITMIA_DEMO_SHOT=ruta.ppm guarda el
        // fotograma (PPM, sin dependencias) y cierra. Nunca en uso normal.
        if self.demo {
            if let Ok(shot) = std::env::var("RITMIA_DEMO_SHOT") {
                if self.frame_count == 24 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
                }
                let image = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                if let Some(image) = image {
                    let mut ppm = format!("P6\n{} {}\n255\n", image.width(), image.height())
                        .into_bytes();
                    for px in &image.pixels {
                        ppm.extend_from_slice(&[px.r(), px.g(), px.b()]);
                    }
                    let _ = std::fs::write(&shot, ppm);
                    std::process::exit(0);
                }
                ctx.request_repaint();
            }
        }

        // Modales por encima de todo.
        self.instrument_modal(ctx);
        self.device_setup_modal(ctx);
        self.calibration_modal(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lessons::Event;

    fn lesson(mode: Mode, events: Vec<(f32, u8)>) -> Lesson {
        Lesson {
            id: "test",
            mode,
            title: "Test",
            desc: "",
            bpm: 80.0,
            difficulty: 1,
            drill: false,
            genre: "pop",
            events: events
                .into_iter()
                .map(|(beat, target)| Event { beat, target })
                .collect(),
        }
    }

    #[test]
    fn duraciones_derivadas_por_paso() {
        // Melodía a negras y un acorde de 2 pulsos.
        let l = lesson(
            Mode::Keys,
            vec![(0.0, 60), (1.0, 64), (2.0, 67), (4.0, 60), (4.0, 64), (6.0, 62)],
        );
        let paso1 = derive_durations(&l, 1);
        assert!(paso1.iter().all(|d| *d < LONG_NOTE_BEATS), "paso 1 sin mantenimiento: {paso1:?}");
        let paso4 = derive_durations(&l, 4);
        // Negras: línea de 0,9 pulsos (larga, mantener legato).
        assert!((paso4[0] - 0.9).abs() < 0.01);
        // Acorde con 2 pulsos hasta la siguiente nota: línea larga de verdad.
        assert!((paso4[3] - 1.8).abs() < 0.01, "acorde {}", paso4[3]);
        assert!(paso4[3] >= LONG_NOTE_BEATS);
        // Pads: duración fija, sin mantenimiento.
        let p = lesson(Mode::Pads, vec![(0.0, 12), (2.0, 13)]);
        assert_eq!(derive_durations(&p, 4), vec![0.5, 0.5]);
    }

    #[test]
    fn nada_se_mueve_hasta_que_empieza_el_tiempo() {
        // Cuenta atrás y vista previa: posición inicial constante.
        assert_eq!(display_beats_for(-4.0, 0.0), 0.0);
        assert_eq!(display_beats_for(-2.0, 0.0), 0.0);
        assert_eq!(display_beats_for(-0.001, 0.0), 0.0);
        // En t=0 arranca sin salto y desde ahí avanza con el tiempo.
        assert_eq!(display_beats_for(0.0, 0.0), 0.0);
        assert_eq!(display_beats_for(0.5, 0.0), 0.5);
        assert_eq!(display_beats_for(3.25, 0.0), 3.25);
        // Bucle que empieza en el compás 3 (pulso 8): quieto hasta ahí.
        assert_eq!(display_beats_for(6.0, 8.0), 8.0);
        assert_eq!(display_beats_for(8.0, 8.0), 8.0);
        assert_eq!(display_beats_for(8.5, 8.0), 8.5);
    }

    #[test]
    fn paso_siguiente_segun_estrellas() {
        assert_eq!(next_step_for_stars([0, 0, 0, 0]), 1); // lección nueva
        assert_eq!(next_step_for_stars([2, 0, 0, 0]), 2);
        assert_eq!(next_step_for_stars([1, 1, 1, 0]), 4);
        assert_eq!(next_step_for_stars([3, 3, 3, 3]), 4); // todo hecho: el 4
        assert_eq!(next_step_for_stars([0, 3, 3, 3]), 1); // hueco al principio
    }

    #[test]
    fn rejilla_pads_grande_y_sin_tapar_timeline() {
        // Ventana típica y ventana mínima: celda protagonista, no adorno.
        for (w, h, min_cell) in [(1000.0, 340.0, 68.0), (742.0, 300.0, 56.0), (1100.0, 560.0, 80.0), (1212.0, 640.0, 88.0)] {
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            let (timeline, grid, cell) = pads_layout(rect);
            assert!(cell >= min_cell, "{w}x{h}: celda {cell} < {min_cell}");
            assert!(timeline.right() < grid.left(), "la rejilla tapa el timeline");
            assert!(timeline.width() > 200.0, "timeline demasiado estrecho");
            assert!(grid.width() > w * 0.28, "rejilla no protagonista");
            assert!(timeline.width() > w * 0.42, "timeline no protagonista");
        }
    }

    #[test]
    fn partida_sanea_paso_bpm_y_loop_fuera() {
        let mut l = lesson(Mode::Pads, vec![(0.0, 12), (1.0, 13), (2.0, 12), (3.0, 13)]);
        l.bpm = 0.0;
        let g = Game::new(l, false, PlayMode::Tocar, 0, Some(LoopRange::new(99, 120)));
        assert_eq!(g.step, 1);
        assert!(g.lesson.bpm >= 30.0);
        let lr = g.loop_range.expect("loop recortado");
        assert!(lr.end_bar <= g.total_bars());
        assert!(g.total_expected > 0);
    }

    #[test]
    fn cambio_de_modo_resetea_tempo() {
        let l = lesson(Mode::Pads, vec![(0.0, 12), (1.0, 13)]);
        let mut g = Game::new(l, false, PlayMode::Practica, 4, None);
        assert!(g.tempo_pct < 100.0, "práctica arranca bajo: {}", g.tempo_pct);
        g.restart_mode(false, PlayMode::Tocar);
        assert_eq!(g.tempo_pct, 100.0, "tocar a tempo objetivo");
        g.restart_mode(false, PlayMode::Practica);
        assert!(g.tempo_pct < 100.0, "práctica vuelve a arrancar bajo");
    }

    #[test]
    fn guia_de_dedos_pads_y_keys() {
        // Kick índice izquierdo, siguiente sonido índice derecho (como la foto).
        let pads = finger_guide(&[12, 15, 13], Mode::Pads);
        assert_eq!(pads[0], (12, 0, 1));
        assert_eq!(pads[1], (15, 1, 1));
        assert_eq!(pads[2], (13, 0, 2));
        let keys = finger_guide(&[67, 60, 64], Mode::Keys);
        assert!(keys.iter().all(|(_, hand, _)| *hand == 1));
        assert_eq!(pad_display_pos(12, false), (0, 3));
        assert_eq!(pad_display_pos(12, true), (3, 3));
    }

    #[test]
    fn carriles_pads_uno_por_sonido_no_por_pad() {
        // Toda la rejilla: 4 carriles, no 16. Snare encima del kick.
        let all: Vec<u8> = (0..16).collect();
        assert_eq!(pad_lanes_from_targets(&all), vec![3, 2, 1, 0]);
        // Kick+snare en varias filas: sigue habiendo 2 carriles.
        assert_eq!(pad_lanes_from_targets(&[12, 13, 8, 9, 4, 5]), vec![1, 0]);
        // Mismo sonido, cuatro pads: un solo carril.
        assert_eq!(pad_lanes_from_targets(&[12, 8, 4, 0]), vec![0]);
        assert_eq!(pad_lanes_from_targets(&[15, 14]), vec![3, 2]);
        assert!(pad_lanes_from_targets(&[]).is_empty());
        // Colores en pendiente: kick azul, snare amarillo.
        assert_eq!(sound_color(0), KICK_BLUE);
        assert_eq!(sound_color(1), GOLD);
    }

    #[test]
    fn minimapa_ventana_recortada_a_la_leccion() {
        assert_eq!(minimap_window(0.0, 32.0, 3.0, 6.0), (0.0, 6.0));
        assert_eq!(minimap_window(16.0, 32.0, 3.0, 6.0), (13.0, 22.0));
        assert_eq!(minimap_window(31.0, 32.0, 3.0, 6.0), (28.0, 32.0));
        // Cuenta atrás: ventana desde el inicio, sin negativos.
        assert_eq!(minimap_window(-2.0, 32.0, 3.0, 6.0), (0.0, 4.0));
    }

    #[test]
    fn cuenta_atras_numeros_y_quieto_hasta_t0() {
        assert_eq!(countdown_state(-4.0, 0.0), Some((4, 0.0)));
        let (n, p) = countdown_state(-3.2, 0.0).unwrap();
        assert_eq!(n, 4);
        assert!((p - 0.8).abs() < 0.001);
        assert_eq!(countdown_state(-1.0, 0.0), Some((1, 0.0)));
        assert_eq!(countdown_state(0.0, 0.0), None, "en t=0 ya se toca");
        assert_eq!(countdown_state(2.0, 0.0), None);
        // Sección que empieza en el compás 3 (pulso 8).
        assert_eq!(countdown_state(6.5, 8.0), Some((2, 0.5)));
    }

    #[test]
    fn aviso_de_mitad_una_sola_vez() {
        let l = lesson(Mode::Pads, vec![(0.0, 12), (14.0, 13)]);
        let mut g = Game::new(l, false, PlayMode::Tocar, 4, None);
        assert!(!g.check_half(7.9));
        assert!(g.check_half(8.0), "cruza la mitad (total 16)");
        assert!(!g.check_half(9.0), "no se repite");
        assert!(!g.check_half(15.0));
        // Lección corta: sin aviso.
        let l = lesson(Mode::Pads, vec![(0.0, 12), (2.0, 13)]);
        let mut g = Game::new(l, false, PlayMode::Tocar, 4, None);
        assert!(!g.check_half(2.0));
    }

    #[test]
    fn insignias_segun_metricas_reales() {
        let badges = result_badges(93.0, 28, 32, 24, 4);
        assert_eq!(badges.len(), 4);
        assert!(badges.iter().all(|b| b.earned), "todo ganado: {:?}", badges.iter().map(|b| b.name).collect::<Vec<_>>());
        let flojas = result_badges(55.0, 4, 20, 6, 1);
        assert!(flojas.iter().all(|b| !b.earned));
        assert!(flojas.iter().all(|b| (0.0..=1.0).contains(&b.progress)));
        // Sin notas juzgadas no hay Preciso ni Ritmo regalados.
        let vacias = result_badges(0.0, 0, 0, 0, 0);
        assert!(vacias.iter().all(|b| !b.earned && b.progress == 0.0));
    }

    #[test]
    fn alpha_compensa_la_gamma_de_egui() {
        // Sin compensación, alpha(c, 34) se veía como ~90 (saturado).
        assert!(alpha(TEAL, 34).a() <= 8, "tinte tenue de verdad");
        assert!(alpha(TEAL, 110).a() <= 55);
        assert!(alpha(TEAL, 200).a() >= 140, "casi opaco sigue casi opaco");
        assert_eq!(alpha(TEAL, 255).a(), 255);
        assert_eq!(alpha(TEAL, 0).a(), 0);
    }

    #[test]
    fn precision_por_compas_desde_revision() {
        let review = demo_review();
        let bars = bar_precisions(&review);
        assert!(!bars.is_empty());
        assert!(bars.iter().all(|(_, p, _)| (0.0..=100.0).contains(p)));
        assert_eq!(bars.iter().map(|(_, _, n)| n).sum::<u32>(), review.len() as u32);
    }
}
