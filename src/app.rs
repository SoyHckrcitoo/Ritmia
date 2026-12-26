//! Interfaz y lógica de juego de Ritmia (egui/eframe, glow/OpenGL).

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

pub const BG: Color32 = Color32::from_rgb(20, 23, 28);
pub const PANEL: Color32 = Color32::from_rgb(28, 32, 39);
pub const PANEL2: Color32 = Color32::from_rgb(36, 41, 50);
pub const TEXT: Color32 = Color32::from_rgb(232, 230, 223);
pub const MUTED: Color32 = Color32::from_rgb(154, 160, 170);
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
        }
    }

    fn beats_per_sec(&self) -> f32 {
        self.lesson.bpm * (self.tempo_pct / 100.0) / 60.0
    }

    fn ms_per_beat(&self) -> f32 {
        60_000.0 / (self.lesson.bpm * (self.tempo_pct / 100.0))
    }

    fn beats_at(&self, at: Instant) -> f32 {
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
        };
        set_theme(app.profile.theme);
        if demo {
            app.apply_demo(&demo_env);
        }
        app
    }

    fn apply_demo(&mut self, what: &str) {
        match what {
            "keys" | "pads" => {
                let id = if what == "keys" { "keys-06" } else { "pads-09" };
                if let Some(lesson) = self.lessons.iter().find(|l| l.id == id).cloned() {
                    let mut g = Game::new(lesson, false, PlayMode::Tocar, 4, None);
                    let target_beat = if what == "keys" { 4.2 } else { 3.3 };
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
                    g.flash = Some((g.lesson.events[0].target, Judgement::Perfect, Instant::now()));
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
                    self.game = Some(g);
                    self.screen = Screen::Game;
                }
            }
            "cursos" => self.screen = Screen::Courses,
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
            "lessons" => self.screen = Screen::Lessons(Mode::Keys),
            "pads-list" => self.screen = Screen::Lessons(Mode::Pads),
            "settings" => self.screen = Screen::Settings,
            "logros" => self.screen = Screen::Achievements,
            _ => self.screen = Screen::Home,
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
                            ("¡Verde! A tiempo", GREEN)
                        }
                        Judgement::Early => {
                            g.early += 1;
                            ("Naranja: adelantado", ORANGE)
                        }
                        Judgement::Late => {
                            g.late += 1;
                            ("Morado: tarde", PURPLE)
                        }
                        Judgement::Miss => unreachable!(),
                    };
                    g.flash = Some((target, j, Instant::now()));
                    g.feedback = Some((format!("{label} ({delta_ms:+.0} ms)"), color, Instant::now()));
                }
                _ => {
                    g.wrong += 1;
                    g.combo = 0;
                    g.flash = Some((target, Judgement::Miss, Instant::now()));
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
            if g.phase == Phase::Paused || g.phase == Phase::PreviewDone || g.waiting {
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
                    for (i, e) in g.lesson.events.iter().enumerate() {
                        if g.states[i] == EventState::Pending && beats > e.beat + window_beats {
                            g.states[i] = EventState::Missed;
                            g.miss += 1;
                            g.combo = 0;
                            g.feedback = Some(("Fallo: se te pasó una nota".into(), RED, Instant::now()));
                        }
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

// ---------- helpers de UI ----------

fn stars_text(n: u8) -> String {
    (0..3).map(|i| if i < n { '★' } else { '☆' }).collect()
}

fn big_button(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(17.0).strong().color(Color32::from_rgb(10, 14, 16)))
            .fill(color)
            .min_size(Vec2::new(170.0, 46.0))
            .rounding(10.0),
    )
}

fn nav_button(ui: &mut egui::Ui, text: &str, active: bool) -> egui::Response {
    let mut rt = egui::RichText::new(text).size(15.0);
    if active {
        rt = rt.strong().color(accent());
    } else {
        rt = rt.color(TEXT);
    }
    ui.add(egui::Button::new(rt).fill(if active { PANEL2 } else { PANEL }).rounding(8.0))
}

impl RitmiaApp {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("RITMIA").size(24.0).strong().color(accent()));
            ui.add_space(14.0);
            if nav_button(ui, "Inicio", self.screen == Screen::Home).clicked() {
                self.screen = Screen::Home;
            }
            if nav_button(ui, "Keys", self.screen == Screen::Lessons(Mode::Keys)).clicked() {
                self.screen = Screen::Lessons(Mode::Keys);
            }
            if nav_button(ui, "Pads", self.screen == Screen::Lessons(Mode::Pads)).clicked() {
                self.screen = Screen::Lessons(Mode::Pads);
            }
            if nav_button(ui, "Cursos", self.screen == Screen::Courses || self.screen == Screen::CourseDetail).clicked() {
                self.screen = Screen::Courses;
            }
            if nav_button(ui, "Progreso", self.screen == Screen::Calendar).clicked() {
                self.screen = Screen::Calendar;
            }
            if nav_button(ui, "Trofeos", self.screen == Screen::Achievements).clicked() {
                self.screen = Screen::Achievements;
            }
            if nav_button(ui, "Ajustes", self.screen == Screen::Settings).clicked() {
                self.screen = Screen::Settings;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Nivel {} · {} XP · Racha {} día(s)",
                        self.profile.level(),
                        self.profile.xp,
                        self.profile.current_streak()
                    ))
                    .color(MUTED),
                );
            });
        });
        // Banner de actualización.
        if !self.banner_dismissed {
            if let UpdateState::Available(rel) = &self.update_state {
                let rel = rel.clone();
                ui.add_space(4.0);
                egui::Frame::none().fill(PANEL2).rounding(8.0).inner_margin(8.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "Hay una versión nueva de Ritmia: {} (tienes {}). Se descarga, se verifica y se instala sola.",
                                rel.version,
                                update::CURRENT_VERSION
                            ))
                            .color(ORANGE),
                        );
                        if ui.button("Actualizar ahora").clicked() {
                            self.update_rx = Some(update::spawn_install(rel.clone()));
                            self.update_state = UpdateState::Working("Preparando descarga…".into());
                        }
                        if ui.button("Ahora no").clicked() {
                            self.banner_dismissed = true;
                        }
                    });
                });
            }
        }
        if let UpdateState::Working(s) = &self.update_state {
            ui.label(egui::RichText::new(format!("Actualización: {s}")).color(accent()));
        }
    }

    fn home_screen(&mut self, ui: &mut egui::Ui) {
        ui.add_space(18.0);
        ui.label(egui::RichText::new("Aprende tocando de verdad").size(34.0).strong().color(TEXT));
        ui.label(
            egui::RichText::new(
                "Conecta tu teclado o controlador MIDI, o usa el teclado del ordenador y el ratón. \
                 Las notas caen hacia su tecla o pad: verde a tiempo, naranja adelantado, morado tarde.",
            )
            .size(16.0)
            .color(MUTED),
        );
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            for (mode, title, desc) in [
                (Mode::Keys, "Keys · Piano", "12 lecciones: notas, escalas, acordes, melodías y dos manos."),
                (Mode::Pads, "Pads · Finger drumming", "12 lecciones: kick, snare, hat y clap en la rejilla 4×4."),
            ] {
                egui::Frame::none().fill(PANEL).rounding(14.0).inner_margin(18.0).show(ui, |ui| {
                  ui.vertical(|ui| {
                    ui.set_width(500.0);
                    ui.label(egui::RichText::new(title).size(24.0).strong().color(TEXT));
                    ui.label(egui::RichText::new(desc).color(MUTED));
                    ui.add_space(10.0);
                    let done = self.lessons.iter().filter(|l| l.mode == mode && self.profile.stars.get(l.id).copied().unwrap_or(0) > 0).count();
                    ui.label(egui::RichText::new(format!("{done}/12 lecciones con estrella")).color(accent()));
                    ui.add_space(8.0);
                    if big_button(ui, &format!("Jugar {}", mode.label()), accent()).clicked() {
                        self.screen = Screen::Lessons(mode);
                    }
                  });
                });
                ui.add_space(14.0);
            }
        });
        ui.add_space(18.0);
        egui::Frame::none().fill(PANEL).rounding(14.0).inner_margin(16.0).show(ui, |ui| {
            ui.label(egui::RichText::new("Tu progreso").size(19.0).strong().color(TEXT));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(format!("Nivel {}", self.profile.level()));
                ui.add(egui::ProgressBar::new(self.profile.level_progress()).desired_width(260.0).text(format!("{} / 500 XP", self.profile.xp % 500)));
                ui.label(format!("Racha: {} día(s)", self.profile.current_streak()));
                ui.label(format!("Lecciones completadas: {}", self.profile.lessons_completed));
                ui.label(format!("Trofeos: {}/{}", self.profile.achievements.len(), ACHIEVEMENTS.len()));
            });
            ui.add_space(8.0);
            ui.label(egui::RichText::new(format!("MIDI: {}", self.midi.status)).color(MUTED));
            ui.label(egui::RichText::new(&self.audio.status).color(MUTED));
            ui.label(
                egui::RichText::new(
                    "Sin hardware: Keys con la fila A–K (Z/X cambia de octava) y ratón sobre el piano; \
                     Pads con 1234 / QWER / ASDF / ZXCV y ratón sobre la rejilla.",
                )
                .color(MUTED),
            );
        });
        self.daily_rank_block(ui);
    }

    fn daily_rank_block(&mut self, ui: &mut egui::Ui) {
        let today = profile::today();
        let goal = self.profile.settings.daily_goal_min;
        let mins = logic::minutes_on(&self.profile.practice_secs, today);
        let week_days = logic::week_goal_days(&self.profile.practice_secs, today, goal);
        let points = logic::consistency_points(
            self.profile.total_practice_min(),
            self.profile.lessons_completed,
            self.profile.active_days(),
        );
        let rank = logic::rank_index(points);
        ui.add_space(14.0);
        egui::Frame::none().fill(PANEL).rounding(14.0).inner_margin(16.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(430.0);
                    ui.label(egui::RichText::new("Objetivo diario").size(19.0).strong().color(TEXT));
                    ui.add(
                        egui::ProgressBar::new((mins / goal).clamp(0.0, 1.0))
                            .desired_width(360.0)
                            .text(format!("{mins:.0} / {goal:.0} min hoy")),
                    );
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Semana:").color(MUTED));
                        let start = logic::week_start(today);
                        for i in 0..7 {
                            let met = logic::daily_goal_met(&self.profile.practice_secs, start + i, goal);
                            let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            ui.painter().circle_filled(rect.center(), 8.0, if met { GREEN } else { PANEL2 });
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                ["L", "M", "X", "J", "V", "S", "D"][i as usize],
                                FontId::proportional(10.0),
                                if met { Color32::from_rgb(10, 14, 16) } else { MUTED },
                            );
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "Objetivo semanal: {week_days}/3 días{}",
                                if week_days >= 3 { " ¡cumplido!" } else { "" }
                            ))
                            .color(if week_days >= 3 { GREEN } else { MUTED }),
                        );
                    });
                    if ui.button("Ver calendario de progreso").clicked() {
                        self.screen = Screen::Calendar;
                    }
                });
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(logic::RANKS[rank].name).size(21.0).strong().color(ORANGE));
                    ui.label(egui::RichText::new(format!("{points} puntos de constancia (participación, no precisión)")).color(MUTED));
                    if let Some(next) = logic::RANKS.get(rank + 1) {
                        ui.label(
                            egui::RichText::new(format!(
                                "Siguiente: {} a los {} pts · Desbloquea: {}",
                                next.name, next.points_needed, next.unlock
                            ))
                            .color(MUTED),
                        );
                    } else {
                        ui.label(egui::RichText::new("Rango máximo alcanzado.").color(GREEN));
                    }
                    if ui.button("Ver cursos").clicked() {
                        self.screen = Screen::Courses;
                    }
                });
            });
        });
    }

    fn lessons_screen(&mut self, ui: &mut egui::Ui, mode: Mode) {
        ui.add_space(10.0);
        ui.label(egui::RichText::new("Biblioteca de lecciones").size(28.0).strong().color(TEXT));
        ui.label(
            egui::RichText::new(
                "Ruta por niveles o explora por género. Cada lección tiene 4 pasos progresivos (libres, con recomendación de seguir el orden) y dos modos: Tocar a tempo objetivo o Práctica con Auto BPM, Set Loop y Wait Mode.",
            )
            .color(MUTED),
        );
        ui.add_space(8.0);
        // Filtros: modo + género + dificultad.
        ui.horizontal_wrapped(|ui| {
            if nav_button(ui, "Keys · Piano", mode == Mode::Keys).clicked() {
                self.screen = Screen::Lessons(Mode::Keys);
            }
            if nav_button(ui, "Pads · Finger drumming", mode == Mode::Pads).clicked() {
                self.screen = Screen::Lessons(Mode::Pads);
            }
            ui.label("Género:");
            egui::ComboBox::from_id_salt("filter-genre")
                .selected_text(self.filter_genre.unwrap_or("Todos"))
                .show_ui(ui, |ui| {
                    if ui.selectable_label(self.filter_genre.is_none(), "Todos").clicked() {
                        self.filter_genre = None;
                    }
                    for g in lessons::GENRES {
                        if ui.selectable_label(self.filter_genre == Some(g), *g).clicked() {
                            self.filter_genre = Some(g);
                        }
                    }
                });
            ui.label("Dificultad:");
            egui::ComboBox::from_id_salt("filter-diff")
                .selected_text(if self.filter_diff == 0 { "Todas".to_string() } else { self.filter_diff.to_string() })
                .show_ui(ui, |ui| {
                    if ui.selectable_label(self.filter_diff == 0, "Todas").clicked() {
                        self.filter_diff = 0;
                    }
                    for d in 1..=5u8 {
                        if ui.selectable_label(self.filter_diff == d, d.to_string()).clicked() {
                            self.filter_diff = d;
                        }
                    }
                });
            ui.label("Paso:");
            for step in 1..=4u8 {
                if nav_button(ui, &step.to_string(), self.selected_step == step).clicked() {
                    self.selected_step = step;
                }
            }
            ui.label(egui::RichText::new(logic::STEP_NAMES[(self.selected_step - 1) as usize]).color(accent()));
        });
        ui.add_space(10.0);
        let mut start: Option<(Lesson, bool, PlayMode)> = None;
        let step = self.selected_step;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut shown = 0;
            for (idx, lesson) in self.lessons.iter().filter(|l| l.mode == mode).enumerate() {
                if let Some(g) = self.filter_genre {
                    if lesson.genre != g {
                        continue;
                    }
                }
                if self.filter_diff != 0 && lesson.difficulty != self.filter_diff {
                    continue;
                }
                shown += 1;
                egui::Frame::none().fill(PANEL).rounding(12.0).inner_margin(14.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(600.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(format!("{}. {}", idx + 1, lesson.title)).size(19.0).strong().color(TEXT));
                                ui.label(egui::RichText::new(lesson.genre).color(accent()).strong());
                                if lesson.drill {
                                    ui.label(egui::RichText::new("DRILL · bucle").color(ORANGE).strong());
                                }
                            });
                            ui.label(egui::RichText::new(lesson.desc).color(MUTED));
                            let dots = format!("{}/5", lesson.difficulty);
                            let step_stars: Vec<String> = (1..=4u8)
                                .map(|st| {
                                    let n = self.profile.step_stars.get(&format!("{}#{st}", lesson.id)).copied().unwrap_or(0);
                                    format!("P{st}:{}", stars_text(n))
                                })
                                .collect();
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} BPM · Dificultad {} · {} notas{}",
                                    lesson.bpm as i32,
                                    dots,
                                    lesson.events.len(),
                                    self.profile
                                        .best_score
                                        .get(lesson.id)
                                        .map(|s| format!(" · Récord {s}"))
                                        .unwrap_or_default()
                                ))
                                .color(MUTED),
                            );
                            ui.label(egui::RichText::new(step_stars.join("  ")).color(MUTED).size(13.0));
                        });
                        ui.vertical(|ui| {
                            let stars = self.profile.stars.get(lesson.id).copied().unwrap_or(0);
                            ui.label(egui::RichText::new(stars_text(stars)).size(22.0).color(ORANGE));
                            ui.horizontal(|ui| {
                                if ui.button("Vista previa").clicked() {
                                    start = Some((lesson.clone(), true, PlayMode::Tocar));
                                }
                                if ui.button("Práctica").clicked() {
                                    start = Some((lesson.clone(), false, PlayMode::Practica));
                                }
                                if big_button(ui, "Tocar", accent()).clicked() {
                                    start = Some((lesson.clone(), false, PlayMode::Tocar));
                                }
                            });
                        });
                    });
                });
                ui.add_space(8.0);
            }
            if shown == 0 {
                ui.label(egui::RichText::new("Ninguna lección con esos filtros en este modo. Prueba otro género o cambia Keys/Pads.").color(MUTED));
            }
        });
        if let Some((lesson, preview, play_mode)) = start {
            self.start_lesson(lesson, preview, play_mode, step, None);
        }
    }

    fn results_screen(&mut self, ui: &mut egui::Ui) {
        let Some(r) = &self.results else {
            self.screen = Screen::Home;
            return;
        };
        // Copia local para no pelear con el borrow checker en los botones.
        let title = r.title.clone();
        let mode = r.mode;
        let lesson_id = r.lesson_id.clone();
        let play_mode = r.play_mode;
        let step = r.step;
        let (score, precision, stars, xp) = (r.score, r.precision, r.stars, r.xp_gained);
        let rows = [
            ("Verdes (a tiempo)", r.perfect, GREEN),
            ("Naranjas (adelantadas)", r.early, ORANGE),
            ("Moradas (tardes)", r.late, PURPLE),
            ("Fallos (se pasaron)", r.miss, RED),
            ("Notas equivocadas", r.wrong, RED),
            ("Combo máximo", r.max_combo, accent()),
        ];
        let advice = r.advice.clone();
        let new_ach = r.new_achievements.clone();
        let unlock = r.unlock_msg.clone();
        let mut action: Option<&str> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(format!("Resultados · {title}")).size(30.0).strong().color(TEXT));
                ui.label(egui::RichText::new(format!("Modo {} · {}", play_mode.label(), logic::STEP_NAMES[(step - 1) as usize])).color(MUTED));
                ui.label(egui::RichText::new(stars_text(stars)).size(54.0).color(ORANGE));
                ui.label(egui::RichText::new(format!("{score} puntos · {precision:.0}% de precisión · +{xp} XP")).size(20.0).color(accent()));
                ui.add_space(12.0);
                egui::Frame::none().fill(PANEL).rounding(14.0).inner_margin(18.0).show(ui, |ui| {
                    ui.set_width(560.0);
                    for (label, value, color) in rows {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(label).color(MUTED));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(value.to_string()).size(18.0).strong().color(color));
                            });
                        });
                    }
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new("Qué mejorar").size(17.0).strong().color(TEXT));
                    ui.label(egui::RichText::new(&advice).color(MUTED));
                    if !new_ach.is_empty() {
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new(format!("Trofeos nuevos: {}", new_ach.join(", "))).color(ORANGE).strong());
                    }
                    if let Some(u) = &unlock {
                        ui.label(egui::RichText::new(u).color(GREEN).strong());
                    }
                });
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if big_button(ui, "Repetir lección", accent()).clicked() {
                        action = Some("repeat");
                    }
                    if big_button(ui, "Revisar nota a nota", ORANGE).clicked() {
                        action = Some("review");
                    }
                    if big_button(ui, "Más lecciones", PANEL2).clicked() {
                        action = Some("lessons");
                    }
                    if big_button(ui, "Inicio", PANEL2).clicked() {
                        action = Some("home");
                    }
                });
            });
        });
        match action {
            Some("repeat") => {
                if let Some(lesson) = self.lessons.iter().find(|l| l.id == lesson_id).cloned() {
                    self.start_lesson(lesson, false, play_mode, step, None);
                }
            }
            Some("review") => self.screen = Screen::Review,
            Some("lessons") => self.screen = Screen::Lessons(mode),
            Some("home") => self.screen = Screen::Home,
            _ => {}
        }
    }

    fn review_screen(&mut self, ui: &mut egui::Ui) {
        let Some(r) = &self.results else {
            self.screen = Screen::Home;
            return;
        };
        let title = r.title.clone();
        let mode = r.mode;
        let lesson_id = r.lesson_id.clone();
        let step = r.step;
        let review = r.review.clone();
        let inconsistent = logic::inconsistent_bars(&review);
        let mut practice_bar: Option<u32> = None;
        let mut back = false;
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Revisión · {title}")).size(26.0).strong().color(TEXT));
            if ui.button("Volver a resultados").clicked() {
                back = true;
            }
        });
        ui.label(
            egui::RichText::new("Cada nota con su desviación en ms. Los compases inconsistentes van marcados: practícalos con Set Loop.")
                .color(MUTED),
        );
        ui.add_space(10.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut bars: Vec<u32> = review.iter().map(|n| n.bar).collect();
            bars.dedup();
            for bar in bars {
                let bad = inconsistent.contains(&bar);
                egui::Frame::none()
                    .fill(if bad { Color32::from_rgb(52, 36, 36) } else { PANEL })
                    .rounding(12.0)
                    .inner_margin(14.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("Compás {}", bar + 1))
                                    .size(18.0)
                                    .strong()
                                    .color(if bad { RED } else { TEXT }),
                            );
                            if bad {
                                ui.label(egui::RichText::new("inconsistente").color(RED));
                            }
                            if ui.button("Practicar esta sección").clicked() {
                                practice_bar = Some(bar);
                            }
                        });
                        for n in review.iter().filter(|n| n.bar == bar) {
                            let (label, color) = match n.judgement {
                                Judgement::Perfect => ("a tiempo", GREEN),
                                Judgement::Early => ("temprano", ORANGE),
                                Judgement::Late => ("tarde", PURPLE),
                                Judgement::Miss => ("fallo", RED),
                            };
                            let target_name = match mode {
                                Mode::Keys => lessons::note_name(n.target),
                                Mode::Pads => format!("Pad {} ({})", n.target + 1, lessons::pad_sound_name(n.target)),
                            };
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(format!("Pulso {:.2}", n.beat)).color(MUTED));
                                ui.label(egui::RichText::new(target_name).color(TEXT));
                                ui.label(egui::RichText::new(label).strong().color(color));
                                ui.label(
                                    egui::RichText::new(match n.delta_ms {
                                        Some(d) => format!("{d:+.0} ms"),
                                        None => "no tocada".into(),
                                    })
                                    .color(MUTED),
                                );
                            });
                        }
                    });
                ui.add_space(8.0);
            }
            if review.is_empty() {
                ui.label("Sin notas registradas en esta actuación.");
            }
        });
        if back {
            self.screen = Screen::Results;
        }
        if let Some(bar) = practice_bar {
            if let Some(lesson) = self.lessons.iter().find(|l| l.id == lesson_id).cloned() {
                self.start_lesson(lesson, false, PlayMode::Practica, step, Some(LoopRange::new(bar, bar + 1)));
            }
        }
    }

    fn courses_screen(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.label(egui::RichText::new("Cursos").size(28.0).strong().color(TEXT));
        ui.label(
            egui::RichText::new("Secuencias ordenadas por técnica y objetivo. La siguiente lección se recomienda al completar la anterior, sin bloqueo duro: la biblioteca libre sigue abierta.")
                .color(MUTED),
        );
        ui.add_space(12.0);
        let mut open: Option<&'static str> = None;
        let mut continue_course: Option<&'static str> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for course in logic::COURSES {
                let prog = logic::course_progress(course, &self.profile.completed_lessons, &self.profile.stars);
                let duration = logic::course_duration_min(course, &self.lessons);
                egui::Frame::none().fill(PANEL).rounding(14.0).inner_margin(16.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(700.0);
                            ui.label(egui::RichText::new(course.title).size(21.0).strong().color(TEXT));
                            ui.label(egui::RichText::new(course.goal).color(MUTED));
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {} lecciones · ~{:.0} min estimados · {} estrellas",
                                    course.level, prog.total, duration, prog.stars
                                ))
                                .color(MUTED),
                            );
                            ui.add(
                                egui::ProgressBar::new(prog.percent / 100.0)
                                    .desired_width(420.0)
                                    .text(format!("{}/{} · {:.0}%", prog.completed, prog.total, prog.percent)),
                            );
                        });
                        ui.vertical(|ui| {
                            if big_button(ui, if prog.completed == 0 { "Empezar" } else { "Continuar" }, accent()).clicked() {
                                continue_course = Some(course.id);
                            }
                            if ui.button("Ver secuencia").clicked() {
                                open = Some(course.id);
                            }
                        });
                    });
                });
                ui.add_space(10.0);
            }
        });
        if let Some(id) = open {
            self.selected_course = Some(id);
            self.profile.current_course = Some(id.to_string());
            self.save_profile();
            self.screen = Screen::CourseDetail;
        }
        if let Some(id) = continue_course {
            self.selected_course = Some(id);
            self.profile.current_course = Some(id.to_string());
            self.save_profile();
            if let Some(course) = logic::COURSES.iter().find(|c| c.id == id) {
                let prog = logic::course_progress(course, &self.profile.completed_lessons, &self.profile.stars);
                let next_id = prog.next_lesson_id.unwrap_or(course.lesson_ids[0]);
                if let Some(lesson) = self.lessons.iter().find(|l| l.id == next_id).cloned() {
                    self.start_lesson(lesson, false, PlayMode::Tocar, 4, None);
                }
            }
        }
    }

    fn course_detail_screen(&mut self, ui: &mut egui::Ui) {
        let Some(course) = logic::COURSES.iter().find(|c| Some(c.id) == self.selected_course) else {
            self.screen = Screen::Courses;
            return;
        };
        let prog = logic::course_progress(course, &self.profile.completed_lessons, &self.profile.stars);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("← Cursos").clicked() {
                self.screen = Screen::Courses;
            }
            ui.label(egui::RichText::new(course.title).size(26.0).strong().color(TEXT));
        });
        ui.label(egui::RichText::new(course.goal).color(MUTED));
        ui.label(
            egui::RichText::new(format!(
                "{} · ~{:.0} min · Progreso {:.0}% ({}/{}) · {} estrellas",
                course.level,
                logic::course_duration_min(course, &self.lessons),
                prog.percent,
                prog.completed,
                prog.total,
                prog.stars
            ))
            .color(accent()),
        );
        ui.add_space(12.0);
        let mut start: Option<(Lesson, PlayMode)> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, id) in course.lesson_ids.iter().enumerate() {
                let Some(lesson) = self.lessons.iter().find(|l| l.id == *id) else { continue };
                let done = self.profile.completed_lessons.iter().any(|c| c == id)
                    || self.profile.stars.get(*id).copied().unwrap_or(0) > 0;
                let is_next = prog.next_lesson_id == Some(id);
                egui::Frame::none()
                    .fill(if is_next { PANEL2 } else { PANEL })
                    .rounding(12.0)
                    .inner_margin(14.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(640.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("{}. {} · {}", i + 1, lesson.title, lesson.mode.label()))
                                            .size(18.0)
                                            .strong()
                                            .color(TEXT),
                                    );
                                    ui.label(egui::RichText::new(lesson.genre).color(accent()));
                                    if done {
                                        ui.label(egui::RichText::new("Completada").color(GREEN).strong());
                                    } else if is_next {
                                        ui.label(egui::RichText::new("Siguiente recomendada").color(ORANGE).strong());
                                    } else {
                                        ui.label(egui::RichText::new("Disponible").color(MUTED));
                                    }
                                });
                                ui.label(egui::RichText::new(lesson.desc).color(MUTED));
                            });
                            ui.vertical(|ui| {
                                let stars = self.profile.stars.get(*id).copied().unwrap_or(0);
                                ui.label(egui::RichText::new(stars_text(stars)).size(20.0).color(ORANGE));
                                ui.horizontal(|ui| {
                                    if ui.button("Práctica").clicked() {
                                        start = Some((lesson.clone(), PlayMode::Practica));
                                    }
                                    if big_button(ui, "Tocar", accent()).clicked() {
                                        start = Some((lesson.clone(), PlayMode::Tocar));
                                    }
                                });
                            });
                        });
                    });
                ui.add_space(8.0);
            }
        });
        if let Some((lesson, play_mode)) = start {
            self.start_lesson(lesson, false, play_mode, self.selected_step, None);
        }
    }

    fn calendar_screen(&mut self, ui: &mut egui::Ui) {
        let today = profile::today();
        let (year, month, today_dom) = logic::civil_from_days(today);
        let goal = self.profile.settings.daily_goal_min;
        let month_names = ["enero","febrero","marzo","abril","mayo","junio","julio","agosto","septiembre","octubre","noviembre","diciembre"];
        ui.add_space(10.0);
        ui.label(egui::RichText::new(format!("Progreso · {} {}", month_names[(month - 1) as usize], year)).size(28.0).strong().color(TEXT));
        ui.label(
            egui::RichText::new(format!(
                "Objetivo diario {goal:.0} min · Hoy {:.0} min · Racha {} día(s) · Semana {}/3 días{}",
                logic::minutes_on(&self.profile.practice_secs, today),
                logic::streak_from(&self.profile.practice_secs, today),
                logic::week_goal_days(&self.profile.practice_secs, today, goal),
                if logic::weekly_goal_met(&self.profile.practice_secs, today, goal) { " (objetivo semanal cumplido)" } else { "" }
            ))
            .color(MUTED),
        );
        ui.add_space(12.0);
        let first_day = logic::days_from_civil(year, month, 1);
        let first_weekday = (first_day + 3).rem_euclid(7) as u32; // 0=lunes
        let dim = logic::days_in_month(year, month);
        egui::Grid::new("calendario").num_columns(7).spacing([8.0, 8.0]).show(ui, |ui| {
            for d in ["L", "M", "X", "J", "V", "S", "D"] {
                ui.label(egui::RichText::new(d).strong().color(MUTED));
            }
            ui.end_row();
            for _ in 0..first_weekday {
                ui.label("");
            }
            let mut col = first_weekday;
            for dom in 1..=dim {
                let day = first_day + dom as i64 - 1;
                let mins = logic::minutes_on(&self.profile.practice_secs, day);
                let met = mins >= goal;
                let is_today = dom == today_dom;
                egui::Frame::none()
                    .fill(if met { Color32::from_rgb(24, 62, 48) } else { PANEL })
                    .rounding(10.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.set_width(118.0);
                        ui.label(
                            egui::RichText::new(format!("{}{}", dom, if is_today { " · hoy" } else { "" }))
                                .strong()
                                .color(if is_today { accent() } else { TEXT }),
                        );
                        ui.label(
                            egui::RichText::new(if mins > 0.0 {
                                format!("{mins:.0} min{}", if met { " · cumplido" } else { "" })
                            } else {
                                "—".into()
                            })
                            .color(if met { GREEN } else { MUTED }),
                        );
                    });
                col += 1;
                if col % 7 == 0 {
                    ui.end_row();
                }
            }
        });
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new(format!(
                "Total acumulado: {:.0} min en {} días activos. Solo cuenta el tiempo tocando o practicando, no los menús.",
                self.profile.total_practice_min(),
                self.profile.active_days()
            ))
            .color(MUTED),
        );
    }

    fn achievements_screen(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.label(egui::RichText::new("Trofeos y rango Estrella Ritmia").size(28.0).strong().color(TEXT));
        ui.label(egui::RichText::new(format!("{}/{} trofeos desbloqueados · Rango: {} ({} pts de constancia)", self.profile.achievements.len(), ACHIEVEMENTS.len(), logic::RANKS[logic::rank_index(logic::consistency_points(self.profile.total_practice_min(), self.profile.lessons_completed, self.profile.active_days()))].name, logic::consistency_points(self.profile.total_practice_min(), self.profile.lessons_completed, self.profile.active_days()))).color(MUTED));
        ui.add_space(12.0);
        egui::Grid::new("logros").num_columns(2).spacing([14.0, 14.0]).show(ui, |ui| {
            for (i, a) in ACHIEVEMENTS.iter().enumerate() {
                let got = self.profile.achievements.iter().any(|x| x == a.id);
                egui::Frame::none().fill(if got { PANEL2 } else { PANEL }).rounding(12.0).inner_margin(16.0).show(ui, |ui| {
                    ui.set_width(430.0);
                    ui.label(
                        egui::RichText::new(format!("{} {}", if got { "★" } else { "☆" }, a.title))
                            .size(19.0)
                            .strong()
                            .color(if got { ORANGE } else { MUTED }),
                    );
                    ui.label(egui::RichText::new(a.desc).color(MUTED));
                    ui.label(egui::RichText::new(if got { "Desbloqueado" } else { "Bloqueado" }).color(if got { GREEN } else { MUTED }));
                });
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    }

    fn settings_screen(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.label(egui::RichText::new("Ajustes").size(28.0).strong().color(TEXT));
        if let Some(msg) = &self.status_msg {
            ui.label(egui::RichText::new(msg).color(accent()));
        }
        ui.add_space(10.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            // --- MIDI ---
            egui::Frame::none().fill(PANEL).rounding(12.0).inner_margin(16.0).show(ui, |ui| {
                ui.label(egui::RichText::new("Dispositivo MIDI").size(19.0).strong().color(TEXT));
                ui.label(egui::RichText::new(&self.midi.status).color(MUTED));
                ui.horizontal(|ui| {
                    let current = self.midi.connected.clone().unwrap_or_else(|| "Ninguno".into());
                    let mut chosen: Option<String> = None;
                    egui::ComboBox::from_id_salt("midi-port")
                        .selected_text(current)
                        .width(340.0)
                        .show_ui(ui, |ui| {
                            for port in &self.midi.ports {
                                if ui.selectable_label(self.midi.connected.as_deref() == Some(port.as_str()), port).clicked() {
                                    chosen = Some(port.clone());
                                }
                            }
                            if self.midi.ports.is_empty() {
                                ui.label("No se detecta ningún dispositivo");
                            }
                        });
                    if ui.button("Refrescar dispositivos").clicked() {
                        self.midi.refresh();
                        if self.midi.connected.is_none() {
                            self.midi.auto_connect(self.profile.settings.midi_port.as_deref());
                        }
                    }
                    if let Some(port) = chosen {
                        match self.midi.connect(&port) {
                            Ok(()) => {
                                self.profile.settings.midi_port = Some(port);
                                self.save_profile();
                            }
                            Err(e) => self.status_msg = Some(format!("MIDI: {e}")),
                        }
                    }
                });
                ui.label(egui::RichText::new("Keys usa la nota MIDI directa. Para Pads, asigna cada pad abajo (learn).").color(MUTED));
            });
            ui.add_space(12.0);
            // --- Audio y calibración ---
            egui::Frame::none().fill(PANEL).rounding(12.0).inner_margin(16.0).show(ui, |ui| {
                ui.label(egui::RichText::new("Audio y calibración").size(19.0).strong().color(TEXT));
                ui.label(egui::RichText::new(&self.audio.status).color(MUTED));
                let mut changed = false;
                ui.horizontal(|ui| {
                    ui.label("Volumen");
                    if ui.add(egui::Slider::new(&mut self.profile.settings.volume, 0.0..=1.0).show_value(false)).changed() {
                        self.audio.set_volume(self.profile.settings.volume);
                        changed = true;
                    }
                    if ui.checkbox(&mut self.profile.settings.muted, "Silencio").changed() {
                        self.audio.set_muted(self.profile.settings.muted);
                        changed = true;
                    }
                    if ui.button("Probar sonido").clicked() {
                        self.audio.piano(60, 110);
                        self.audio.drum(12, 120);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Metrónomo");
                    if ui.checkbox(&mut self.profile.settings.metronome, "Activado (audible y visual)").changed() {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Offset de calibración");
                    if ui
                        .add(egui::Slider::new(&mut self.profile.settings.offset_ms, -200.0..=200.0).suffix(" ms"))
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.label(
                    egui::RichText::new("Si todo te sale «tarde» por latencia, sube el offset; si sale «adelantado», bájalo.")
                        .color(MUTED),
                );
                if changed {
                    self.save_profile();
                }
            });
            ui.add_space(12.0);
            // --- Learn de pads ---
            egui::Frame::none().fill(PANEL).rounding(12.0).inner_margin(16.0).show(ui, |ui| {
                ui.label(egui::RichText::new("Asignar pads MIDI (learn)").size(19.0).strong().color(TEXT));
                ui.label(
                    egui::RichText::new("Pulsa «Asignar» en un pad y luego golpea el pad físico de tu controlador. Se guarda en tu perfil.")
                        .color(MUTED),
                );
                if let Some(pad) = self.learn_pad {
                    ui.label(
                        egui::RichText::new(format!("Esperando golpe para el pad {} ({})…", pad + 1, lessons::pad_sound_name(pad)))
                            .color(ORANGE)
                            .strong(),
                    );
                    if ui.button("Cancelar asignación").clicked() {
                        self.learn_pad = None;
                    }
                }
                ui.add_space(8.0);
                egui::Grid::new("pad-learn").num_columns(4).spacing([10.0, 10.0]).show(ui, |ui| {
                    for pad in 0..16u8 {
                        egui::Frame::none().fill(PANEL2).rounding(10.0).inner_margin(10.0).show(ui, |ui| {
                          ui.vertical(|ui| {
                            ui.set_width(245.0);
                            ui.label(
                                egui::RichText::new(format!("Pad {} · {}", pad + 1, lessons::pad_sound_name(pad)))
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.label(
                                egui::RichText::new(match self.profile.pad_map[pad as usize] {
                                    Some(n) => format!("MIDI {n} ({})", lessons::note_name(n)),
                                    None => "Sin asignar".into(),
                                })
                                .color(MUTED),
                            );
                            ui.horizontal(|ui| {
                                if ui.button("Asignar").clicked() {
                                    self.learn_pad = Some(pad);
                                }
                                if ui.button("Probar").clicked() {
                                    self.audio.drum(pad, 115);
                                }
                            });
                          });
                        });
                        if pad % 4 == 3 {
                            ui.end_row();
                        }
                    }
                });
                if ui.button("Restablecer mapeo (notas 36–51)").clicked() {
                    for (i, p) in self.profile.pad_map.iter_mut().enumerate() {
                        *p = Some(36 + i as u8);
                    }
                    self.save_profile();
                }
            });
            ui.add_space(12.0);
            // --- Objetivo diario, tema y metrónomo ---
            egui::Frame::none().fill(PANEL).rounding(12.0).inner_margin(16.0).show(ui, |ui| {
                ui.label(egui::RichText::new("Objetivo diario y recompensas").size(19.0).strong().color(TEXT));
                let mut changed = false;
                ui.horizontal(|ui| {
                    ui.label("Objetivo diario de práctica");
                    if ui.add(egui::Slider::new(&mut self.profile.settings.daily_goal_min, 1.0..=60.0).suffix(" min")).changed() {
                        changed = true;
                    }
                });
                ui.label(egui::RichText::new("La semana se cumple si alcanzas el objetivo diario en 3 días.").color(MUTED));
                let points = logic::consistency_points(
                    self.profile.total_practice_min(),
                    self.profile.lessons_completed,
                    self.profile.active_days(),
                );
                let rank = logic::rank_index(points);
                ui.label(
                    egui::RichText::new(format!("Rango: {} · {points} pts de constancia", logic::RANKS[rank].name))
                        .color(ORANGE)
                        .strong(),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label("Tema de color:");
                    for (i, (name, rank_needed, color)) in THEMES.iter().enumerate() {
                        let unlocked = rank >= *rank_needed;
                        let label = if unlocked {
                            name.to_string()
                        } else {
                            format!("{name} (rango {})", logic::RANKS[*rank_needed].name)
                        };
                        let btn = egui::Button::new(egui::RichText::new(label).color(Color32::from_rgb(10, 14, 16))).fill(*color);
                        if ui.add_enabled(unlocked, btn).clicked() {
                            self.profile.theme = i as u8;
                            set_theme(i as u8);
                            changed = true;
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Sonido de metrónomo:");
                    let sounds = [("Click", 0usize), ("Madera", 2), ("Beep", 0), ("Shaker", 4)];
                    for (i, (name, rank_needed)) in sounds.iter().enumerate() {
                        let unlocked = rank >= *rank_needed;
                        let label = if unlocked { name.to_string() } else { format!("{name} (rango {})", logic::RANKS[*rank_needed].name) };
                        if ui.add_enabled(unlocked, egui::Button::new(label)).clicked() {
                            self.profile.settings.metronome_sound = i as u8;
                            self.audio.click_kind(true, i as u8);
                            changed = true;
                        }
                    }
                    if self.profile.settings.metronome_sound == 0 {
                        ui.label(egui::RichText::new("actual: Click").color(MUTED));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Subdivisión del metrónomo:");
                    for (value, name) in [(1u8, "Negras"), (2, "Corcheas"), (3, "Tresillos"), (4, "Semicorcheas")] {
                        if nav_button(ui, name, self.profile.settings.metronome_subdiv == value).clicked() {
                            self.profile.settings.metronome_subdiv = value;
                            changed = true;
                        }
                    }
                });
                if changed {
                    self.save_profile();
                }
            });
            ui.add_space(12.0);
            // --- Actualizaciones ---
            egui::Frame::none().fill(PANEL).rounding(12.0).inner_margin(16.0).show(ui, |ui| {
                ui.label(egui::RichText::new("Actualizaciones").size(19.0).strong().color(TEXT));
                ui.label(egui::RichText::new(format!("Versión instalada: {}", update::CURRENT_VERSION)).color(MUTED));
                match &self.update_state {
                    UpdateState::Idle => {
                        ui.label("Se comprueba sola al abrir Ritmia.");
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
                    UpdateState::Error(e) => {
                        ui.label(egui::RichText::new(format!("Error: {e}")).color(RED));
                    }
                }
                ui.horizontal(|ui| {
                    if ui.button("Buscar actualizaciones").clicked() {
                        self.update_rx = Some(update::spawn_check());
                        self.update_state = UpdateState::Checking;
                    }
                    if let UpdateState::Available(rel) = &self.update_state {
                        let rel = rel.clone();
                        if big_button(ui, "Actualizar ahora", ORANGE).clicked() {
                            self.update_rx = Some(update::spawn_install(rel));
                            self.update_state = UpdateState::Working("Preparando descarga…".into());
                        }
                    }
                });
                ui.label(
                    egui::RichText::new("La descarga se verifica con SHA-256 antes de instalar; si algo falla, tu instalación queda intacta. Tu progreso se guarda fuera de la app y sobrevive a la actualización.")
                        .color(MUTED),
                );
            });
        });
    }
}

// ---------- juego ----------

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

fn judgement_color(j: Judgement) -> Color32 {
    match j {
        Judgement::Perfect => GREEN,
        Judgement::Early => ORANGE,
        Judgement::Late => PURPLE,
        Judgement::Miss => RED,
    }
}

impl RitmiaApp {
    fn game_keyboard(&mut self, ctx: &egui::Context) {
        let Some(mode) = self.game.as_ref().map(|g| g.lesson.mode) else { return };
        let mut inputs: Vec<(u8, bool)> = Vec::new(); // (target, pressed)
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
        // Controles globales de la partida.
        let (esc, pause_key, restart_key) = ctx.input(|i| {
            (i.key_pressed(Key::Escape), i.key_pressed(Key::Space) || i.key_pressed(Key::P), i.key_pressed(Key::R))
        });
        if esc {
            let mode = self.game.as_ref().map(|g| g.lesson.mode).unwrap_or(Mode::Keys);
            self.game = None;
            self.screen = Screen::Lessons(mode);
        } else if pause_key {
            if let Some(g) = &mut self.game {
                if g.phase == Phase::Paused {
                    g.resume();
                } else {
                    g.pause();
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
        self.game_keyboard(ctx);
        if self.game.is_none() {
            return;
        }
        // Cabecera y controles.
        let mut action: Option<&str> = None;
        let mut new_bpm: Option<f32> = None;
        let mut metro_toggle: Option<bool> = None;
        let mut subdiv_change: Option<u8> = None;
        let metro_on = self.profile.settings.metronome;
        let metro_subdiv = self.profile.settings.metronome_subdiv;
        {
            let g = self.game.as_ref().unwrap();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("{} · {} · {}", g.lesson.mode.label(), g.display_title, g.play_mode.label())).size(22.0).strong().color(TEXT));
                if g.lesson.drill {
                    ui.label(egui::RichText::new("DRILL").color(ORANGE).strong());
                }
                ui.label(egui::RichText::new(format!("{} BPM", (g.lesson.bpm * g.tempo_pct / 100.0) as i32)).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} pts · Combo x{} · {:.0}%",
                            g.score,
                            g.combo,
                            g.precision()
                        ))
                        .size(17.0)
                        .strong()
                        .color(accent()),
                    );
                });
            });
            ui.horizontal_wrapped(|ui| {
                match g.phase {
                    Phase::Paused => {
                        if ui.button("▶ Reanudar (Espacio)").clicked() {
                            action = Some("resume");
                        }
                    }
                    Phase::PreviewDone => {
                        if big_button(ui, "Jugar ahora", accent()).clicked() {
                            action = Some("play");
                        }
                        if ui.button("Repetir vista previa").clicked() {
                            action = Some("preview");
                        }
                    }
                    _ => {
                        if ui.button("⏸ Pausa (Espacio)").clicked() {
                            action = Some("pause");
                        }
                    }
                }
                if ui.button("↻ Reiniciar (R)").clicked() {
                    action = Some("restart");
                }
                if g.phase == Phase::Playing || g.phase == Phase::Paused {
                    if ui.button("Vista previa").clicked() {
                        action = Some("preview");
                    }
                }
                if g.play_mode == PlayMode::Tocar {
                    ui.label(egui::RichText::new(format!("Tempo objetivo {:.0} BPM", g.lesson.bpm)).color(MUTED));
                }
                let mut loop_on = g.loop_on;
                if ui.checkbox(&mut loop_on, "Repetir lección (bucle)").changed() {
                    action = Some(if loop_on { "loop-on" } else { "loop-off" });
                }
                let mut metro = metro_on;
                if ui.checkbox(&mut metro, "Metrónomo").changed() {
                    metro_toggle = Some(metro);
                }
                ui.label("Subdivisión:");
                for (value, name) in [(1u8, "Negras"), (2, "Corcheas"), (3, "Tresillos"), (4, "Semicorcheas")] {
                    if nav_button(ui, name, metro_subdiv == value).clicked() {
                        subdiv_change = Some(value);
                    }
                }
                if g.phase == Phase::Playing || g.phase == Phase::Paused {
                    if ui.button("Terminar y ver resultados").clicked() {
                        action = Some("finish");
                    }
                }
                if ui.button("Salir (Esc)").clicked() {
                    action = Some("exit");
                }
            });
            if g.play_mode == PlayMode::Practica {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Práctica:").strong().color(accent()));
                    ui.label("BPM");
                    let mut bpm = g.current_bpm();
                    if ui.add(egui::Slider::new(&mut bpm, 40.0..=200.0).suffix(" BPM")).changed() {
                        new_bpm = Some(bpm);
                    }
                    let mut auto = g.auto_bpm.enabled;
                    if ui.checkbox(&mut auto, "Auto BPM (+10 con buena precisión)").changed() {
                        action = Some(if auto { "auto-on" } else { "auto-off" });
                    }
                    ui.label(
                        egui::RichText::new(format!(
                            "Auto BPM: {:.0} / objetivo {:.0} BPM{}",
                            g.auto_bpm.current,
                            g.auto_bpm.target,
                            if g.auto_bpm.reached_target() { " (objetivo)" } else { "" }
                        ))
                        .color(if g.auto_bpm.enabled { ORANGE } else { MUTED }),
                    );
                    let mut wait = g.wait_mode;
                    if ui.checkbox(&mut wait, "Wait Mode (espera tu nota)").changed() {
                        action = Some(if wait { "wait-on" } else { "wait-off" });
                    }
                    let mut set_loop = g.loop_range.is_some();
                    if ui.checkbox(&mut set_loop, "Set Loop por compases").changed() {
                        action = Some(if set_loop { "setloop-on" } else { "setloop-off" });
                    }
                    if let Some(lr) = g.loop_range {
                        ui.label(format!("Compases {}–{} de {}", lr.start_bar + 1, lr.end_bar, g.total_bars()));
                        if ui.button("− inicio").clicked() {
                            action = Some("loop-start-down");
                        }
                        if ui.button("+ inicio").clicked() {
                            action = Some("loop-start-up");
                        }
                        if ui.button("− fin").clicked() {
                            action = Some("loop-end-down");
                        }
                        if ui.button("+ fin").clicked() {
                            action = Some("loop-end-up");
                        }
                    }
                });
            }
            // Metrónomo visual + estado.
            ui.horizontal(|ui| {
                let beats = g.beats_now();
                let current = beats.floor() as i32;
                for i in 0..4 {
                    let active = current.rem_euclid(4) == i && g.phase != Phase::Paused;
                    let color = if active {
                        if i == 0 { ORANGE } else { accent() }
                    } else {
                        PANEL2
                    };
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 7.0, color);
                }
                let state = match g.phase {
                    Phase::Preview => "Vista previa: escucha y mira, sin puntuar",
                    Phase::PreviewDone => "Vista previa terminada",
                    Phase::Paused => "En pausa",
                    Phase::Playing if beats < 0.0 => "Prepárate…",
                    Phase::Playing => "¡Toca cuando llegue a la línea!",
                };
                ui.label(egui::RichText::new(state).color(MUTED));
                if let Some((text, color, at)) = &g.feedback {
                    if at.elapsed() < Duration::from_millis(1100) {
                        ui.label(egui::RichText::new(text).strong().color(*color));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "Verdes {} · Naranjas {} · Moradas {} · Fallos {}",
                            g.perfect,
                            g.early,
                            g.late,
                            g.miss + g.wrong
                        ))
                        .color(MUTED),
                    );
                });
            });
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
                self.screen = Screen::Lessons(mode);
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
        // Lienzo de juego.
        let mode = self.game.as_ref().unwrap().lesson.mode;
        match mode {
            Mode::Keys => self.keys_canvas(ui),
            Mode::Pads => self.pads_canvas(ui),
        }
        // Cuenta atrás grande.
        if let Some(g) = &self.game {
            let beats = g.beats_now();
            if g.phase == Phase::Playing && beats < 0.0 {
                let n = (-beats).ceil() as i32;
                let rect = ui.max_rect();
                ui.painter().text(
                    Pos2::new(rect.center().x, rect.center().y - 60.0),
                    Align2::CENTER_CENTER,
                    n.to_string(),
                    FontId::proportional(110.0),
                    accent(),
                );
            }
            if g.phase == Phase::Paused {
                let rect = ui.max_rect();
                ui.painter().text(
                    Pos2::new(rect.center().x, rect.center().y - 60.0),
                    Align2::CENTER_CENTER,
                    "PAUSA",
                    FontId::proportional(64.0),
                    TEXT,
                );
            }
        }
        ui.label(
            egui::RichText::new(match mode {
                Mode::Keys => format!(
                    "Teclado: fila A–K desde {} (Z/X cambia de octava) · Ratón: clic en el piano · MIDI: nota directa",
                    lessons::note_name(self.octave_base)
                ),
                Mode::Pads => "Teclado: 1234 / QWER / ASDF / ZXCV según la rejilla · Ratón: clic en un pad · MIDI: mapeo de Ajustes".into(),
            })
            .color(MUTED),
        );
    }

    fn keys_canvas(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let height = 545.0;
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 12.0, PANEL);
        let fall_h = 355.0;
        let hit_y = rect.top() + fall_h;
        let piano_rect = Rect::from_min_max(Pos2::new(rect.left() + 8.0, hit_y), Pos2::new(rect.right() - 8.0, rect.bottom() - 8.0));

        // Geometría del piano C3..C5 (15 teclas blancas).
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

        let Some(g) = &self.game else { return };
        let beats = g.beats_now();
        // Guías verticales de teclas blancas + línea de golpeo.
        for (i, _) in whites.iter().enumerate() {
            let x = piano_rect.left() + i as f32 * white_w;
            painter.line_segment(
                [Pos2::new(x, rect.top() + 8.0), Pos2::new(x, hit_y)],
                Stroke::new(1.0_f32, PANEL2),
            );
        }
        painter.line_segment(
            [Pos2::new(rect.left() + 8.0, hit_y), Pos2::new(rect.right() - 8.0, hit_y)],
            Stroke::new(3.0_f32, accent()),
        );
        // Notas cayendo (ventana de 4 pulsos).
        for (i, e) in g.lesson.events.iter().enumerate() {
            let dt = e.beat - beats;
            if !(-0.6..=4.0).contains(&dt) {
                continue;
            }
            let (x, w) = key_x(e.target);
            let y = hit_y - (dt / 4.0) * (fall_h - 16.0);
            let note_rect = Rect::from_min_size(Pos2::new(x + 2.0, y - 26.0), Vec2::new(w - 4.0, 26.0));
            let color = match g.states[i] {
                EventState::Pending => {
                    if lessons::is_black(e.target) {
                        ORANGE
                    } else {
                        accent()
                    }
                }
                EventState::Hit(j) => judgement_color(j),
                EventState::Missed => Color32::from_rgb(90, 60, 60),
                EventState::Previewed => GREEN,
            };
            painter.rect_filled(note_rect, 6.0, color);
            painter.text(
                note_rect.center(),
                Align2::CENTER_CENTER,
                lessons::note_name(e.target),
                FontId::proportional(12.0),
                Color32::from_rgb(10, 14, 16),
            );
        }
        // Piano: blancas, luego negras.
        let flash = g.flash;
        for &note in &whites {
            let (x, w) = key_x(note);
            let kr = Rect::from_min_size(Pos2::new(x + 1.0, piano_rect.top()), Vec2::new(w - 2.0, piano_rect.height()));
            let mut color = Color32::from_rgb(232, 230, 223);
            if self.held_notes.contains(&note) {
                color = accent();
            }
            if let Some((t, j, at)) = flash {
                if t == note && at.elapsed() < Duration::from_millis(350) {
                    color = judgement_color(j);
                }
            }
            painter.rect_filled(kr, 4.0, color);
            painter.text(
                Pos2::new(kr.center().x, kr.bottom() - 26.0),
                Align2::CENTER_CENTER,
                lessons::note_name(note),
                FontId::proportional(12.0),
                Color32::from_rgb(60, 64, 72),
            );
            if let Some((_, _, label)) = KEY_ROW.iter().find(|(_, semis, _)| self.octave_base as i32 + semis == note as i32) {
                painter.text(
                    Pos2::new(kr.center().x, kr.bottom() - 10.0),
                    Align2::CENTER_CENTER,
                    *label,
                    FontId::proportional(11.0),
                    Color32::from_rgb(120, 126, 136),
                );
            }
        }
        for note in lessons::KEYS_LOW..=72u8 {
            if !lessons::is_black(note) {
                continue;
            }
            let (x, w) = key_x(note);
            let kr = Rect::from_min_size(Pos2::new(x, piano_rect.top()), Vec2::new(w, piano_rect.height() * 0.62));
            let mut color = Color32::from_rgb(28, 30, 36);
            if self.held_notes.contains(&note) {
                color = accent();
            }
            if let Some((t, j, at)) = flash {
                if t == note && at.elapsed() < Duration::from_millis(350) {
                    color = judgement_color(j);
                }
            }
            painter.rect_filled(kr, 4.0, color);
            if let Some((_, _, label)) = KEY_ROW.iter().find(|(_, semis, _)| self.octave_base as i32 + semis == note as i32) {
                painter.text(
                    Pos2::new(kr.center().x, kr.bottom() - 10.0),
                    Align2::CENTER_CENTER,
                    *label,
                    FontId::proportional(11.0),
                    MUTED,
                );
            }
        }
        // Ratón sobre el piano.
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                if piano_rect.contains(pos) {
                    // Negras primero.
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
            }
        }
    }

    fn pads_canvas(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let height = 545.0;
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 12.0, PANEL);
        let fall_h = 300.0;
        let hit_y = rect.top() + fall_h;
        let lane_w = (rect.width() - 16.0) / 16.0;
        let lane_x = |pad: u8| rect.left() + 8.0 + pad as f32 * lane_w;
        let sound_colors = [accent(), ORANGE, Color32::from_rgb(96, 165, 250), PURPLE];

        let Some(g) = &self.game else { return };
        let beats = g.beats_now();
        // Carriles por pad con etiqueta.
        for pad in 0..16u8 {
            let x = lane_x(pad);
            painter.line_segment(
                [Pos2::new(x, rect.top() + 30.0), Pos2::new(x, hit_y)],
                Stroke::new(1.0_f32, PANEL2),
            );
            painter.text(
                Pos2::new(x + lane_w / 2.0, rect.top() + 16.0),
                Align2::CENTER_CENTER,
                format!("{}\n{}", pad + 1, &lessons::pad_sound_name(pad)[..1]),
                FontId::proportional(11.0),
                sound_colors[lessons::pad_sound(pad) as usize],
            );
        }
        painter.line_segment(
            [Pos2::new(rect.left() + 8.0, hit_y), Pos2::new(rect.right() - 8.0, hit_y)],
            Stroke::new(3.0_f32, accent()),
        );
        // Golpes cayendo hacia su carril (ventana de 4 pulsos).
        for (i, e) in g.lesson.events.iter().enumerate() {
            let dt = e.beat - beats;
            if !(-0.6..=4.0).contains(&dt) {
                continue;
            }
            let x = lane_x(e.target);
            let y = hit_y - (dt / 4.0) * (fall_h - 46.0);
            let block = Rect::from_min_size(Pos2::new(x + 3.0, y - 24.0), Vec2::new(lane_w - 6.0, 24.0));
            let color = match g.states[i] {
                EventState::Pending => sound_colors[lessons::pad_sound(e.target) as usize],
                EventState::Hit(j) => judgement_color(j),
                EventState::Missed => Color32::from_rgb(90, 60, 60),
                EventState::Previewed => GREEN,
            };
            painter.rect_filled(block, 6.0, color);
            painter.text(
                block.center(),
                Align2::CENTER_CENTER,
                format!("{}", e.target + 1),
                FontId::proportional(12.0),
                Color32::from_rgb(10, 14, 16),
            );
        }
        // Rejilla 4×4 clicable bajo la línea.
        let grid_top = hit_y + 14.0;
        let pad_w = ((rect.width() - 120.0).min(680.0) - 30.0) / 4.0;
        let pad_h = 48.0;
        let grid_w = pad_w * 4.0 + 30.0;
        let grid_left = rect.center().x - grid_w / 2.0;
        let flash = g.flash;
        let mut pad_rects: Vec<(u8, Rect)> = Vec::new();
        for pad in 0..16u8 {
            let (col, row) = ((pad % 4) as f32, (pad / 4) as f32);
            let pr = Rect::from_min_size(
                Pos2::new(grid_left + col * (pad_w + 10.0), grid_top + row * (pad_h + 6.0)),
                Vec2::new(pad_w, pad_h),
            );
            pad_rects.push((pad, pr));
            let mut color = PANEL2;
            if self.held_pads.contains(&pad) {
                color = sound_colors[lessons::pad_sound(pad) as usize];
            }
            if let Some((t, j, at)) = flash {
                if t == pad && at.elapsed() < Duration::from_millis(350) {
                    color = judgement_color(j);
                }
            }
            painter.rect_filled(pr, 10.0, color);
            painter.rect_stroke(pr, 10.0, Stroke::new(2.0_f32, sound_colors[lessons::pad_sound(pad) as usize]));
            painter.text(
                Pos2::new(pr.center().x, pr.center().y - 8.0),
                Align2::CENTER_CENTER,
                format!("{} · {}", pad + 1, lessons::pad_sound_name(pad)),
                FontId::proportional(13.0),
                TEXT,
            );
            painter.text(
                Pos2::new(pr.center().x, pr.center().y + 10.0),
                Align2::CENTER_CENTER,
                PAD_KEYS[pad as usize].1,
                FontId::proportional(12.0),
                MUTED,
            );
        }
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                for (pad, pr) in pad_rects {
                    if pr.contains(pos) {
                        self.handle_input(Mode::Pads, pad, 112, Instant::now());
                        self.release_input(Mode::Pads, pad);
                        break;
                    }
                }
            }
        }
    }
}

impl eframe::App for RitmiaApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_midi();
        self.poll_update(ctx);
        // Tiempo de práctica: solo tocando/practicando, no menús.
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(1.0);
        self.last_tick = now;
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
        egui::TopBottomPanel::top("top").frame(egui::Frame::none().fill(BG).inner_margin(12.0)).show(ctx, |ui| {
            self.top_bar(ui);
        });
        egui::CentralPanel::default().frame(egui::Frame::none().fill(BG).inner_margin(16.0)).show(ctx, |ui| {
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
        });
    }
}
