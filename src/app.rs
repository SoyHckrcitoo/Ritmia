//! Interfaz y lógica de juego de Ritmia (egui/eframe, glow/OpenGL).
//!
//! v2: rediseño premium con identidad propia — sidebar con iconos dibujados
//! por código, arte original por género (gradientes/formas), reproductor
//! inmersivo con juicios flotantes y partículas baratas para gráfica
//! integrada. Toda la funcionalidad v1 se conserva (Keys/Pads, MIDI+learn,
//! Tocar/Práctica, Auto BPM, Set Loop, Wait Mode, metrónomo, revisión,
//! cursos, pasos, géneros, objetivo diario/racha, XP/trofeos).

use crate::audio::AudioEngine;
use crate::lessons::{self, Lesson, Mode};
use crate::logic::{self, AutoBpm, LoopRange, ReviewNote};
use crate::midi::MidiEngine;
use crate::profile::{self, Profile, ACHIEVEMENTS};
use crate::scoring::{self, Judgement};
use crate::update::{self, Release, UpdateMsg};
use eframe::egui;
use egui::{Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, Vec2};
use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

pub const BG: Color32 = Color32::from_rgb(13, 16, 21);
pub const PANEL: Color32 = Color32::from_rgb(22, 27, 35);
pub const PANEL2: Color32 = Color32::from_rgb(31, 38, 48);
pub const TEXT: Color32 = Color32::from_rgb(238, 240, 244);
pub const MUTED: Color32 = Color32::from_rgb(148, 158, 172);
/// Borde sutil de tarjetas y separadores.
pub const LINE: Color32 = Color32::from_rgb(42, 50, 62);
/// Fondo de la barra lateral.
pub const SIDEBAR: Color32 = Color32::from_rgb(16, 20, 26);
pub const TEAL: Color32 = Color32::from_rgb(45, 212, 191);
pub const ORANGE: Color32 = Color32::from_rgb(245, 158, 11);
pub const PURPLE: Color32 = Color32::from_rgb(167, 139, 250);
pub const GREEN: Color32 = Color32::from_rgb(74, 222, 128);
pub const RED: Color32 = Color32::from_rgb(248, 113, 113);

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
    Home,
    Lessons(Mode),
    Game,
    Results,
    Settings,
    Achievements,
    Courses,
    CourseDetail,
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
    combo_at: Option<Instant>,
    burst_seed: u32,
}

impl Game {
    fn new(lesson: Lesson, preview: bool, play_mode: PlayMode, step: u8, loop_range: Option<LoopRange>) -> Self {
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
            combo_at: None,
            burst_seed: 0x9e37_79b9,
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
        if self.phase == Phase::Paused || self.phase == Phase::PreviewDone || self.waiting {
            return self.frozen_beats;
        }
        self.offset_beats + at.duration_since(self.origin).as_secs_f32() * self.beats_per_sec()
    }

    fn beats_now(&self) -> f32 {
        self.beats_at(Instant::now())
    }

    fn restart(&mut self, preview: bool) {
        let tempo = self.tempo_pct;
        let loop_on = self.loop_on;
        let wait_mode = self.wait_mode;
        let auto = self.auto_bpm;
        *self = Game::new(self.lesson.clone(), preview, self.play_mode, self.step, self.loop_range);
        self.tempo_pct = tempo;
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
        if self.phase != Phase::Paused {
            self.offset_beats = now_beats;
            self.origin = Instant::now();
        } else {
            self.frozen_beats = now_beats;
        }
    }

    fn precision(&self) -> f32 {
        scoring::precision(self.perfect, self.early, self.late, self.miss, self.wrong)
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
    max_combo: u32,
    xp_gained: u64,
    new_achievements: Vec<String>,
    review: Vec<ReviewNote>,
    advice: String,
    play_mode: PlayMode,
    step: u8,
    unlock_msg: Option<String>,
}

enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Working(String),
    Error(String),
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
    held_pads: HashSet<u8>,
    octave_base: u8, // nota base de la fila A-K (48 = Do3)
    update_state: UpdateState,
    update_rx: Option<Receiver<UpdateMsg>>,
    banner_dismissed: bool,
    demo: bool,
    status_msg: Option<String>,
    filter_genre: Option<&'static str>,
    filter_diff: u8,
    selected_step: u8,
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
        let audio = AudioEngine::new(profile.settings.volume, profile.settings.muted);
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
            held_pads: HashSet::new(),
            octave_base: 48,
            update_state: UpdateState::Idle,
            update_rx: if demo { None } else { Some(update::spawn_check()) },
            banner_dismissed: false,
            demo,
            status_msg: None,
            filter_genre: None,
            filter_diff: 0,
            selected_step: 4,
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
        };
        set_theme(app.profile.theme);
        if demo {
            app.seed_demo_profile();
            app.apply_demo(&demo_env);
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
                            g.states[i] = EventState::Hit(Judgement::Perfect);
                            g.perfect += 1;
                            g.combo += 1;
                            g.score += 300;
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
                    max_combo: 24,
                    xp_gained: 507,
                    new_achievements: vec!["Perfección".into(), "Combo x20".into()],
                    review: demo_review(),
                    advice: "Predominan las notas tardes (moradas): anticipa el golpe. El compás 3 es el más inconsistente: usa «Practicar esta sección».".into(),
                    play_mode: PlayMode::Tocar,
                    step: 4,
                    unlock_msg: None,
                });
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
            "instrumento" => {
                self.screen = Screen::Home;
                self.show_instrument = true;
                self.last_midi = Some((64, 96, Instant::now()));
                self.midi_history = vec![(60, 88), (62, 92), (64, 96), (67, 104)];
                self.held_notes.insert(64);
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
            "settings" | "ajustes" => self.screen = Screen::Settings,
            "logros" | "trofeos" => self.screen = Screen::Achievements,
            "resultados" => self.apply_demo("results"),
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

    fn save_profile(&self) {
        if !self.demo {
            self.profile.save();
        }
    }

    fn start_lesson(&mut self, mut lesson: Lesson, preview: bool, play_mode: PlayMode, step: u8, loop_range: Option<LoopRange>) {
        let step = step.clamp(1, 4);
        if step < 4 {
            let steps = logic::lesson_steps(&lesson.events);
            lesson.events = steps[(step - 1) as usize].clone();
        }
        self.game = Some(Game::new(lesson, preview, play_mode, step, loop_range));
        self.screen = Screen::Game;
        self.nav_at = Instant::now();
        self.show_instrument = false;
        self.held_notes.clear();
        self.held_pads.clear();
    }

    /// Entrada tocada (MIDI, teclado o ratón). target = nota MIDI o pad.
    fn handle_input(&mut self, mode: Mode, target: u8, velocity: u8, at: Instant) {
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
        let offset_ms = self.profile.settings.offset_ms;
        if let Some(g) = &mut self.game {
            if g.lesson.mode != mode {
                return;
            }
            if g.phase != Phase::Playing {
                g.flash = Some((target, Judgement::Perfect, Instant::now()));
                return;
            }
            let beats = g.beats_at(at);
            if beats < 0.0 {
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
                    let delta_ms = (beats - e.beat) * g.ms_per_beat() - offset_ms;
                    if best.map(|(_, d)| delta_ms.abs() < d.abs()).unwrap_or(true) {
                        best = Some((i, delta_ms));
                    }
                }
            }
            match best {
                Some((i, delta_ms)) if scoring::judge(delta_ms) != Judgement::Miss => {
                    let j = scoring::judge(delta_ms);
                    g.states[i] = EventState::Hit(j);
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

    fn release_input(&mut self, mode: Mode, target: u8) {
        match mode {
            Mode::Keys => {
                self.held_notes.remove(&target);
            }
            Mode::Pads => {
                self.held_pads.remove(&target);
            }
        }
    }

    fn poll_midi(&mut self) {
        while let Ok(ev) = self.midi.rx.try_recv() {
            if !ev.on {
                self.release_input(Mode::Keys, ev.note);
                if let Some(pad) = self.profile.pad_for_midi_note(ev.note) {
                    self.release_input(Mode::Pads, pad);
                }
                continue;
            }
            // Prueba en directo del modal de instrumento.
            self.last_midi = Some((ev.note, ev.velocity, Instant::now()));
            self.midi_history.push((ev.note, ev.velocity));
            if self.midi_history.len() > 8 {
                self.midi_history.remove(0);
            }
            if let Some(pad) = self.learn_pad.take() {
                // Learn: asigna esta nota MIDI al pad elegido (sin duplicados).
                for p in self.profile.pad_map.iter_mut() {
                    if *p == Some(ev.note) {
                        *p = None;
                    }
                }
                self.profile.pad_map[pad as usize] = Some(ev.note);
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
            match self.screen {
                Screen::Game => {
                    if let Some(g) = &self.game {
                        match g.lesson.mode {
                            Mode::Keys => self.handle_input(Mode::Keys, ev.note, ev.velocity, ev.at),
                            Mode::Pads => {
                                if let Some(pad) = self.profile.pad_for_midi_note(ev.note) {
                                    self.handle_input(Mode::Pads, pad, ev.velocity, ev.at);
                                } else {
                                    self.status_msg = Some(format!(
                                        "Nota MIDI {} sin pad asignado: asígnala en Ajustes (Asignar).",
                                        ev.note
                                    ));
                                }
                            }
                        }
                    }
                }
                _ => {
                    // Fuera de juego, el MIDI suena como piano (para probar).
                    self.audio.piano(ev.note, ev.velocity);
                    self.held_notes.insert(ev.note);
                }
            }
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
        let metronome_on = self.profile.settings.metronome;
        let subdiv = self.profile.settings.metronome_subdiv.max(1) as f32;
        let metro_kind = self.profile.settings.metronome_sound;
        let mut finish = false;
        let mut clicks: Vec<bool> = Vec::new();
        let mut preview_sounds: Vec<(Mode, u8)> = Vec::new();
        if let Some(g) = &mut self.game {
            if g.frozen_demo || g.phase == Phase::Paused || g.phase == Phase::PreviewDone || g.waiting {
                return;
            }
            let beats = g.beats_now();
            // Metrónomo con subdivisiones: click al cruzar cada subdivisión.
            let sub_int = (beats * subdiv).floor() as i32;
            if g.last_beat_int == i32::MIN {
                g.last_beat_int = sub_int;
            } else if sub_int > g.last_beat_int {
                for b in (g.last_beat_int + 1)..=sub_int {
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
                        preview_sounds.push((g.lesson.mode, e.target));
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
                    let window_beats = scoring::WINDOW_MS / g.ms_per_beat();
                    let mut missed_targets: Vec<u8> = Vec::new();
                    for (i, e) in g.lesson.events.iter().enumerate() {
                        if g.states[i] == EventState::Pending && beats > e.beat + window_beats {
                            g.states[i] = EventState::Missed;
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
                let no_pending = !g.states.iter().any(|st| *st == EventState::Pending);
                if beats > end_beat || (g.wait_mode && no_pending) {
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
                        g.reset_section();
                        if let Some(lr) = g.loop_range {
                            for (i, e) in g.lesson.events.iter().enumerate() {
                                if lr.contains_beat(e.beat) {
                                    g.states[i] = EventState::Pending;
                                    g.deltas[i] = None;
                                }
                            }
                            g.total_expected += g.lesson.events.iter().filter(|e| lr.contains_beat(e.beat)).count() as u32;
                            g.offset_beats = lr.start_beat();
                        } else {
                            g.total_expected += g.lesson.events.len() as u32;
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
                        finish = true;
                    }
                }
            }
        }
        for accent_click in clicks {
            self.audio.click_kind(accent_click, metro_kind);
        }
        for (mode, target) in preview_sounds {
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
        let Some(g) = self.game.take() else { return };
        self.flush_practice_time();
        let precision = g.precision();
        let stars = scoring::stars(precision);
        let xp_gained = (g.score / 20) as u64 + stars as u64 * 25 + 10;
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
        if !self.demo {
            let rank_before = logic::rank_index(logic::consistency_points(
                self.profile.total_practice_min(),
                self.profile.lessons_completed,
                self.profile.active_days(),
            ));
            let p = &mut self.profile;
            p.xp += xp_gained;
            p.lessons_completed += 1;
            p.touch_day();
            if !p.completed_lessons.iter().any(|c| c == g.lesson.id) {
                p.completed_lessons.push(g.lesson.id.to_string());
            }
            let entry = p.stars.entry(g.lesson.id.to_string()).or_insert(0);
            *entry = (*entry).max(stars);
            let step_entry = p.step_stars.entry(format!("{}#{}", g.lesson.id, g.step)).or_insert(0);
            *step_entry = (*step_entry).max(stars);
            let best = p.best_score.entry(g.lesson.id.to_string()).or_insert(0);
            *best = (*best).max(g.score);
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
                ("primera", p.lessons_completed >= 1),
                ("keys", g.lesson.mode == Mode::Keys),
                ("pads", g.lesson.mode == Mode::Pads),
                ("tres-estrellas", stars >= 3),
                ("combo-20", g.max_combo >= 20),
                ("cinco", p.lessons_completed >= 5),
                ("xp-1000", p.xp >= 1000),
                ("racha-3", p.streak >= 3),
                ("objetivo-diario", logic::daily_goal_met(&p.practice_secs, today, goal)),
                ("objetivo-semanal", logic::weekly_goal_met(&p.practice_secs, today, goal)),
                ("minutos-30", p.total_practice_min() >= 30.0),
                ("practica", g.play_mode == PlayMode::Practica),
                ("wait", g.used_wait),
                ("auto-bpm", g.auto_reached),
                ("curso", course_done),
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
            max_combo: g.max_combo,
            xp_gained,
            new_achievements,
            review,
            advice,
            play_mode: g.play_mode,
            step: g.step,
            unlock_msg,
        });
        self.screen = Screen::Results;
        self.nav_at = Instant::now();
    }

    fn flush_practice_time(&mut self) {
        let secs = self.practice_accum.floor() as u64;
        if secs > 0 && !self.demo {
            self.profile.add_practice_secs(secs);
            self.practice_accum -= secs as f32;
            self.save_profile();
        }
    }
}

// ---------- helpers de UI v2 ----------

fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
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
    let dark = lerp_color(BG, color, 0.16);
    let mid = lerp_color(BG, color, 0.30);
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
    // Resplandor suave arriba a la derecha.
    let glow_c = Pos2::new(rect.right() - rect.width() * 0.18, rect.top() + rect.height() * 0.1);
    for i in 0..8 {
        let r = rect.height() * (0.78 - i as f32 * 0.09);
        p.circle_filled(glow_c, r, alpha(color, 2));
    }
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
                    alpha(color, 90),
                );
            }
        }
        1 => {
            // Anillos concéntricos descentrados.
            let c = Pos2::new(rect.left() + rect.width() * 0.78, rect.center().y);
            for i in 0..6 {
                let r = rect.height() * (0.16 + i as f32 * 0.17);
                p.circle_stroke(c, r, Stroke::new(2.0_f32, alpha(color, 110 - i as u8 * 14)));
            }
            p.circle_filled(c, 5.0, alpha(color, 200));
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
                    Stroke::new(7.0_f32, alpha(color, 46)),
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
                    p.circle_filled(Pos2::new(x, y), 2.0, alpha(color, 70));
                    x += step;
                }
                y += step;
            }
            let c = Pos2::new(rect.left() + rect.width() * 0.24, rect.center().y);
            p.circle_stroke(c, rect.height() * 0.34, Stroke::new(3.0_f32, alpha(color, 170)));
            p.circle_filled(c, rect.height() * 0.12, alpha(color, 120));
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
            p.add(egui::Shape::convex_polygon(fill, alpha(color, 52), Stroke::NONE));
            p.add(egui::Shape::line(pts, Stroke::new(2.5_f32, alpha(color, 190))));
        }
    }
    // Viñeta inferior para que el texto encima se lea.
    p.rect_filled(
        Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - rect.height() * 0.34), rect.max),
        0.0,
        alpha(BG, 70),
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
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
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
        .rounding(16.0)
        .inner_margin(18.0)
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
    let h = 44.0;
    let w = width.max(text_width(ui, text, 16.0, true) + 44.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.14);
    let painter = ui.painter_at(rect.expand(6.0));
    if t > 0.01 {
        painter.rect_filled(rect.expand(3.0 * t), 14.0, alpha(color, (60.0 * t) as u8));
    }
    painter.rect_filled(rect, 12.0, lerp_color(color, shade(color, 1.18), t));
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
    let h = 44.0;
    let w = width.max(text_width(ui, text, 15.0, false) + 36.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.14);
    let painter = ui.painter_at(rect.expand(4.0));
    painter.rect_filled(rect, 12.0, lerp_color(PANEL2, Color32::from_rgb(44, 54, 68), t));
    painter.rect_stroke(rect, 12.0, Stroke::new(1.0_f32, lerp_color(LINE, accent(), t * 0.7)));
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 13.0, Stroke::new(2.0_f32, TEXT));
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(15.0), TEXT);
    resp
}

/// Botón pequeño para barras de control del reproductor.
fn small_button(ui: &mut egui::Ui, text: &str, active: bool) -> egui::Response {
    let w = text_width(ui, text, 13.5, active) + 26.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || active, 0.14);
    let painter = ui.painter_at(rect.expand(3.0));
    let base = if active { alpha(accent(), 46) } else { PANEL2 };
    painter.rect_filled(rect, 9.0, lerp_color(base, Color32::from_rgb(46, 56, 70), t * if active { 0.3 } else { 1.0 }));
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
    let w = text_width(ui, text, 13.5, active) + 30.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || active, 0.14);
    let painter = ui.painter_at(rect.expand(3.0));
    if active {
        painter.rect_filled(rect, 16.0, color);
        painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.5), Color32::from_rgb(9, 13, 15));
    } else {
        painter.rect_filled(rect, 16.0, lerp_color(PANEL, PANEL2, t));
        painter.rect_stroke(rect, 16.0, Stroke::new(1.0_f32, lerp_color(LINE, color, t)));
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
    let w = text_width(ui, text, 12.5, true) + 22.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 12.0, alpha(color, 34));
    painter.rect_stroke(rect, 12.0, Stroke::new(1.0_f32, alpha(color, 110)));
    painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.5), color);
}

/// Barra de progreso sin texto dentro (el texto va fuera: nunca se solapa).
fn progress_bar(ui: &mut egui::Ui, frac: f32, width: f32, color: Color32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(40.0), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, height / 2.0, Color32::from_rgb(38, 46, 58));
    let fw = rect.width() * frac.clamp(0.0, 1.0);
    if fw > 2.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new(fw.max(height), height));
        painter.rect_filled(fill, height / 2.0, color);
        painter.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(fw.max(height), height * 0.45)),
            height / 2.0,
            alpha(Color32::WHITE, 46),
        );
    }
}

/// Anillo de progreso (arco) dibujado con segmentos.
fn draw_ring(painter: &egui::Painter, center: Pos2, r: f32, frac: f32, color: Color32, width: f32) {
    painter.circle_stroke(center, r, Stroke::new(width, Color32::from_rgb(38, 46, 58)));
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
    ui.label(egui::RichText::new(title).size(21.0).strong().color(TEXT));
    if let Some(s) = subtitle {
        ui.label(egui::RichText::new(s).size(14.0).color(MUTED));
    }
    ui.add_space(10.0);
}

fn difficulty_dots(ui: &mut egui::Ui, level: u8, color: Color32) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(58.0, 14.0), Sense::hover());
    let painter = ui.painter_at(rect);
    for i in 0..5u8 {
        let c = Pos2::new(rect.left() + 6.0 + i as f32 * 12.0, rect.center().y);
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
        ui.add_space(14.0);
        // Logo: marca dibujada (teclas + pads) + nombre.
        ui.horizontal(|ui| {
            ui.add_space(if compact { 10.0 } else { 16.0 });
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
            if !compact {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("RITMIA").size(20.0).strong().color(TEXT));
                    ui.label(egui::RichText::new("Keys · Pads").size(12.0).color(MUTED));
                });
            }
        });
        ui.add_space(20.0);

        let in_library = matches!(self.screen, Screen::Lessons(_));
        let items: [(&str, &str, bool); 8] = [
            ("home", "Inicio", self.screen == Screen::Home),
            ("note", "Biblioteca", in_library && self.lib_mode.is_none()),
            ("keys", "Keys", in_library && self.lib_mode == Some(Mode::Keys)),
            ("pads", "Pads", in_library && self.lib_mode == Some(Mode::Pads)),
            ("course", "Cursos", matches!(self.screen, Screen::Courses | Screen::CourseDetail)),
            ("chart", "Progreso", self.screen == Screen::Calendar),
            ("trophy", "Trofeos", self.screen == Screen::Achievements),
            ("gear", "Ajustes", self.screen == Screen::Settings),
        ];
        let mut clicked: Option<usize> = None;
        for (i, (icon, label, active)) in items.iter().enumerate() {
            let h = 44.0;
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click());
            let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || *active, 0.16);
            let painter = ui.painter_at(rect);
            let inner = rect.shrink2(Vec2::new(10.0, 3.0));
            if *active {
                painter.rect_filled(inner, 11.0, alpha(accent(), 36));
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(inner.left(), inner.center().y - 11.0), Vec2::new(3.5, 22.0)),
                    2.0,
                    accent(),
                );
            } else if t > 0.01 {
                painter.rect_filled(inner, 11.0, alpha(PANEL2, (200.0 * t) as u8));
            }
            if resp.has_focus() {
                painter.rect_stroke(inner, 11.0, Stroke::new(2.0_f32, TEXT));
            }
            let icon_color = if *active { accent() } else { lerp_color(MUTED, TEXT, t) };
            let icon_rect = if compact {
                Rect::from_center_size(inner.center(), Vec2::splat(22.0))
            } else {
                Rect::from_min_size(Pos2::new(inner.left() + 14.0, inner.center().y - 11.0), Vec2::splat(22.0))
            };
            draw_icon(&painter, icon_rect, icon, icon_color);
            if !compact {
                painter.text(
                    Pos2::new(inner.left() + 48.0, inner.center().y),
                    Align2::LEFT_CENTER,
                    *label,
                    FontId::proportional(15.0),
                    if *active { TEXT } else { lerp_color(MUTED, TEXT, t) },
                );
            }
            let resp = if compact { resp.on_hover_text(*label) } else { resp };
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
            Some(4) => self.nav_to(Screen::Courses),
            Some(5) => self.nav_to(Screen::Calendar),
            Some(6) => self.nav_to(Screen::Achievements),
            Some(7) => self.nav_to(Screen::Settings),
            _ => {}
        }

        // Pie de la sidebar: instrumento + versión.
        let remaining = ui.available_height();
        if remaining > 150.0 {
            ui.add_space(remaining - 150.0);
        }
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(width - 24.0);
                let connected = self.midi.connected.is_some();
                egui::Frame::none()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .rounding(13.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                            let painter = ui.painter_at(dot);
                            if connected {
                                let pulse = 0.5 + 0.5 * (ui.ctx().input(|i| i.time) as f32 * 2.4).sin();
                                painter.circle_filled(dot.center(), 5.5 + pulse * 1.6, alpha(GREEN, 60));
                                painter.circle_filled(dot.center(), 4.2, GREEN);
                                ui.ctx().request_repaint_after(Duration::from_millis(120));
                            } else {
                                painter.circle_stroke(dot.center(), 4.2, Stroke::new(1.6_f32, MUTED));
                            }
                            if !compact {
                                ui.label(
                                    egui::RichText::new(if connected { "Instrumento listo" } else { "Sin instrumento" })
                                        .size(13.5)
                                        .strong()
                                        .color(TEXT),
                                );
                            }
                        });
                        if !compact {
                            ui.label(
                                egui::RichText::new(truncate(&friendly_midi_status(&self.midi), 34))
                                    .size(12.0)
                                    .color(MUTED),
                            );
                            ui.add_space(6.0);
                        }
                        if small_button(
                            ui,
                            if compact { "MIDI" } else if connected { "Probar" } else { "Conectar" },
                            false,
                        )
                        .clicked()
                        {
                            self.show_instrument = true;
                        }
                    });
                ui.add_space(8.0);
                if !compact {
                    ui.label(
                        egui::RichText::new(format!("Ritmia {}", update::CURRENT_VERSION))
                            .size(11.5)
                            .color(alpha(MUTED, 170)),
                    );
                }
            });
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
        };
        let today = profile::today();
        let goal = self.profile.settings.daily_goal_min;
        let mins = logic::minutes_on(&self.profile.practice_secs, today);
        // Cabecera pintada a mano con posiciones fijas: el texto nunca se
        // solapa con la barra de XP ni se comprime en columnas.
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 54.0), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.text(
            Pos2::new(rect.left(), rect.top() + 15.0),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(23.0),
            TEXT,
        );
        if !compact {
            painter.text(
                Pos2::new(rect.left(), rect.top() + 40.0),
                Align2::LEFT_CENTER,
                subtitle,
                FontId::proportional(13.0),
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
            Pos2::new(x, rect.top() + 47.0),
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
            format!("{}", self.profile.current_streak()),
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

    fn home_screen(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("home-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail = ui.available_width();
                let w = avail.min(1180.0).min((avail - 8.0).max(320.0));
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
        self.hero(ui, w);
        ui.add_space(18.0);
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

    fn hero(&mut self, ui: &mut egui::Ui, w: f32) {
        let Some((lesson, reason)) = self.recommended_lesson() else { return };
        let color = genre_color(lesson.genre);
        let step = self.selected_step;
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
                                        self.selected_step = s;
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
                self.start_lesson(lesson, false, PlayMode::Tocar, self.selected_step, None);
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
        self.page(ui, "library-scroll", 1180.0, |app, ui, w| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "Ruta por niveles o explora por género. Cada lección tiene 4 pasos progresivos y dos modos: \
                     Tocar a tempo objetivo o Práctica con Auto BPM, Set Loop y Wait Mode.",
                )
                .size(14.5)
                .color(MUTED),
            );
            ui.add_space(14.0);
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
                ui.label(egui::RichText::new("Paso").size(13.5).color(MUTED));
                for s in 1..=4u8 {
                    if chip(ui, &s.to_string(), app.selected_step == s, accent()).clicked() {
                        app.selected_step = s;
                    }
                }
                ui.label(
                    egui::RichText::new(logic::STEP_NAMES[(app.selected_step - 1) as usize])
                        .size(13.0)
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
                let cols = (((w + 16.0) / 392.0).floor() as usize).clamp(1, 3);
                let card_w = (w - (cols - 1) as f32 * 16.0 - (2 * cols - 2) as f32 * 8.0) / cols as f32;
                let mut start: Option<(Lesson, bool, PlayMode)> = None;
                for row in filtered.chunks(cols) {
                    ui.horizontal(|ui| {
                        for (i, lesson) in row.iter().enumerate() {
                            if i > 0 {
                                ui.add_space(16.0);
                            }
                            if let Some(s) = app.lesson_card(ui, lesson, card_w) {
                                start = Some(s);
                            }
                        }
                    });
                    ui.add_space(16.0);
                }
                if let Some((lesson, preview, play_mode)) = start {
                    let step = app.selected_step;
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
        let best = self.profile.best_score.get(lesson.id).copied();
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
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 104.0), Sense::click());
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
                    let icon_rect = Rect::from_min_size(Pos2::new(rect.left() + 14.0, rect.top() + 12.0), Vec2::splat(30.0));
                    painter.rect_filled(icon_rect.expand(5.0), 10.0, alpha(BG, 150));
                    draw_icon(
                        &painter,
                        icon_rect,
                        if lesson.mode == Mode::Keys { "keys" } else { "pads" },
                        TEXT,
                    );
                    // Estrellas arriba a la derecha.
                    painter.rect_filled(
                        Rect::from_min_max(Pos2::new(rect.right() - 76.0, rect.top() + 10.0), Pos2::new(rect.right() - 12.0, rect.top() + 38.0)),
                        9.0,
                        alpha(BG, 150),
                    );
                    draw_stars(&painter, Pos2::new(rect.right() - 70.0, rect.top() + 24.0), stars, 16.0);
                    // Género + drill abajo a la izquierda.
                    painter.text(
                        Pos2::new(rect.left() + 14.0, rect.bottom() - 16.0),
                        Align2::LEFT_CENTER,
                        lesson.genre,
                        FontId::proportional(13.0),
                        color,
                    );
                    if lesson.drill {
                        painter.text(
                            Pos2::new(rect.right() - 14.0, rect.bottom() - 16.0),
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

                    egui::Frame::none().inner_margin(16.0).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(w - 32.0);
                            ui.label(egui::RichText::new(lesson.title).size(19.0).strong().color(TEXT));
                            ui.add_space(3.0);
                            // Descripción con altura fija: tarjetas alineadas.
                            ui.allocate_ui_with_layout(
                                Vec2::new(w - 32.0, 40.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.label(egui::RichText::new(lesson.desc).size(13.5).color(MUTED));
                                },
                            );
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                difficulty_dots(ui, lesson.difficulty, color);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{:.0} BPM · {} · {} notas{}",
                                        lesson.bpm,
                                        duration_text(lesson),
                                        lesson.events.len(),
                                        best.map(|s| format!(" · Récord {s}")).unwrap_or_default()
                                    ))
                                    .size(12.5)
                                    .color(MUTED),
                                );
                            });
                            ui.add_space(10.0);
                            // Progreso por pasos: 4 segmentos con estrellas.
                            let seg_w = (w - 32.0 - 18.0) / 4.0;
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(w - 32.0, 30.0), Sense::hover());
                            let painter = ui.painter_at(rect);
                            for (i, s) in step_stars.iter().enumerate() {
                                let x = rect.left() + i as f32 * (seg_w + 6.0);
                                let seg = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(seg_w, 8.0));
                                painter.rect_filled(seg, 4.0, Color32::from_rgb(38, 46, 58));
                                if *s > 0 {
                                    painter.rect_filled(
                                        Rect::from_min_size(seg.min, Vec2::new(seg_w * (*s as f32 / 3.0), 8.0)),
                                        4.0,
                                        accent(),
                                    );
                                }
                                painter.text(
                                    Pos2::new(x + seg_w / 2.0, rect.top() + 20.0),
                                    Align2::CENTER_CENTER,
                                    format!("P{} {}", i + 1, stars_text(*s)),
                                    FontId::proportional(11.0),
                                    if *s > 0 { MUTED } else { alpha(MUTED, 130) },
                                );
                            }
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if ghost_button(ui, "Vista previa", 118.0).clicked() {
                                    action = Some((lesson.clone(), true, PlayMode::Tocar));
                                }
                                if ghost_button(ui, "Práctica", 104.0).clicked() {
                                    action = Some((lesson.clone(), false, PlayMode::Practica));
                                }
                                if primary_button(ui, "Tocar", accent(), 118.0).clicked() {
                                    action = Some((lesson.clone(), false, PlayMode::Tocar));
                                }
                            });
                        });
                    });
                });
            });
        action
    }

    fn courses_screen(&mut self, ui: &mut egui::Ui) {
        self.page(ui, "courses-scroll", 1180.0, |app, ui, w| {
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
            let cols = if w >= 760.0 { 2 } else { 1 };
            let card_w = (w - (cols - 1) as f32 * 16.0 - (2 * cols - 2) as f32 * 8.0) / cols as f32;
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
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(card_w, 108.0), Sense::click());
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
                                    egui::Frame::none().inner_margin(18.0).show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width(card_w - 36.0);
                                            ui.label(egui::RichText::new(course.title).size(20.0).strong().color(TEXT));
                                            ui.add_space(4.0);
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(card_w - 36.0, 42.0),
                                                egui::Layout::top_down(egui::Align::Min),
                                                |ui| {
                                                    ui.label(egui::RichText::new(course.goal).size(14.0).color(MUTED));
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
                                            progress_bar(ui, prog.percent / 100.0, card_w - 36.0, color, 8.0);
                                            ui.add_space(14.0);
                                            ui.horizontal(|ui| {
                                                if primary_button(
                                                    ui,
                                                    if prog.completed == 0 { "Empezar curso" } else { "Continuar curso" },
                                                    color,
                                                    190.0,
                                                )
                                                .clicked()
                                                {
                                                    continue_id = Some(course.id);
                                                }
                                                if ghost_button(ui, "Ver secuencia", 160.0).clicked() {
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
        self.page(ui, "course-detail-scroll", 980.0, |app, ui, w| {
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
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 132.0), Sense::hover());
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
                            FontId::proportional(27.0),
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
                    // Nodo de la línea de tiempo.
                    let (node, _) = ui.allocate_exact_size(Vec2::new(46.0, 96.0), Sense::hover());
                    let painter = ui.painter_at(node);
                    let cx = node.center().x;
                    if i + 1 < course.lesson_ids.len() {
                        painter.line_segment(
                            [Pos2::new(cx, node.top() + 40.0), Pos2::new(cx, node.bottom() + 14.0)],
                            Stroke::new(2.5_f32, if done { alpha(GREEN, 170) } else { LINE }),
                        );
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
                    // Tarjeta de la lección.
                    let card_w = w - 54.0;
                    egui::Frame::none()
                        .fill(if is_next { PANEL2 } else { PANEL })
                        .stroke(Stroke::new(if is_next { 1.6_f32 } else { 1.0_f32 }, if is_next { color } else { LINE }))
                        .rounding(15.0)
                        .inner_margin(16.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.set_width(card_w - 32.0);
                                ui.vertical(|ui| {
                                    ui.set_width((card_w - 320.0).max(260.0));
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(egui::RichText::new(lesson.title).size(18.0).strong().color(TEXT));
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
                let step = app.selected_step;
                app.start_lesson(lesson, false, play_mode, step, None);
            }
        });
    }

    fn calendar_screen(&mut self, ui: &mut egui::Ui) {
        self.page(ui, "calendar-scroll", 1080.0, |app, ui, w| {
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
            ui.add_space(10.0);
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
            let cell_h = 84.0;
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
                        painter.rect_filled(rect, 12.0, fill);
                        painter.rect_stroke(
                            rect,
                            12.0,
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
        self.page(ui, "results-scroll", 1080.0, |app, ui, w| {
            let r = app.results.as_ref().unwrap();
            let title = r.title.clone();
            let mode = r.mode;
            let lesson_id = r.lesson_id.clone();
            let play_mode = r.play_mode;
            let step = r.step;
            let (score, precision, stars, xp) = (r.score, r.precision, r.stars, r.xp_gained);
            let rows = [
                ("Perfectas", r.perfect, GREEN),
                ("Adelantadas", r.early, ORANGE),
                ("Tardes", r.late, PURPLE),
                ("Fallos (se pasaron)", r.miss, RED),
                ("Notas equivocadas", r.wrong, RED),
            ];
            let max_combo = r.max_combo;
            let advice = r.advice.clone();
            let new_ach = r.new_achievements.clone();
            let unlock = r.unlock_msg.clone();
            let review = r.review.clone();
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
            ui.add_space(10.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("¡Lección terminada!").size(15.0).strong().color(accent()));
                ui.label(egui::RichText::new(&title).size(34.0).strong().color(TEXT));
                ui.label(
                    egui::RichText::new(format!("Modo {} · {}", play_mode.label(), logic::STEP_NAMES[(step - 1) as usize]))
                        .size(14.0)
                        .color(MUTED),
                );
            });
            ui.add_space(18.0);

            let two_cols = w >= 760.0;
            let left_w = if two_cols { 380.0 } else { w };
            let right_w = if two_cols { w - left_w - 32.0 } else { w };
            let left = |app: &mut Self, ui: &mut egui::Ui| {
                let _ = app;
                card_frame().show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.set_width(left_w - 36.0);
                        // Anillo de precisión con la nota S/A/B/C.
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(190.0), Sense::hover());
                        let painter = ui.painter_at(rect.expand(8.0));
                        let anim = ui.ctx().animate_value_with_time(
                            egui::Id::new(("results-ring", lesson_id.clone())),
                            precision / 100.0,
                            0.9,
                        );
                        painter.circle_filled(rect.center(), 84.0, alpha(grade_color, 18));
                        draw_ring(&painter, rect.center(), 78.0, anim, grade_color, 13.0);
                        painter.text(
                            Pos2::new(rect.center().x, rect.center().y - 16.0),
                            Align2::CENTER_CENTER,
                            grade,
                            FontId::proportional(64.0),
                            grade_color,
                        );
                        painter.text(
                            Pos2::new(rect.center().x, rect.center().y + 34.0),
                            Align2::CENTER_CENTER,
                            format!("{:.0}% precisión", anim * 100.0),
                            FontId::proportional(15.0),
                            MUTED,
                        );
                        ui.add_space(10.0);
                        let (srect, _) = ui.allocate_exact_size(Vec2::new(118.0, 34.0), Sense::hover());
                        draw_stars(&ui.painter_at(srect), Pos2::new(srect.left(), srect.center().y), stars, 32.0);
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            tag(ui, &format!("{score} puntos"), accent());
                            tag(ui, &format!("+{xp} XP"), ORANGE);
                            tag(ui, &format!("Combo máx. x{max_combo}"), PURPLE);
                        });
                    });
                });
            };
            let right = |ui: &mut egui::Ui| {
                card_frame().show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(right_w - 36.0);
                        ui.label(egui::RichText::new("Desglose").size(18.0).strong().color(TEXT));
                        ui.add_space(10.0);
                        let max_count = rows.iter().map(|(_, c, _)| *c).max().unwrap_or(1).max(1);
                        for (label, value, color) in rows {
                            ui.horizontal(|ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(170.0, 22.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
                                        ui.painter_at(dot).circle_filled(dot.center(), 5.0, color);
                                        ui.label(egui::RichText::new(label).size(14.0).color(MUTED));
                                    },
                                );
                                progress_bar(ui, value as f32 / max_count as f32, (right_w - 300.0).max(90.0), color, 10.0);
                                ui.label(egui::RichText::new(value.to_string()).size(16.0).strong().color(color));
                            });
                            ui.add_space(7.0);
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

            ui.add_space(20.0);
            ui.horizontal_wrapped(|ui| {
                if primary_button(ui, "Repetir lección", accent(), 200.0).clicked() {
                    action = Some("repeat");
                }
                if ghost_button(ui, &format!("Practicar compás {}", practice_bar + 1), 210.0).clicked() {
                    action = Some("practice-section");
                }
                if let Some(next) = &next_lesson {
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

            match action {
                Some("repeat") => {
                    if let Some(lesson) = app.lessons.iter().find(|l| l.id == lesson_id).cloned() {
                        app.start_lesson(lesson, false, play_mode, step, None);
                    }
                }
                Some("practice-section") => {
                    if let Some(lesson) = app.lessons.iter().find(|l| l.id == lesson_id).cloned() {
                        app.start_lesson(
                            lesson,
                            false,
                            PlayMode::Practica,
                            step,
                            Some(LoopRange::new(practice_bar, practice_bar + 1)),
                        );
                    }
                }
                Some("next") => {
                    if let Some(lesson) = next_lesson {
                        app.start_lesson(lesson, false, PlayMode::Tocar, step, None);
                    }
                }
                Some("review") => app.go(Screen::Review),
                Some("lessons") => app.open_library(Some(mode), None),
                Some("home") => app.nav_to(Screen::Home),
                _ => {}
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
                if let Some(lesson) = app.lessons.iter().find(|l| l.id == lesson_id).cloned() {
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
                            "Keys usa la nota MIDI directa. Para Pads, asigna cada pad abajo (learn). \
                             Sin instrumento puedes tocar con el teclado del ordenador y el ratón.",
                        )
                        .size(13.0)
                        .color(MUTED),
                    );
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
                        ui.label(egui::RichText::new("Offset de calibración").size(14.0).color(TEXT));
                        if ui
                            .add(egui::Slider::new(&mut app.profile.settings.offset_ms, -200.0..=200.0).suffix(" ms"))
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.label(
                        egui::RichText::new("Si todo te sale «tarde» por latencia, sube el offset; si sale «adelantado», bájalo.")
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
                    ui.label(egui::RichText::new("Asignar pads MIDI (learn)").size(19.0).strong().color(TEXT));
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
                                                egui::RichText::new(match app.profile.pad_map[pad as usize] {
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
                        app.save_profile();
                        app.status_msg = Some("Mapeo de pads restablecido (notas MIDI 36–51).".into());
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
                }
                self.status_msg = Some(friendly_midi_status(&self.midi));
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
                self.status_msg = Some(format!("Instrumento conectado: {port}. Toca una nota para probarlo."));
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
                                                    if let Some(pad) = self.profile.pad_for_midi_note(note) {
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
                            if ghost_button(ui, "Asignar pads (learn)", 220.0).clicked() {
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


// ---------- reproductor ----------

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
    [TEAL, ORANGE, Color32::from_rgb(96, 165, 250), PURPLE][lessons::pad_sound(pad) as usize]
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
        if self.show_instrument {
            return;
        }
        let Some(mode) = self.game.as_ref().map(|g| g.lesson.mode) else { return };
        let mut inputs: Vec<(u8, bool)> = Vec::new();
        let mut octave_delta = 0i32;
        ctx.input(|i| {
            match mode {
                Mode::Keys => {
                    for (key, semis, _) in KEY_ROW {
                        if i.key_pressed(key) {
                            inputs.push(((self.octave_base as i32 + semis) as u8, true));
                        }
                        if i.key_released(key) {
                            inputs.push(((self.octave_base as i32 + semis) as u8, false));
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
                        if i.key_pressed(*key) {
                            inputs.push((pad as u8, true));
                        }
                        if i.key_released(*key) {
                            inputs.push((pad as u8, false));
                        }
                    }
                }
            }
        });
        if octave_delta != 0 {
            self.octave_base = (self.octave_base as i32 + octave_delta).clamp(36, 60) as u8;
            self.status_msg = Some(format!("Fila A–K ahora desde {}", lessons::note_name(self.octave_base)));
        }
        for (target, pressed) in inputs {
            if pressed {
                self.handle_input(mode, target, 105, Instant::now());
            } else {
                self.release_input(mode, target);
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
            self.game = None;
            self.open_library(Some(mode), None);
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
                let preview = g.phase == Phase::Preview || g.phase == Phase::PreviewDone;
                g.restart(preview);
            }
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
        let mut action: Option<&str> = None;
        let mut new_bpm: Option<f32> = None;
        let mut metro_toggle: Option<bool> = None;
        let mut subdiv_change: Option<u8> = None;
        let metro_on = self.profile.settings.metronome;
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
                    ui.label(egui::RichText::new(&g.display_title).size(22.0).strong().color(TEXT));
                    ui.horizontal(|ui| {
                        tag(ui, g.lesson.mode.label(), accent());
                        tag(ui, g.lesson.genre, color);
                        tag(ui, g.play_mode.label(), if g.play_mode == PlayMode::Practica { ORANGE } else { MUTED });
                        if g.lesson.drill {
                            tag(ui, "Drill · bucle", ORANGE);
                        }
                        ui.label(
                            egui::RichText::new(format!("{:.0} BPM", g.current_bpm()))
                                .size(13.5)
                                .strong()
                                .color(MUTED),
                        );
                    });
                });
                {
                    let counts = format!(
                        "Perfectas {} · Adelantadas {} · Tardes {} · Fallos {} · {:.0} FPS",
                        g.perfect,
                        g.early,
                        g.late,
                        g.miss + g.wrong,
                        self.fps_ema
                    );
                    let block_w = text_width(ui, &counts, 12.0, false) + 10.0;
                    ui.add_space((ui.available_width() - block_w).max(0.0));
                }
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
                                    .size(17.0)
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.label(
                                egui::RichText::new(format!("Combo x{}", g.combo))
                                    .size(19.0 + pop * 9.0)
                                    .strong()
                                    .color(combo_color),
                            );
                            ui.label(
                                egui::RichText::new(format!("{:.0}%", g.precision()))
                                    .size(17.0)
                                    .strong()
                                    .color(accent()),
                            );
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "Perfectas {} · Adelantadas {} · Tardes {} · Fallos {} · {:.0} FPS",
                                g.perfect,
                                g.early,
                                g.late,
                                g.miss + g.wrong,
                                self.fps_ema
                            ))
                            .size(12.0)
                            .color(MUTED),
                        );
                    });
                });
            });
            ui.add_space(10.0);

            // Progreso por compases.
            let beats = g.beats_now();
            let total_bars = g.total_bars();
            let current_bar = logic::bar_of(beats.max(0.0)).min(total_bars - 1);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(if beats < 0.0 {
                        "Cuenta atrás".to_string()
                    } else {
                        format!("Compás {} de {}", current_bar + 1, total_bars)
                    })
                    .size(13.0)
                    .strong()
                    .color(TEXT),
                );
                if g.loops > 0 {
                    ui.label(egui::RichText::new(format!("Vuelta {}", g.loops + 1)).size(13.0).color(ORANGE));
                }
                if let Some(lr) = g.loop_range {
                    ui.label(
                        egui::RichText::new(format!("Set Loop: compases {}–{}", lr.start_bar + 1, lr.end_bar))
                            .size(13.0)
                            .color(accent()),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Metrónomo visual: 4 puntos, el 1 en naranja.
                    let current = beats.floor() as i32;
                    for i in (0..4).rev() {
                        let active = beats >= -4.0 && current.rem_euclid(4) == i && g.phase != Phase::Paused;
                        let frac = beats.fract().abs();
                        let r = if active { 8.5 - frac * 2.5 } else { 6.0 };
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(19.0), Sense::hover());
                        let painter = ui.painter_at(rect.expand(7.0));
                        let c = if i == 0 { ORANGE } else { accent() };
                        if active {
                            painter.circle_filled(rect.center(), r + 4.0, alpha(c, 55));
                            painter.circle_filled(rect.center(), r, c);
                        } else {
                            painter.circle_filled(rect.center(), r, Color32::from_rgb(38, 46, 58));
                        }
                    }
                    ui.label(egui::RichText::new("Metrónomo").size(12.5).color(MUTED));
                });
            });
            ui.add_space(6.0);
            {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::hover());
                let painter = ui.painter_at(rect);
                let seg_w = (rect.width() - (total_bars - 1) as f32 * 4.0) / total_bars as f32;
                for bar in 0..total_bars {
                    let x = rect.left() + bar as f32 * (seg_w + 4.0);
                    let seg = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(seg_w, 10.0));
                    let in_loop = g.loop_range.map(|lr| bar >= lr.start_bar && bar < lr.end_bar).unwrap_or(false);
                    painter.rect_filled(seg, 5.0, if in_loop { alpha(accent(), 40) } else { Color32::from_rgb(38, 46, 58) });
                    let bar_frac = ((beats - bar as f32 * 4.0) / 4.0).clamp(0.0, 1.0);
                    if bar_frac > 0.0 {
                        painter.rect_filled(
                            Rect::from_min_size(seg.min, Vec2::new((seg_w * bar_frac).max(10.0), 10.0)),
                            5.0,
                            if bar == current_bar && beats >= 0.0 { color } else { shade(color, 0.75) },
                        );
                    }
                    if in_loop {
                        painter.rect_stroke(seg, 5.0, Stroke::new(1.2_f32, alpha(accent(), 150)));
                    }
                }
            }
            ui.add_space(10.0);

            // Controles principales.
            ui.horizontal_wrapped(|ui| {
                match g.phase {
                    Phase::Paused => {
                        if small_button(ui, "Reanudar (Espacio)", true).clicked() {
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
                        if small_button(ui, "Pausa (Espacio)", false).clicked() {
                            action = Some("pause");
                        }
                    }
                }
                if small_button(
                    ui,
                    if g.lesson.mode == Mode::Keys { "Reiniciar (R)" } else { "Reiniciar (Retroceso)" },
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
                for (value, name) in [(1u8, "Negras"), (2, "Corcheas"), (3, "Tresillos"), (4, "Semicorcheas")] {
                    if chip(ui, name, metro_subdiv == value, PURPLE).clicked() {
                        subdiv_change = Some(value);
                    }
                }
                if g.phase == Phase::Playing || g.phase == Phase::Paused {
                    if small_button(ui, "Terminar", false).on_hover_text("Terminar y ver resultados").clicked() {
                        action = Some("finish");
                    }
                }
            });

            // Panel de Práctica.
            if g.play_mode == PlayMode::Practica {
                ui.add_space(8.0);
                egui::Frame::none()
                    .fill(alpha(ORANGE, 18))
                    .stroke(Stroke::new(1.0_f32, alpha(ORANGE, 80)))
                    .rounding(13.0)
                    .inner_margin(12.0)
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
            } else if !short_window {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Tempo objetivo {:.0} BPM · En Práctica puedes bajar el BPM, usar Auto BPM, Set Loop y Wait Mode.",
                        g.lesson.bpm
                    ))
                    .size(12.5)
                    .color(alpha(MUTED, 200)),
                );
            }

            // Estado + feedback breve (se omite en ventana baja: ya lo dicen los juicios flotantes).
            if !short_window {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let state = match g.phase {
                    Phase::Preview => "Vista previa: escucha y mira, sin puntuar",
                    Phase::PreviewDone => "Vista previa terminada: pulsa Intro para jugar",
                    Phase::Paused => "En pausa",
                    Phase::Playing if beats < 0.0 => "Prepárate…",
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
            ui.add_space(8.0);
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
                    let preview = g.phase == Phase::Preview || g.phase == Phase::PreviewDone;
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
                    let bar = logic::bar_of(g.beats_now().max(0.0));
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
            Some("finish") => {
                self.finish_game();
                return;
            }
            Some("exit") => {
                let mode = self.game.as_ref().map(|g| g.lesson.mode).unwrap_or(Mode::Keys);
                self.game = None;
                self.open_library(Some(mode), None);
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

        // Lienzo inmersivo a la altura disponible.
        let mode = self.game.as_ref().unwrap().lesson.mode;
        let canvas_h = (ui.available_height() - 34.0).clamp(230.0, 660.0);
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
                    g.restart(false);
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
                self.game = None;
                self.open_library(Some(mode), None);
                return;
            }
            _ => {}
        }

        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(match (mode, short_window) {
                (Mode::Keys, false) => format!(
                    "Teclado: fila A–K desde {} (Z/X cambia de octava) · Ratón: clic en el piano · MIDI: nota directa · Espacio: pausa · R: reiniciar · Esc: salir",
                    lessons::note_name(self.octave_base)
                ),
                (Mode::Keys, true) => format!(
                    "Fila A–K desde {} (Z/X octava) · ratón · MIDI · Espacio: pausa · Esc: salir",
                    lessons::note_name(self.octave_base)
                ),
                (Mode::Pads, false) => "Teclado: 1234 / QWER / ASDF / ZXCV según la rejilla · Ratón: clic en un pad · MIDI: mapeo de Ajustes · Espacio: pausa · Retroceso: reiniciar · Esc: salir".into(),
                (Mode::Pads, true) => "1234 / QWER / ASDF / ZXCV · ratón · MIDI · Espacio: pausa · Esc: salir".into(),
            })
            .size(12.5)
            .color(MUTED),
        );
    }

    /// Cuenta atrás grande, pausa y fin de vista previa sobre el lienzo.
    fn game_overlays(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, canvas: Rect) -> Option<String> {
        let g = self.game.as_ref()?;
        let beats = g.beats_now();
        let painter = ui.painter_at(canvas);
        if g.phase == Phase::Playing && beats < 0.0 {
            // Cuenta atrás con anillo de pulso.
            painter.rect_filled(canvas, 16.0, alpha(BG, 120));
            let n = (-beats).ceil() as i32;
            let frac = 1.0 - beats.fract().abs();
            let c = Pos2::new(canvas.center().x, canvas.center().y - 26.0);
            painter.circle_filled(c, 92.0, alpha(BG, 190));
            draw_ring(&painter, c, 82.0, frac, accent(), 8.0);
            let scale = 1.0 + frac * 0.12;
            painter.text(c, Align2::CENTER_CENTER, n.to_string(), FontId::proportional(96.0 * scale), TEXT);
            painter.text(
                Pos2::new(canvas.center().x, c.y + 122.0),
                Align2::CENTER_CENTER,
                "Prepárate… manos en posición",
                FontId::proportional(19.0),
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
        if g.phase == Phase::Paused || g.phase == Phase::PreviewDone {
            painter.rect_filled(canvas, 16.0, alpha(BG, 168));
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
                                    if ghost_button(ui, if paused { "Reiniciar" } else { "Repetir vista previa" }, 160.0).clicked() {
                                        clicked = Some(if paused { "restart".into() } else { "preview".into() });
                                    }
                                    if paused && ghost_button(ui, "Terminar", 130.0).clicked() {
                                        clicked = Some("finish".into());
                                    }
                                    if ghost_button(ui, "Salir", 110.0).clicked() {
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
fn canvas_background(painter: &egui::Painter, rect: Rect, color: Color32) {
    let strips = 22;
    for i in 0..strips {
        let t = i as f32 / (strips - 1) as f32;
        let y0 = rect.top() + rect.height() * i as f32 / strips as f32;
        let y1 = rect.top() + rect.height() * (i + 1) as f32 / strips as f32 + 1.0;
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(rect.left(), y0), Pos2::new(rect.right(), y1)),
            0.0,
            lerp_color(Color32::from_rgb(17, 21, 28), Color32::from_rgb(11, 14, 19), t),
        );
    }
    let glow = Pos2::new(rect.center().x, rect.top() + rect.height() * 0.32);
    for i in 0..8 {
        let r = rect.width() * (0.30 - i as f32 * 0.032);
        painter.circle_filled(glow, r, alpha(color, 1));
    }
    painter.rect_stroke(rect, 16.0, Stroke::new(1.0_f32, LINE));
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
                if is_bar { alpha(TEXT, 52) } else { alpha(TEXT, 20) },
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
    for (dy, a, wdt) in [(0.0f32, 40u8, 13.0f32), (0.0, 80, 7.0), (0.0, 255, 3.0)] {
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

impl RitmiaApp {
    fn keys_canvas(&mut self, ui: &mut egui::Ui, height: f32) -> Rect {
        let width = ui.available_width();
        let (rect, _response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let Some(g) = &self.game else { return rect };
        let genre_c = genre_color(g.lesson.genre);
        canvas_background(&painter, rect, genre_c);
        let fall_h = height * 0.64;
        let hit_y = rect.top() + fall_h;
        let piano_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 14.0, hit_y + 6.0),
            Pos2::new(rect.right() - 14.0, rect.bottom() - 12.0),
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
        let beats = g.beats_now();

        // Carriles: uno por tecla blanca, con brillo en el objetivo cercano.
        let next_targets: Vec<u8> = g
            .lesson
            .events
            .iter()
            .enumerate()
            .filter(|(i, e)| g.states[*i] == EventState::Pending && e.beat - beats >= -0.1 && e.beat - beats < 1.0)
            .map(|(_, e)| e.target)
            .collect();
        for (i, note) in whites.iter().enumerate() {
            let x = piano_rect.left() + i as f32 * white_w;
            let lane = Rect::from_min_max(Pos2::new(x, rect.top() + 10.0), Pos2::new(x + white_w, hit_y));
            if next_targets.contains(note) {
                let pulse = 0.5 + 0.5 * (beats * std::f32::consts::TAU).sin();
                painter.rect_filled(lane, 0.0, alpha(accent(), (26.0 + 30.0 * pulse) as u8));
            } else if i % 2 == 0 {
                painter.rect_filled(lane, 0.0, alpha(TEXT, 7));
            }
            painter.line_segment(
                [Pos2::new(x, rect.top() + 10.0), Pos2::new(x, hit_y)],
                Stroke::new(1.0_f32, alpha(TEXT, 22)),
            );
        }
        // Carriles de teclas negras (estrechos y oscuros).
        for note in lessons::KEYS_LOW..=72u8 {
            if !lessons::is_black(note) {
                continue;
            }
            let (x, w) = key_x(note);
            let lane = Rect::from_min_max(Pos2::new(x, rect.top() + 10.0), Pos2::new(x + w, hit_y));
            if next_targets.contains(&note) {
                let pulse = 0.5 + 0.5 * (beats * std::f32::consts::TAU).sin();
                painter.rect_filled(lane, 0.0, alpha(ORANGE, (34.0 + 36.0 * pulse) as u8));
            } else {
                painter.rect_filled(lane, 0.0, alpha(Color32::BLACK, 52));
            }
        }
        beat_lines(&painter, rect, hit_y, fall_h, beats);

        // Notas cayendo (ventana de 4 pulsos).
        for (i, e) in g.lesson.events.iter().enumerate() {
            let dt = e.beat - beats;
            if !(-0.7..=4.0).contains(&dt) {
                continue;
            }
            let (x, w) = key_x(e.target);
            let y = hit_y - (dt / 4.0) * (fall_h - 18.0);
            let note_h = 30.0;
            let note_rect = Rect::from_min_size(Pos2::new(x + 2.5, y - note_h), Vec2::new(w - 5.0, note_h));
            let (color, dim) = match g.states[i] {
                EventState::Pending => (if lessons::is_black(e.target) { ORANGE } else { accent() }, 1.0),
                EventState::Hit(j) => (judgement_color(j), (1.0 + dt * 1.4).clamp(0.0, 1.0)),
                EventState::Missed => (Color32::from_rgb(120, 70, 70), (0.85 + dt).clamp(0.15, 0.85)),
                EventState::Previewed => (GREEN, 0.95),
            };
            if dim > 0.02 {
                falling_note(&painter, note_rect, color, &lessons::note_name(e.target), dim);
            }
        }

        hit_line(&painter, rect, hit_y, beats, g.flash);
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

        // Ratón sobre el piano (respuesta inmediata al pulsar).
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
                self.handle_input(Mode::Keys, note, 105, Instant::now());
                self.release_input(Mode::Keys, note);
            }
        }
        rect
    }

    fn pads_canvas(&mut self, ui: &mut egui::Ui, height: f32) -> Rect {
        let width = ui.available_width();
        let (rect, _response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let Some(g) = &self.game else { return rect };
        let genre_c = genre_color(g.lesson.genre);
        canvas_background(&painter, rect, genre_c);
        let fall_h = height * if height < 340.0 { 0.44 } else { 0.52 };
        let hit_y = rect.top() + fall_h;
        let lanes_rect = Rect::from_min_max(Pos2::new(rect.left() + 14.0, rect.top()), Pos2::new(rect.right() - 14.0, hit_y));
        let lane_w = lanes_rect.width() / 16.0;
        let lane_x = |pad: u8| lanes_rect.left() + pad as f32 * lane_w;
        let beats = g.beats_now();
        let next_targets: Vec<u8> = g
            .lesson
            .events
            .iter()
            .enumerate()
            .filter(|(i, e)| g.states[*i] == EventState::Pending && e.beat - beats >= -0.1 && e.beat - beats < 1.0)
            .map(|(_, e)| e.target)
            .collect();

        // Carriles por pad, agrupados de 4 en 4 con color por sonido.
        for pad in 0..16u8 {
            let x = lane_x(pad);
            let color = pad_color(pad);
            let lane = Rect::from_min_max(Pos2::new(x, rect.top() + 44.0), Pos2::new(x + lane_w, hit_y));
            if next_targets.contains(&pad) {
                let pulse = 0.5 + 0.5 * (beats * std::f32::consts::TAU).sin();
                painter.rect_filled(lane, 0.0, alpha(color, (30.0 + 34.0 * pulse) as u8));
            } else if (pad / 4) % 2 == 0 {
                painter.rect_filled(lane, 0.0, alpha(TEXT, 6));
            }
            let group_edge = pad % 4 == 0;
            painter.line_segment(
                [Pos2::new(x, rect.top() + 44.0), Pos2::new(x, hit_y)],
                Stroke::new(if group_edge { 1.8_f32 } else { 1.0_f32 }, alpha(TEXT, if group_edge { 44 } else { 20 })),
            );
            // Cabecera del carril: número + inicial del sonido.
            let head = Rect::from_center_size(Pos2::new(x + lane_w / 2.0, rect.top() + 24.0), Vec2::new(lane_w - 6.0, 34.0));
            painter.rect_filled(head, 8.0, alpha(color, if next_targets.contains(&pad) { 90 } else { 34 }));
            painter.text(
                Pos2::new(head.center().x, head.center().y - 7.0),
                Align2::CENTER_CENTER,
                format!("{}", pad + 1),
                FontId::proportional(13.0),
                TEXT,
            );
            painter.text(
                Pos2::new(head.center().x, head.center().y + 9.0),
                Align2::CENTER_CENTER,
                &lessons::pad_sound_name(pad)[..1],
                FontId::proportional(11.0),
                color,
            );
        }
        beat_lines(&painter, rect, hit_y, fall_h - 30.0, beats);

        // Golpes cayendo hacia su carril.
        for (i, e) in g.lesson.events.iter().enumerate() {
            let dt = e.beat - beats;
            if !(-0.7..=4.0).contains(&dt) {
                continue;
            }
            let x = lane_x(e.target);
            let y = hit_y - (dt / 4.0) * (fall_h - 64.0);
            let block = Rect::from_min_size(Pos2::new(x + 3.0, y - 28.0), Vec2::new(lane_w - 6.0, 28.0));
            let (color, dim) = match g.states[i] {
                EventState::Pending => (pad_color(e.target), 1.0),
                EventState::Hit(j) => (judgement_color(j), (1.0 + dt * 1.4).clamp(0.0, 1.0)),
                EventState::Missed => (Color32::from_rgb(120, 70, 70), (0.85 + dt).clamp(0.15, 0.85)),
                EventState::Previewed => (GREEN, 0.95),
            };
            if dim > 0.02 {
                falling_note(&painter, block, color, &format!("{}", e.target + 1), dim);
            }
        }

        hit_line(&painter, rect, hit_y, beats, g.flash);

        // Rejilla 4×4 con color por sonido y onda al acertar.
        let grid_top = hit_y + 16.0;
        let grid_h = rect.bottom() - 14.0 - grid_top;
        let pad_h = ((grid_h - 18.0) / 4.0).max(26.0);
        let pad_w = ((rect.width() - 90.0).min(720.0) - 30.0) / 4.0;
        let grid_w = pad_w * 4.0 + 30.0;
        let grid_left = rect.center().x - grid_w / 2.0;
        let flash = g.flash;
        let mut pad_rects: Vec<(u8, Rect)> = Vec::new();
        let mut pad_centers: Vec<Pos2> = vec![Pos2::ZERO; 16];
        for pad in 0..16u8 {
            let (col, row) = ((pad % 4) as f32, (pad / 4) as f32);
            let pr = Rect::from_min_size(
                Pos2::new(grid_left + col * (pad_w + 10.0), grid_top + row * (pad_h + 6.0)),
                Vec2::new(pad_w, pad_h),
            );
            pad_rects.push((pad, pr));
            pad_centers[pad as usize] = pr.center();
            let color = pad_color(pad);
            let held = self.held_pads.contains(&pad);
            let flash_j = match flash {
                Some((t, j, at)) if t == pad && at.elapsed() < Duration::from_millis(380) => Some(j),
                _ => None,
            };
            // Sombra + cuerpo con degradado.
            painter.rect_filled(pr.translate(Vec2::new(0.0, 5.0)), 13.0, Color32::from_black_alpha(105));
            let body = if let Some(j) = flash_j {
                judgement_color(j)
            } else if held {
                color
            } else {
                lerp_color(PANEL2, color, 0.16)
            };
            painter.rect_filled(pr, 13.0, body);
            painter.rect_filled(
                Rect::from_min_size(pr.min, Vec2::new(pr.width(), pr.height() * 0.4)),
                13.0,
                alpha(Color32::WHITE, if held || flash_j.is_some() { 52 } else { 18 }),
            );
            // Franja de color del sonido arriba.
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(pr.left() + 12.0, pr.top() + 8.0), Vec2::new(34.0, 5.0)),
                3.0,
                if held || flash_j.is_some() { Color32::from_rgb(9, 13, 15) } else { color },
            );
            painter.rect_stroke(
                pr,
                13.0,
                Stroke::new(1.6_f32, if held || flash_j.is_some() { alpha(TEXT, 160) } else { alpha(color, 130) }),
            );
            if next_targets.contains(&pad) && flash_j.is_none() {
                let pulse = 0.5 + 0.5 * (beats * std::f32::consts::TAU).sin();
                painter.rect_stroke(pr.expand(2.5), 15.0, Stroke::new(2.2_f32, alpha(color, (140.0 + 100.0 * pulse) as u8)));
            }
            let ink = if held || flash_j.is_some() { Color32::from_rgb(9, 13, 15) } else { TEXT };
            painter.text(
                Pos2::new(pr.center().x, pr.center().y - if pad_h < 44.0 { 0.0 } else { 7.0 }),
                Align2::CENTER_CENTER,
                format!("{} · {}", pad + 1, lessons::pad_sound_name(pad)),
                FontId::proportional(if pad_h < 44.0 { 12.5 } else { 14.5 }),
                ink,
            );
            // Tecla del ordenador como chip (solo si el pad es alto).
            if pad_h >= 44.0 {
            let chip_r = Rect::from_center_size(Pos2::new(pr.center().x, pr.center().y + 13.0), Vec2::new(22.0, 17.0));
            painter.rect_filled(chip_r, 4.0, alpha(Color32::BLACK, if held { 40 } else { 70 }));
            painter.text(
                chip_r.center(),
                Align2::CENTER_CENTER,
                PAD_KEYS[pad as usize].1,
                FontId::proportional(11.5),
                if held { ink } else { MUTED },
            );
            }
        }

        // Onda/partículas sobre el pad golpeado y juicios flotantes.
        draw_bursts(&painter, g, |target| pad_centers[target as usize]);
        draw_popups(&painter, g, hit_y, |target| lane_x(target) + lane_w / 2.0, rect);

        // Ratón sobre la rejilla (respuesta inmediata).
        if let Some(pos) = pointer_just_pressed_in(ui, rect) {
            for (pad, pr) in pad_rects {
                if pr.contains(pos) {
                    self.handle_input(Mode::Pads, pad, 112, Instant::now());
                    self.release_input(Mode::Pads, pad);
                    break;
                }
            }
        }
        rect
    }
}


// ---------- bucle principal ----------

impl eframe::App for RitmiaApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_midi();
        self.poll_update(ctx);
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
            let playing = self
                .game
                .as_ref()
                .map(|g| g.phase == Phase::Playing && g.beats_now() >= 0.0)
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

        egui::SidePanel::left("sidebar")
            .exact_width(if compact_sidebar { 74.0 } else { 216.0 })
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
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(22.0, 13.0)))
            .show(ctx, |ui| {
                self.header(ui, compact_header);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(22.0, 8.0)))
            .show(ctx, |ui| {
                // Fondo: gradiente suave + resplandores de marca (barato).
                let bg_rect = ui.max_rect().expand(22.0);
                let painter = ui.painter_at(bg_rect);
                let strips = 18;
                for i in 0..strips {
                    let t = i as f32 / (strips - 1) as f32;
                    let y0 = bg_rect.top() + bg_rect.height() * i as f32 / strips as f32;
                    let y1 = bg_rect.top() + bg_rect.height() * (i + 1) as f32 / strips as f32 + 1.0;
                    painter.rect_filled(
                        Rect::from_min_max(Pos2::new(bg_rect.left(), y0), Pos2::new(bg_rect.right(), y1)),
                        0.0,
                        lerp_color(Color32::from_rgb(16, 20, 27), BG, t),
                    );
                }
                for i in 0..8 {
                    painter.circle_filled(
                        Pos2::new(bg_rect.right() - 120.0, bg_rect.top() - 60.0),
                        260.0 - i as f32 * 28.0,
                        alpha(accent(), 2),
                    );
                    painter.circle_filled(
                        Pos2::new(bg_rect.left() + 60.0, bg_rect.bottom() + 40.0),
                        220.0 - i as f32 * 24.0,
                        alpha(PURPLE, 2),
                    );
                }

                match self.screen {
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
                }

                // Transición suave entre pantallas (fundido corto).
                let nav_age = self.nav_at.elapsed().as_secs_f32();
                if nav_age < 0.26 && self.screen != Screen::Game {
                    let t = nav_age / 0.26;
                    let rect = ui.max_rect().expand(22.0);
                    ui.painter_at(rect).rect_filled(
                        rect,
                        0.0,
                        Color32::from_black_alpha((150.0 * (1.0 - t) * (1.0 - t)) as u8),
                    );
                    ctx.request_repaint();
                }
            });

        // Modal de instrumento por encima de todo.
        self.instrument_modal(ctx);
    }
}
