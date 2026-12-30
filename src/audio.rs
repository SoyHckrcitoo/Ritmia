//! Audio sintetizado propio con cpal.
//!
//! Piano: parciales con inarmonicidad de cuerda, brillo y ataque según la
//! velocidad, caída en dos etapas (golpe inicial + cola) y transitorio de
//! martillo. Batería: kick con caída de tono por fase acumulada y click,
//! snare con ruido pasa-banda + cuerpo, hat metálico pasa-altos y clap con
//! ráfagas pasa-banda y cola. Metrónomo/cuenta atrás con tonos suaves.
//! Mezcla estéreo (pan por nota/pad), volumen por capas y limitador suave
//! (sin clipping duro). Si cpal falla, la app sigue sin sonido y lo indica
//! en Ajustes.
//!
//! API pública (la que usa app.rs, sin cambios): `AudioEngine::new`,
//! `status`, `set_volume`, `set_muted`, `piano`, `drum`, `click`,
//! `click_kind`. Añadidos opcionales, sin tocar app.rs:
//! `set_layer_volumes(piano, drums, metronome)` y `countdown(final_beat)`
//! (también `click_kind(_, 4)`). Canción de acompañamiento propia por
//! lección: `backing_pattern_lesson(lesson_id, genre, pads, bar, step)`
//! (sustituye a `backing_pattern` al cablearla; ver su documentación).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

const MAX_VOICES: usize = 64;
const PARTIALS: usize = 7;
const TAU: f32 = std::f32::consts::TAU;

/// Limitador suave: casi lineal en pequeño, nunca pasa de ±1.
fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    // Limitador algebraico: pendiente 1 en el origen (no aplasta el nivel
    // normal) y asíntota en ±1, así que nunca recorta de golpe.
    let ax = x.abs();
    x / (1.0 + ax * ax * ax).powf(1.0 / 3.0)
}

/// Ruido blanco xorshift32 en -1..1. `seed` nunca debe ser 0.
fn next_noise(seed: &mut u32) -> f32 {
    let mut x = *seed | 1;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *seed = x;
    (x as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// Filtro de un polo pasa-bajos: y += a*(x-y).
fn lowpass(state: &mut f32, x: f32, coeff: f32) -> f32 {
    *state += coeff * (x - *state);
    *state
}

fn coeff_for(cutoff_hz: f32, sr: f32) -> f32 {
    let c = 1.0 - (-TAU * cutoff_hz / sr.max(1.0)).exp();
    c.clamp(0.001, 1.0)
}

#[derive(Clone, Copy)]
struct PianoVoice {
    freq: f32,
    t: f32,
    dur: f32,
    vel: f32,
    pan: f32,
    phases: [f32; PARTIALS],
    /// Frecuencia de cada parcial (con inarmonicidad).
    partial_freqs: [f32; PARTIALS],
    partial_amps: [f32; PARTIALS],
    partial_decays: [f32; PARTIALS],
    seed: u32,
    noise_lp: f32,
}

impl PianoVoice {
    fn new(midi: u8, velocity: u8) -> Self {
        let freq = 440.0 * 2f32.powf((midi as f32 - 69.0) / 12.0);
        let vel = (velocity.max(1) as f32 / 127.0).clamp(0.08, 1.0);
        // Inarmonicidad de cuerda: más en graves, como un piano real.
        let b = (0.0004 * (110.0 / freq).powf(1.5)).clamp(0.00005, 0.002);
        // Brillo según velocidad: golpe fuerte = más parciales agudos.
        let brightness = 0.35 + 0.65 * vel;
        let mut partial_freqs = [0.0; PARTIALS];
        let mut partial_amps = [0.0; PARTIALS];
        let mut partial_decays = [0.0; PARTIALS];
        let mut norm = 0.0;
        for i in 0..PARTIALS {
            let n = i as f32 + 1.0;
            partial_freqs[i] = n * freq * (1.0 + b * n * n).sqrt();
            let amp = (1.0 / n.powf(1.15)) * brightness.powf(i as f32 * 0.55);
            partial_amps[i] = amp;
            norm += amp;
            // Los parciales agudos se apagan antes; los graves duran más.
            partial_decays[i] = (1.1 + 0.55 * i as f32) * (freq / 220.0).powf(0.25);
        }
        for a in partial_amps.iter_mut() {
            *a /= norm.max(0.001);
        }
        Self {
            freq,
            t: 0.0,
            // Graves con cola larga, agudos más cortos.
            dur: (3.2 * (110.0 / freq).powf(0.35)).clamp(1.2, 3.5),
            vel,
            // Pan suave según la nota: graves a la izquierda, agudos a la derecha.
            pan: ((midi as f32 - 60.0) / 24.0).clamp(-0.45, 0.45),
            phases: [0.0; PARTIALS],
            partial_freqs,
            partial_amps,
            partial_decays,
            seed: 0x9E37_79B9 ^ (midi as u32).wrapping_mul(0x85EB_CA6B),
            noise_lp: 0.0,
        }
    }

    fn next(&mut self, sr: f32) -> f32 {
        let dt = 1.0 / sr.max(1.0);
        let time = self.t;
        self.t += dt;
        // Ataque de martillo: más rápido cuanto más fuerte el golpe.
        let attack_time = 0.006 - 0.004 * self.vel;
        let attack = (time / attack_time).min(1.0);
        let attack = attack * attack * (3.0 - 2.0 * attack); // smoothstep
        // Caída en dos etapas: golpe inicial rápido + cola sostenida.
        let env = 0.72 * (-2.6 * time * (self.freq / 220.0).powf(0.2)).exp()
            + 0.28 * (-0.85 * time).exp();
        let mut s = 0.0;
        for i in 0..PARTIALS {
            self.phases[i] += TAU * self.partial_freqs[i] * dt;
            if self.phases[i] > TAU {
                // Módulo, no resta: en parciales muy agudos el incremento
                // por muestra supera TAU y la fase crecía sin fin
                // (seno impreciso/ruido en notas extremas).
                self.phases[i] %= TAU;
            }
            // Batido suave de cuerdas dobles en los parciales graves.
            let beat = if i < 3 {
                1.0 + 0.12 * (TAU * (0.6 + 0.35 * i as f32) * time).sin()
            } else {
                1.0
            };
            s += self.partial_amps[i]
                * beat
                * self.phases[i].sin()
                * (-self.partial_decays[i] * time).exp();
        }
        // Transitorio de martillo: ruido filtrado brevísimo.
        if time < 0.03 {
            let noise = next_noise(&mut self.seed);
            let hp = noise - lowpass(&mut self.noise_lp, noise, coeff_for(2500.0, sr));
            s += hp * (-90.0 * time).exp() * 0.10 * self.vel;
        }
        // Curva de velocidad musical (no lineal).
        let gain = 0.25 + 0.75 * self.vel.powf(1.4);
        s * attack * env * gain * 0.85
    }
}

#[derive(Clone, Copy)]
struct DrumVoice {
    kind: u8, // 0 kick, 1 snare, 2 hat, 3 clap
    row: u8,  // 0 fila inferior .. 3 superior (más agudo)
    /// true si es de la música de fondo (capa propia, se puede parar).
    music: bool,
    /// Retardo de programación en segundos (t empieza negativo).
    delay: f32,
    t: f32,
    vel: f32,
    pan: f32,
    seed: u32,
    phase: f32,
    phase2: f32,
    lp1: f32,
    lp2: f32,
}

impl DrumVoice {
    fn dur(&self) -> f32 {
        [0.5, 0.38, 0.16, 0.45][self.kind as usize]
    }

    fn next(&mut self, sr: f32) -> f32 {
        let dt = 1.0 / sr.max(1.0);
        let time = self.t;
        self.t += dt;
        if time < 0.0 {
            return 0.0; // aún no toca (programado con retardo)
        }
        let noise = next_noise(&mut self.seed);
        let pitch = 1.0 + self.row as f32 * 0.16; // fila superior = más agudo
        let s = match self.kind {
            0 => {
                // Kick: seno con caída de tono 165 -> 43 Hz por fase
                // acumulada (sin saltos) + click de ataque + saturación suave.
                let f = (43.0 + 122.0 * (-30.0 * time).exp()) * pitch;
                self.phase += TAU * f * dt;
                let body = self.phase.sin() * (-8.5 * time).exp();
                let click_hp = noise - lowpass(&mut self.lp1, noise, coeff_for(3000.0, sr));
                let click = click_hp * (-140.0 * time).exp() * 0.35;
                (body * 1.15 + click).tanh() * 0.95
            }
            1 => {
                // Snare: ruido pasa-banda (pasa-altos + pasa-bajos en serie)
                // + cuerpo a ~190 Hz con su armónico.
                let hp = noise - lowpass(&mut self.lp1, noise, coeff_for(1400.0, sr));
                let bp = lowpass(&mut self.lp2, hp, coeff_for(7500.0, sr));
                let snap = bp * (-16.0 * time).exp() * 1.5;
                self.phase += TAU * 190.0 * pitch * dt;
                self.phase2 += TAU * 332.0 * pitch * dt;
                let body = (self.phase.sin() * 0.65 + self.phase2.sin() * 0.3)
                    * (-24.0 * time).exp();
                snap + body * 0.7
            }
            2 => {
                // Hat: ruido pasa-altos alto + parciales metálicos
                // inarmónicos; la fila superior suena más abierta/aguda.
                let hp = noise - lowpass(&mut self.lp1, noise, coeff_for(7500.0, sr));
                self.phase += TAU * 8400.0 * pitch * dt;
                self.phase2 += TAU * 11300.0 * pitch * dt;
                let metal = (self.phase.sin() + self.phase2.sin()) * 0.16;
                let decay = 46.0 - self.row as f32 * 6.0;
                (hp * 0.8 + metal) * (-decay * time).exp() * 0.6
            }
            _ => {
                // Clap: tres ráfagas de ruido pasa-banda (~1 kHz) y cola
                // difusa, como palmas en una sala pequeña.
                let hp = noise - lowpass(&mut self.lp1, noise, coeff_for(900.0, sr));
                let bp = lowpass(&mut self.lp2, hp, coeff_for(3200.0, sr));
                let bursts = if time < 0.045 {
                    let pulse = (time * 68.0).fract();
                    0.35 + 0.65 * (-14.0 * pulse).exp()
                } else {
                    (-9.0 * (time - 0.045)).exp()
                };
                bp * bursts * 1.6
            }
        };
        let gain = 0.3 + 0.7 * self.vel.powf(1.3);
        s * gain
    }
}

#[derive(Clone, Copy)]
struct ClickVoice {
    accent: bool,
    kind: u8, // 0 click, 1 madera, 2 beep, 3 shaker, 4 cuenta atrás
    t: f32,
    seed: u32,
    phase: f32,
    lp: f32,
}

impl ClickVoice {
    fn dur(&self) -> f32 {
        if self.kind == 4 {
            0.35
        } else {
            0.14
        }
    }

    fn next(&mut self, sr: f32) -> f32 {
        let dt = 1.0 / sr.max(1.0);
        let time = self.t;
        self.t += dt;
        let a = if self.accent { 1.0 } else { 0.62 };
        // Ataque suavísimo (1 ms) para que ningún click chasquee.
        let attack = (time / 0.001).min(1.0);
        let s = match self.kind {
            1 => {
                // Madera: seno grave corto con armónico, caída natural.
                let f = if self.accent { 880.0 } else { 660.0 };
                self.phase += TAU * f * dt;
                (self.phase.sin() + 0.35 * (2.0 * self.phase).sin())
                    * (-42.0 * time).exp()
                    * 0.38
            }
            2 => {
                // Beep electrónico redondeado (con un toque de armónico).
                let f = if self.accent { 1760.0 } else { 1320.0 };
                self.phase += TAU * f * dt;
                (self.phase.sin() + 0.15 * (2.0 * self.phase).sin())
                    * (-30.0 * time).exp()
                    * 0.24
            }
            3 => {
                // Shaker: ruido pasa-altos corto.
                let noise = next_noise(&mut self.seed);
                let hp = noise - lowpass(&mut self.lp, noise, coeff_for(5000.0, sr));
                hp * (-38.0 * time).exp() * 0.32
            }
            4 => {
                // Cuenta atrás: tono cálido; el último tiempo (accent)
                // suena más agudo y un poco más largo, sin sobresalto.
                let f = if self.accent { 990.0 } else { 660.0 };
                self.phase += TAU * f * dt;
                (self.phase.sin() + 0.25 * (2.0 * self.phase).sin())
                    * (-9.0 * time).exp()
                    * 0.34
            }
            _ => {
                // Click clásico, algo más redondo que un impulso seco.
                let f = if self.accent { 1560.0 } else { 1040.0 };
                self.phase += TAU * f * dt;
                (self.phase.sin() + 0.2 * (2.0 * self.phase).sin())
                    * (-52.0 * time).exp()
                    * 0.34
            }
        };
        s * a * attack
    }
}

/// Bajo sintetizado de la música de fondo: seno + armónico suave.
#[derive(Clone, Copy)]
struct BassVoice {
    freq: f32,
    t: f32,
    dur: f32,
    vel: f32,
    phase: f32,
    lp: f32,
}

impl BassVoice {
    fn next(&mut self, sr: f32) -> f32 {
        let dt = 1.0 / sr.max(1.0);
        let time = self.t;
        self.t += dt;
        if time < 0.0 {
            return 0.0;
        }
        self.phase += TAU * self.freq * dt;
        let raw = self.phase.sin() + 0.35 * (2.0 * self.phase).sin();
        let s = lowpass(&mut self.lp, raw, coeff_for(700.0, sr));
        let attack = (time / 0.008).min(1.0);
        let release = ((self.dur - time) / 0.06).clamp(0.0, 1.0);
        s * attack * release * self.vel * 0.55
    }
}

/// Acorde ambiente (pad) de la música de fondo: tres senos desafinados
/// con ataque y caída lentos, sin tapar el piano del usuario.
#[derive(Clone, Copy)]
struct PadVoice {
    freqs: [f32; 3],
    phases: [f32; 3],
    t: f32,
    dur: f32,
    vel: f32,
}

impl PadVoice {
    fn next(&mut self, sr: f32) -> f32 {
        let dt = 1.0 / sr.max(1.0);
        let time = self.t;
        self.t += dt;
        if time < 0.0 {
            return 0.0;
        }
        let mut s = 0.0;
        for i in 0..3 {
            self.phases[i] += TAU * self.freqs[i] * dt;
            // Desafinación lenta tipo chorus.
            let wobble = 1.0 + 0.06 * (TAU * 0.23 * time + i as f32 * 2.1).sin();
            s += self.phases[i].sin() * wobble;
        }
        let attack = (time / 0.35).min(1.0);
        let release = ((self.dur - time) / 0.45).clamp(0.0, 1.0);
        s / 3.0 * attack * release * self.vel * 0.34
    }
}

/// Melodía suave de la canción de cada lección: seno con armónicos,
/// ataque corto pero redondo y vibrato leve en notas largas. Suena
/// distinta del piano del usuario (sin martillo ni inarmonicidad) y por
/// debajo de él; es capa «Música» (volumen propio, para con
/// `clear_music`).
#[derive(Clone, Copy)]
struct MelodyVoice {
    freq: f32,
    t: f32,
    dur: f32,
    vel: f32,
    phase: f32,
}

impl MelodyVoice {
    fn next(&mut self, sr: f32) -> f32 {
        let dt = 1.0 / sr.max(1.0);
        let time = self.t;
        self.t += dt;
        if time < 0.0 {
            return 0.0;
        }
        // Vibrato que entra poco a poco, solo en notas sostenidas.
        let vib_depth = 0.004 * ((time - 0.18) / 0.4).clamp(0.0, 1.0);
        let freq = self.freq * (1.0 + vib_depth * (TAU * 5.0 * time).sin());
        self.phase += TAU * freq * dt;
        if self.phase > TAU {
            self.phase %= TAU;
        }
        let attack = (time / 0.014).min(1.0);
        let attack = attack * attack * (3.0 - 2.0 * attack);
        // Golpe inicial suave + sustain: la nota se reconoce sin tapar.
        let env = 0.62 + 0.38 * (-3.2 * time).exp();
        let release = ((self.dur - time) / 0.09).clamp(0.0, 1.0);
        let s = self.phase.sin()
            + 0.32 * (2.0 * self.phase).sin()
            + 0.10 * (3.0 * self.phase).sin();
        s * attack * env * release * self.vel * 0.40
    }
}

/// Archivo de audio importado («Mis canciones») sonando como base:
/// muestras mono ya decodificadas, con posición y velocidad (la velocidad
/// sigue al tempo de Práctica; el tono cambia con ella, sin time-stretch).
#[derive(Clone)]
struct SampleVoice {
    data: Arc<Vec<f32>>,
    /// Posición en muestras del archivo.
    pos: f64,
    /// Muestras del archivo por segundo de salida (rate × velocidad).
    rate: f32,
    /// Retardo de arranque en segundos.
    delay: f32,
    gain: f32,
}

impl SampleVoice {
    fn next(&mut self, sr: f32) -> f32 {
        let dt = 1.0 / sr.max(1.0);
        if self.delay > 0.0 {
            self.delay -= dt;
            return 0.0;
        }
        let idx = self.pos.floor();
        if !idx.is_finite() || idx < 0.0 || idx as usize >= self.data.len() {
            self.pos = self.data.len() as f64;
            return 0.0;
        }
        let i = idx as usize;
        let frac = (self.pos - idx) as f32;
        let a = self.data[i];
        let b = self.data.get(i + 1).copied().unwrap_or(a);
        self.pos += self.rate as f64 / sr.max(1.0) as f64;
        (a + (b - a) * frac) * self.gain
    }
}

#[derive(Clone)]
enum Voice {
    Piano(PianoVoice),
    Drum(DrumVoice),
    Click(ClickVoice),
    Bass(BassVoice),
    Pad(PadVoice),
    Melody(MelodyVoice),
    Sample(SampleVoice),
}

/// Capa de mezcla para el volumen por capas: 0 piano, 1 batería, 2 metrónomo.
impl Voice {
    fn alive(&self) -> bool {
        match self {
            Voice::Piano(v) => v.t < v.dur,
            Voice::Drum(v) => v.t < v.dur(),
            Voice::Click(v) => v.t < v.dur(),
            Voice::Bass(v) => v.t < v.dur,
            Voice::Pad(v) => v.t < v.dur,
            Voice::Melody(v) => v.t < v.dur,
            Voice::Sample(v) => v.pos.is_finite() && (v.pos as usize) < v.data.len(),
        }
    }

    fn layer(&self) -> usize {
        match self {
            Voice::Piano(_) => 0,
            Voice::Drum(v) => {
                if v.music {
                    3
                } else {
                    1
                }
            }
            Voice::Click(_) => 2,
            // La base generada y el archivo importado comparten la capa
            // «Música» (volumen/apagar de la UI les afecta a ambos).
            Voice::Bass(_) | Voice::Pad(_) | Voice::Melody(_) | Voice::Sample(_) => 3,
        }
    }

    fn is_music(&self) -> bool {
        matches!(
            self,
            Voice::Bass(_) | Voice::Pad(_) | Voice::Melody(_) | Voice::Sample(_)
        )
            || matches!(self, Voice::Drum(v) if v.music)
    }

    fn pan(&self) -> f32 {
        match self {
            Voice::Piano(v) => v.pan,
            Voice::Drum(v) => v.pan,
            Voice::Melody(_) => 0.15,
            Voice::Click(_) | Voice::Bass(_) | Voice::Pad(_) | Voice::Sample(_) => 0.0,
        }
    }

    fn next(&mut self, sr: f32) -> f32 {
        match self {
            Voice::Piano(v) => v.next(sr),
            Voice::Drum(v) => v.next(sr),
            Voice::Click(v) => v.next(sr),
            Voice::Bass(v) => v.next(sr),
            Voice::Pad(v) => v.next(sr),
            Voice::Melody(v) => v.next(sr),
            Voice::Sample(v) => v.next(sr),
        }
    }
}

/// Ganancias por capa compartidas con el callback de audio.
type LayerGains = [Arc<AtomicU32>; 4];

fn default_layer_gains() -> LayerGains {
    // Piano algo por debajo de la batería para que el groove se oiga;
    // metrónomo presente pero sin tapar lo que tocas.
    [
        Arc::new(AtomicU32::new(0.9f32.to_bits())),
        Arc::new(AtomicU32::new(1.0f32.to_bits())),
        Arc::new(AtomicU32::new(0.8f32.to_bits())),
        // Música de fondo: presente sin tapar tu instrumento.
        Arc::new(AtomicU32::new(0.7f32.to_bits())),
    ]
}

/// Ganancia 0..=1 saneada: un NaN guardado dejaba la salida en silencio
/// (soft_limit(NaN)=0) hasta reiniciar.
fn sane_gain(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Lock de voces sin panic: si un hilo murió con el lock tomado, el
/// callback de audio no debe morir también (silencio para siempre).
fn lock_voices(
    voices: &Arc<Mutex<Vec<Voice>>>,
) -> std::sync::MutexGuard<'_, Vec<Voice>> {
    voices.lock().unwrap_or_else(|e| e.into_inner())
}

/// Añade una voz robando la más antigua si no hay sitio, pero nunca la
/// base importada (Sample) ni la música si hay otra candidata: antes
/// `remove(0)` echaba la base a mitad de canción al llenarse de notas.
fn push_voice(vs: &mut Vec<Voice>, v: Voice) {
    if vs.len() >= MAX_VOICES {
        let victim = vs
            .iter()
            .position(|x| !x.is_music())
            .or_else(|| vs.iter().position(|x| !matches!(x, Voice::Sample(_))))
            .unwrap_or(0);
        vs.remove(victim);
    }
    vs.push(v);
}

pub struct AudioEngine {
    _stream: Option<cpal::Stream>,
    /// Frames del buffer de salida elegido (None = el del sistema).
    pub buffer_frames: Option<u32>,
    pub sample_rate: f32,
    voices: Arc<Mutex<Vec<Voice>>>,
    volume: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    layers: LayerGains,
    pub status: String,
    seed_counter: u32,
}

impl AudioEngine {
    pub fn new(volume: f32, muted: bool) -> Self {
        let voices = Arc::new(Mutex::new(Vec::<Voice>::new()));
        let vol = Arc::new(AtomicU32::new(sane_gain(volume).to_bits()));
        let mute = Arc::new(AtomicBool::new(muted));
        let layers = default_layer_gains();
        match Self::build_stream(voices.clone(), vol.clone(), mute.clone(), layers.clone()) {
            Ok((stream, name, buffer_frames, sample_rate)) => {
                if let Err(e) = stream.play() {
                    crate::profile::log_line(&format!("audio: play() falló: {e}"));
                    return Self {
                        _stream: None,
                        buffer_frames: None,
                        sample_rate: 0.0,
                        voices,
                        volume: vol,
                        muted: mute,
                        layers,
                        status: "Sin sonido: no se pudo arrancar la salida de audio (la app sigue funcionando)".into(),
                        seed_counter: 0x1234_5678,
                    };
                }
                Self {
                    _stream: Some(stream),
                    buffer_frames,
                    sample_rate,
                    voices,
                    volume: vol,
                    muted: mute,
                    layers,
                    status: match buffer_frames {
                        Some(frames) => format!(
                            "Audio activo: {name} · buffer {frames} frames ({:.1} ms)",
                            frames as f32 / sample_rate.max(1.0) * 1000.0
                        ),
                        None => format!("Audio activo: {name} · buffer del sistema"),
                    },
                    seed_counter: 0x1234_5678,
                }
            }
            Err(e) => Self {
                _stream: None,
                buffer_frames: None,
                sample_rate: 0.0,
                voices,
                volume: vol,
                muted: mute,
                layers,
                status: {
                    crate::profile::log_line(&format!("audio no disponible: {e}"));
                    "Sin sonido: no se pudo abrir la salida de audio (la app sigue funcionando)".into()
                },
                seed_counter: 0x1234_5678,
            },
        }
    }

    /// Duración de un buffer de salida en ms (solo esa pieza de la cadena;
    /// la latencia total se mide con el asistente de calibración).
    pub fn buffer_ms(&self) -> Option<f32> {
        match (self.buffer_frames, self.sample_rate) {
            (Some(frames), sr) if sr > 0.0 => Some(frames as f32 / sr * 1000.0),
            _ => None,
        }
    }

    fn build_stream(
        voices: Arc<Mutex<Vec<Voice>>>,
        volume: Arc<AtomicU32>,
        muted: Arc<AtomicBool>,
        layers: LayerGains,
    ) -> Result<(cpal::Stream, String, Option<u32>, f32), String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no hay dispositivo de salida")?;
        let name = device.name().unwrap_or_else(|_| "salida por defecto".into());
        let config = device
            .default_output_config()
            .map_err(|e| format!("sin configuración de salida: {e}"))?;
        let sr = config.sample_rate().0 as f32;
        let channels = config.channels() as usize;
        if channels == 0 || sr <= 0.0 {
            // chunks_mut(0) en el callback sería un panic en el hilo de audio.
            return Err("la salida de audio no declara canales ni frecuencia válidos".into());
        }
        // Sin freno, un dispositivo desenchufado puede llamar al error
        // en bucle y llenar el log sin rotación.
        let last_err_log = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let err_fn = Arc::new(move |e| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let last = last_err_log.load(Ordering::Relaxed);
            if now >= last + 60
                && last_err_log
                    .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            {
                crate::profile::log_line(&format!("error de audio: {e}"));
            }
        });

        // Latencia mínima: prueba buffers fijos pequeños (128 → 256 → 512
        // frames) dentro del rango que el dispositivo declara soportar y,
        // si ninguno abre, cae al buffer por defecto del sistema.
        let mut candidates: Vec<Option<u32>> = Vec::new();
        for frames in [128u32, 256, 512] {
            let supported = match config.buffer_size() {
                cpal::SupportedBufferSize::Range { min, max } => {
                    frames >= *min && frames <= *max
                }
                cpal::SupportedBufferSize::Unknown => true,
            };
            if supported {
                candidates.push(Some(frames));
            }
        }
        candidates.push(None);

        macro_rules! make {
            ($t:ty, $conv:expr, $stream_config:expr) => {{
                let voices = voices.clone();
                let volume = volume.clone();
                let muted = muted.clone();
                let layers = layers.clone();
                let err_fn = err_fn.clone();
                device.build_output_stream(
                    &$stream_config,
                    move |data: &mut [$t], _: &cpal::OutputCallbackInfo| {
                        let vol = if muted.load(Ordering::Relaxed) {
                            0.0
                        } else {
                            f32::from_bits(volume.load(Ordering::Relaxed))
                        };
                        let gains = [
                            f32::from_bits(layers[0].load(Ordering::Relaxed)),
                            f32::from_bits(layers[1].load(Ordering::Relaxed)),
                            f32::from_bits(layers[2].load(Ordering::Relaxed)),
                            f32::from_bits(layers[3].load(Ordering::Relaxed)),
                        ];
                        let mut vs = lock_voices(&voices);
                        // Ganancias de pan una vez por buffer, no por muestra.
                        let mut pan_gains = [(0.0f32, 0.0f32); MAX_VOICES];
                        for (i, v) in vs.iter().enumerate().take(MAX_VOICES) {
                            let pan = v.pan().clamp(-1.0, 1.0);
                            let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
                            pan_gains[i] = (angle.cos(), angle.sin());
                        }
                        for frame in data.chunks_mut(channels) {
                            let (mut left, mut right) = (0.0f32, 0.0f32);
                            for (i, v) in vs.iter_mut().enumerate() {
                                let s = v.next(sr) * gains[v.layer()];
                                let (gl, gr) = pan_gains[i.min(MAX_VOICES - 1)];
                                left += s * gl;
                                right += s * gr;
                            }
                            let l = soft_limit(left * vol * 0.9);
                            let r = soft_limit(right * vol * 0.9);
                            for (i, ch) in frame.iter_mut().enumerate() {
                                *ch = $conv(if channels == 1 {
                                    (l + r) * 0.5
                                } else if i % 2 == 0 {
                                    l
                                } else {
                                    r
                                });
                            }
                        }
                        vs.retain(|v| v.alive());
                    },
                    move |e| err_fn(e),
                    None,
                )
            }};
        }

        let mut last_err = String::new();
        for frames in candidates {
            let stream_config = cpal::StreamConfig {
                channels: config.channels(),
                sample_rate: config.sample_rate(),
                buffer_size: match frames {
                    Some(f) => cpal::BufferSize::Fixed(f),
                    None => cpal::BufferSize::Default,
                },
            };
            let built = match config.sample_format() {
                cpal::SampleFormat::F32 => make!(f32, |s: f32| s, stream_config),
                cpal::SampleFormat::F64 => make!(f64, |s: f32| s as f64, stream_config),
                cpal::SampleFormat::I8 => {
                    make!(i8, |s: f32| (s * i8::MAX as f32) as i8, stream_config)
                }
                cpal::SampleFormat::I16 => {
                    make!(i16, |s: f32| (s * i16::MAX as f32) as i16, stream_config)
                }
                cpal::SampleFormat::I32 => {
                    make!(i32, |s: f32| (s * i32::MAX as f32) as i32, stream_config)
                }
                cpal::SampleFormat::I64 => {
                    make!(i64, |s: f32| (s as f64 * i64::MAX as f64) as i64, stream_config)
                }
                cpal::SampleFormat::U8 => make!(
                    u8,
                    |s: f32| ((s * 0.5 + 0.5) * u8::MAX as f32) as u8,
                    stream_config
                ),
                cpal::SampleFormat::U16 => make!(
                    u16,
                    |s: f32| ((s * 0.5 + 0.5) * u16::MAX as f32) as u16,
                    stream_config
                ),
                cpal::SampleFormat::U32 => make!(
                    u32,
                    |s: f32| ((s as f64 * 0.5 + 0.5) * u32::MAX as f64) as u32,
                    stream_config
                ),
                cpal::SampleFormat::U64 => make!(
                    u64,
                    |s: f32| ((s as f64 * 0.5 + 0.5) * u64::MAX as f64) as u64,
                    stream_config
                ),
                other => {
                    return Err(format!(
                        "formato de audio no soportado: {other:?}; prueba otra salida de sonido"
                    ))
                }
            };
            match built {
                Ok(stream) => return Ok((stream, name, frames, sr)),
                Err(e) => {
                    crate::profile::log_line(&format!(
                        "buffer de audio {frames:?} no abrió ({e}); probando el siguiente"
                    ));
                    last_err = e.to_string();
                }
            }
        }
        Err(last_err)
    }

    pub fn set_volume(&self, v: f32) {
        self.volume.store(sane_gain(v).to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, m: bool) {
        self.muted.store(m, Ordering::Relaxed);
    }

    #[allow(dead_code)] // API opcional para app.rs, aún sin conectar
    /// Volumen por capas (0..=1 cada una). Opcional: app.rs no lo llama
    /// todavía y los valores por defecto ya están equilibrados.
    pub fn set_layer_volumes(&self, piano: f32, drums: f32, metronome: f32) {
        for (slot, v) in self.layers.iter().take(3).zip([piano, drums, metronome]) {
            slot.store(sane_gain(v).to_bits(), Ordering::Relaxed);
        }
    }

    /// Volumen de la música de fondo (0 = apagada), separado del
    /// instrumento y del metrónomo.
    pub fn set_music_volume(&self, v: f32) {
        self.layers[3].store(sane_gain(v).to_bits(), Ordering::Relaxed);
    }

    /// Para la música de fondo ya programada (pausa, reinicio, salir).
    pub fn clear_music(&mut self) {
        lock_voices(&self.voices).retain(|v| !v.is_music());
    }

    fn midi_freq(midi: u8) -> f32 {
        440.0 * 2f32.powf((midi as f32 - 69.0) / 12.0)
    }

    /// Bajo de la base, programado con `delay_secs` de antelación.
    pub fn music_bass(&mut self, midi: u8, dur_secs: f32, velocity: u8, delay_secs: f32) {
        self.push(Voice::Bass(BassVoice {
            freq: Self::midi_freq(midi),
            t: -delay_secs.max(0.0),
            dur: dur_secs.max(0.05),
            vel: (velocity.max(1) as f32 / 127.0).clamp(0.05, 1.0),
            phase: 0.0,
            lp: 0.0,
        }));
    }

    /// Nota de la melodía de la canción de la lección, programada con
    /// `delay_secs` de antelación. Capa «Música»: respeta su volumen y
    /// para con `clear_music`, como el resto de la base.
    pub fn music_melody(&mut self, midi: u8, dur_secs: f32, velocity: u8, delay_secs: f32) {
        self.push(Voice::Melody(MelodyVoice {
            freq: Self::midi_freq(midi),
            t: -delay_secs.max(0.0),
            dur: dur_secs.max(0.05),
            vel: (velocity.max(1) as f32 / 127.0).clamp(0.05, 1.0),
            phase: 0.0,
        }));
    }

    /// Acorde ambiente de la base (3 notas). Un acorde en unísono
    /// `[n, n, n]` es como `backing_pattern_lesson` codifica una nota de
    /// melodía (ver su documentación): suena con la voz de melodía, no
    /// con la de acorde, así el despacho actual de app.rs ya la toca
    /// bien sin cambios.
    pub fn music_chord(&mut self, notes: [u8; 3], dur_secs: f32, velocity: u8, delay_secs: f32) {
        if notes[0] == notes[1] && notes[1] == notes[2] {
            self.music_melody(notes[0], dur_secs, velocity, delay_secs);
            return;
        }
        self.push(Voice::Pad(PadVoice {
            freqs: [
                Self::midi_freq(notes[0]),
                Self::midi_freq(notes[1]),
                Self::midi_freq(notes[2]),
            ],
            phases: [0.0; 3],
            t: -delay_secs.max(0.0),
            dur: dur_secs.max(0.1),
            vel: (velocity.max(1) as f32 / 127.0).clamp(0.05, 1.0),
        }));
    }

    /// Golpe de batería de la base (kind: 0 kick, 1 snare, 2 hat, 3 clap).
    pub fn music_drum(&mut self, kind: u8, velocity: u8, delay_secs: f32) {
        let seed = self.next_seed();
        self.push(Voice::Drum(DrumVoice {
            kind: kind.min(3),
            row: 1,
            music: true,
            delay: delay_secs.max(0.0),
            t: -delay_secs.max(0.0),
            vel: (velocity.max(1) as f32 / 127.0).clamp(0.05, 1.0),
            pan: [-0.05, -0.18, 0.22, 0.18][kind.min(3) as usize],
            seed,
            phase: 0.0,
            phase2: 0.0,
            lp1: 0.0,
            lp2: 0.0,
        }));
    }

    /// Reproduce el archivo importado como base, desde `start_secs` del
    /// archivo, con `delay_secs` de antelación y velocidad `speed`
    /// (1.0 = tempo original; en Práctica sigue al BPM elegido).
    /// Sustituye a cualquier sample anterior: nunca suenan dos a la vez.
    pub fn play_sample(
        &mut self,
        data: Arc<Vec<f32>>,
        sample_rate: u32,
        start_secs: f32,
        delay_secs: f32,
        speed: f32,
    ) {
        self.stop_sample();
        if data.is_empty() || sample_rate == 0 {
            return;
        }
        let start_secs = if start_secs.is_finite() { start_secs.max(0.0) } else { 0.0 };
        let pos = (start_secs as f64 * sample_rate as f64)
            .min(data.len().saturating_sub(1) as f64);
        // Velocidad NaN/infinita: clamp la dejaba pasar y la voz quedaba
        // zombi en la primera muestra para siempre.
        let speed = if speed.is_finite() { speed.clamp(0.25, 2.2) } else { 1.0 };
        let delay = if delay_secs.is_finite() { delay_secs.max(0.0) } else { 0.0 };
        // Directo a la lista (sin robo de voz): el sample es la base y no
        // debe echarlo un golpe del usuario al llenarse las voces.
        lock_voices(&self.voices).push(Voice::Sample(SampleVoice {
            data,
            pos,
            rate: sample_rate as f32 * speed,
            delay,
            gain: 0.9,
        }));
    }

    /// Para el archivo importado (pausa, salir, reiniciar). La base
    /// generada no se toca; para todo, `clear_music`.
    pub fn stop_sample(&mut self) {
        lock_voices(&self.voices).retain(|v| !matches!(v, Voice::Sample(_)));
    }

    fn next_seed(&mut self) -> u32 {
        self.seed_counter = self
            .seed_counter
            .wrapping_mul(1664525)
            .wrapping_add(1013904223);
        self.seed_counter | 1
    }

    fn push(&mut self, v: Voice) {
        push_voice(&mut lock_voices(&self.voices), v);
    }

    pub fn piano(&mut self, midi: u8, velocity: u8) {
        self.push(Voice::Piano(PianoVoice::new(midi, velocity)));
    }

    pub fn drum(&mut self, pad: u8, velocity: u8) {
        let seed = self.next_seed();
        let vel = (velocity.max(1) as f32 / 127.0).clamp(0.1, 1.0);
        self.push(Voice::Drum(DrumVoice {
            kind: crate::lessons::pad_sound(pad),
            row: 3 - (pad / 4).min(3),
            t: 0.0,
            vel,
            // Pan por columna: kick centro, snare/clap a los lados, hat abierto.
            pan: [-0.05, -0.18, 0.22, 0.18][crate::lessons::pad_sound(pad) as usize],
            music: false,
            delay: 0.0,
            seed,
            phase: 0.0,
            phase2: 0.0,
            lp1: 0.0,
            lp2: 0.0,
        }));
    }

    pub fn click(&mut self, accent: bool) {
        self.click_kind(accent, 0);
    }

    /// kind: 0 click, 1 madera, 2 beep, 3 shaker, 4 cuenta atrás.
    pub fn click_kind(&mut self, accent: bool, kind: u8) {
        let seed = self.next_seed();
        self.push(Voice::Click(ClickVoice {
            accent,
            kind: kind.min(4),
            t: 0.0,
            seed,
            phase: 0.0,
            lp: 0.0,
        }));
    }

    #[allow(dead_code)] // API opcional para app.rs, aún sin conectar
    /// Tono de cuenta atrás; `final_beat` = último tiempo antes de empezar.
    pub fn countdown(&mut self, final_beat: bool) {
        self.click_kind(final_beat, 4);
    }
}


// ---------- música de fondo integrada (patrones por género) ----------

/// Qué suena en la base en un punto del compás. Todo sintetizado en
/// local, patrones originales reutilizables por familia de género.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BackingKind {
    /// Bajo con nota MIDI.
    Bass(u8),
    /// Acorde ambiente (3 notas MIDI). En unísono `[n, n, n]` codifica
    /// una nota de la melodía de la lección (ver
    /// `backing_pattern_lesson`): `music_chord` la toca con la voz de
    /// melodía, así no hace falta una variante nueva que rompa el
    /// `match` exhaustivo que ya usa app.rs.
    Chord([u8; 3]),
    /// Batería: 0 kick, 1 snare, 2 hat, 3 clap.
    Drum(u8),
}

#[derive(Clone, Copy, Debug)]
pub struct BackingEvent {
    /// Pulso dentro del compás (0..4).
    pub offset: f32,
    pub kind: BackingKind,
    pub velocity: u8,
    /// Duración en pulsos (bajo/acorde).
    pub dur_beats: f32,
}

/// Progresión por compás según familia: (raíz del bajo, acorde).
/// Mayor I–V–vi–IV o menor i–VI–III–VII, original y genérica.
fn genre_is_minor(genre: &str) -> bool {
    matches!(
        genre,
        "techno" | "drum and bass" | "hip-hop" | "R&B" | "breakbeat" | "ambient"
    )
}

fn progression(genre: &str, bar: u32) -> (u8, [u8; 3]) {
    let minor = genre_is_minor(genre);
    let idx = (bar % 4) as usize;
    if minor {
        // Am – F – C – G
        [(33, [57, 60, 64]), (41, [53, 57, 60]), (36, [55, 60, 64]), (43, [55, 59, 62])][idx]
    } else {
        // C – G – Am – F
        [(36, [60, 64, 67]), (43, [59, 62, 67]), (45, [57, 60, 64]), (41, [53, 57, 60])][idx]
    }
}

/// Patrón de un compás de base para el género de la lección.
///
/// En Pads (`pads_mode`) la base deja hueco a tus golpes: kick/snare/clap
/// van muy suaves o ausentes y mandan hat, bajo y acordes. En Keys la
/// batería acompaña completa pero por debajo de tu piano.
pub fn backing_pattern(genre: &str, pads_mode: bool, bar: u32) -> Vec<BackingEvent> {
    let (root, chord) = progression(genre, bar);
    let mut ev: Vec<BackingEvent> = Vec::new();
    macro_rules! drum {
        ($offset:expr, $kind:expr, $vel_keys:expr, $vel_pads:expr) => {{
            let velocity = if pads_mode { $vel_pads } else { $vel_keys };
            if velocity > 0 {
                ev.push(BackingEvent {
                    offset: $offset,
                    kind: BackingKind::Drum($kind),
                    velocity,
                    dur_beats: 0.25,
                });
            }
        }};
    }
    macro_rules! bass {
        ($offset:expr, $note:expr, $dur:expr, $vel:expr) => {
            ev.push(BackingEvent {
                offset: $offset,
                kind: BackingKind::Bass($note),
                velocity: $vel,
                dur_beats: $dur,
            })
        };
    }
    // Acorde ambiente al inicio del compás (en ambient, protagonista).
    ev.push(BackingEvent {
        offset: 0.0,
        kind: BackingKind::Chord(chord),
        velocity: if genre == "ambient" {
            92
        } else if genre == "mis canciones" {
            34
        } else {
            58
        },
        dur_beats: 3.9,
    });

    match genre {
        // «Mis canciones» (MIDI importado): acompañamiento mínimo y suave,
        // sin batería para no duplicar lo que tocas tú.
        "mis canciones" => {
            // El acorde de arriba ya va; aquí solo un bajo discreto.
            bass!(0.0, root, 1.8, 44);
            bass!(2.0, root + 7, 1.8, 36);
        }
        "ambient" => {
            bass!(0.0, root, 3.8, 62);
            bass!(2.0, root + 7, 1.8, 48);
        }
        "house" | "techno" | "electrónica" => {
            for b in 0..4 {
                drum!(b as f32, 0, 92, 30); // four on the floor (suave en Pads)
                drum!(b as f32 + 0.5, 2, 66, 72); // hat a contratiempo
            }
            drum!(1.0, 3, 70, 0);
            drum!(3.0, 3, 70, 0);
            bass!(0.5, root, 0.42, 84);
            bass!(1.5, root, 0.42, 78);
            bass!(2.5, root + 12, 0.42, 84);
            bass!(3.5, root + 7, 0.42, 78);
        }
        "hip-hop" | "R&B" => {
            drum!(0.0, 0, 96, 34);
            drum!(2.5, 0, 82, 0);
            drum!(1.0, 1, 88, 26);
            drum!(3.0, 1, 88, 26);
            for i in 0..8 {
                // Hat con swing: las corcheas impares se retrasan.
                let off = i as f32 * 0.5 + if i % 2 == 1 { 0.07 } else { 0.0 };
                drum!(off, 2, 52, 60);
            }
            bass!(0.0, root, 0.9, 88);
            bass!(2.5, root + 7, 0.7, 76);
            bass!(3.5, root + 10, 0.45, 70);
        }
        "funk" => {
            drum!(0.0, 0, 94, 32);
            drum!(1.75, 0, 78, 0);
            drum!(2.5, 0, 84, 0);
            drum!(1.0, 1, 90, 26);
            drum!(3.0, 1, 90, 26);
            for i in 0..16 {
                drum!(i as f32 * 0.25, 2, if i % 4 == 2 { 62 } else { 40 }, 54);
            }
            bass!(0.0, root, 0.4, 90);
            bass!(0.75, root + 12, 0.3, 76);
            bass!(1.5, root + 7, 0.35, 80);
            bass!(2.5, root, 0.4, 88);
            bass!(3.25, root + 10, 0.3, 74);
        }
        "latin" | "afrobeats" => {
            drum!(0.0, 0, 92, 32);
            drum!(1.5, 0, 80, 0);
            drum!(2.0, 0, 88, 0);
            drum!(3.5, 0, 78, 0);
            drum!(1.0, 3, 72, 24);
            drum!(3.0, 3, 72, 24);
            for i in 0..16 {
                drum!(i as f32 * 0.25, 2, 38, 50); // shaker
            }
            bass!(0.0, root, 0.45, 86);
            bass!(1.5, root + 7, 0.4, 78);
            bass!(2.0, root, 0.45, 86);
            bass!(3.5, root + 12, 0.4, 80);
        }
        "breakbeat" | "drum and bass" => {
            drum!(0.0, 0, 96, 34);
            drum!(2.5, 0, 88, 0);
            drum!(1.0, 1, 92, 28);
            drum!(3.0, 1, 92, 28);
            for i in 0..16 {
                drum!(i as f32 * 0.25, 2, if i % 2 == 0 { 58 } else { 42 }, 60);
            }
            bass!(0.0, root, 1.4, 90);
            bass!(2.5, root + 3, 0.9, 80);
        }
        // pop, rock y resto: base clara de banda.
        _ => {
            drum!(0.0, 0, 94, 34);
            drum!(2.0, 0, 90, 0);
            drum!(1.0, 1, 90, 26);
            drum!(3.0, 1, 90, 26);
            for i in 0..8 {
                drum!(i as f32 * 0.5, 2, 54, 62);
            }
            bass!(0.0, root, 0.45, 86);
            bass!(1.0, root, 0.45, 80);
            bass!(2.0, root + 7, 0.45, 84);
            bass!(3.0, root + 12, 0.45, 82);
        }
    }
    ev.sort_by(|a, b| a.offset.partial_cmp(&b.offset).unwrap_or(std::cmp::Ordering::Equal));
    ev
}


// ---------- canción propia por lección ----------
//
// Cada lección tiene su canción de acompañamiento, distinta y
// reconocible, generada de forma determinista desde su `lesson_id`:
// tonalidad/transposición propia, variante de progresión, patrón de
// bajo propio, voicing y ritmo de acordes propios y una melodía suave
// encima (frase de 8 compases que se repite, sincronizada con el tempo
// porque todo va en pulsos dentro del compás, igual que
// `backing_pattern`). La batería sigue siendo la del género (con su
// hueco en Pads), para que la canción acompañe lo que tocas sin taparlo.
//
// Derechos: nada de canciones protegidas ni grabaciones/arreglos de
// terceros. En ~1 de cada 4 lecciones la melodía es un motivo de
// dominio público verificable, adaptado y transpuesto por nosotros
// (arreglo, ritmo y acompañamiento propios):
// - «Oda a la Alegría»: Beethoven, 9ª sinfonía (1824; murió en 1827).
// - Canon en Re: Pachelbel, c. 1694 (murió en 1706); se usa su línea
//   melódica inicial y su progresión de acordes, estiradas a nuestro
//   compás de 4 pulsos.
// - «Estrellita» («Ah! vous dirai-je maman»): melodía tradicional
//   francesa publicada en 1761; sin letra.
// - «Greensleeves»: tradicional inglesa, registrada en 1580; adaptada
//   de 6/8 a 4/4.
// - «Para Elisa»: Beethoven, compuesta en 1810 (murió en 1827; se
//   publicó póstuma en 1867, la obra es de dominio público).
// El resto de lecciones lleva melodía original generada por semilla en
// la escala pentatónica de su progresión (frase A–A' con semicadencia
// y cierre en la tónica, para que se reconozca al repetirse).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SongMotif {
    Original,
    OdeToJoy,
    Twinkle,
    Canon,
    Greensleeves,
    FuerElise,
}

/// Huella musical de una lección: todo sale de la semilla de su id.
#[derive(Clone, Copy, Debug)]
struct SongProfile {
    /// Transposición en semitonos respecto a Do/La menor (-4..=7).
    transpose: i16,
    minor: bool,
    progression: usize,
    bass_pattern: usize,
    voicing: usize,
    chord_rhythm: usize,
    melody_template: usize,
    motif: SongMotif,
    melody_seed: u64,
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn song_profile(lesson_id: &str, genre: &str) -> SongProfile {
    // FNV-1a del id (si viene vacío, del género: sigue determinista).
    let key = if lesson_id.is_empty() { genre } else { lesson_id };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut rng = hash;
    let transpose = (splitmix64(&mut rng) % 12) as i16 - 4;
    let progression = (splitmix64(&mut rng) % 4) as usize;
    let bass_pattern = (splitmix64(&mut rng) % 4) as usize;
    let voicing = (splitmix64(&mut rng) % 3) as usize;
    let chord_rhythm = (splitmix64(&mut rng) % 3) as usize;
    let melody_template = (splitmix64(&mut rng) % 4) as usize;
    let minor = genre_is_minor(genre);
    // Motivo de dominio público solo donde encaja con el modo: los
    // mayores en géneros mayores, Greensleeves/Para Elisa en menores.
    let motif_roll = splitmix64(&mut rng);
    let melody_seed = splitmix64(&mut rng);
    let motif_pick = splitmix64(&mut rng);
    let motif = if motif_roll % 4 == 0 {
        if minor {
            if motif_pick % 2 == 0 {
                SongMotif::Greensleeves
            } else {
                SongMotif::FuerElise
            }
        } else {
            match motif_pick % 3 {
                0 => SongMotif::OdeToJoy,
                1 => SongMotif::Twinkle,
                _ => SongMotif::Canon,
            }
        }
    } else {
        SongMotif::Original
    };
    SongProfile {
        transpose,
        minor,
        progression,
        bass_pattern,
        voicing,
        chord_rhythm,
        melody_template,
        motif,
        melody_seed,
    }
}

/// Segmentos de acorde del compás: (offset, grado en semitonos desde la
/// tónica, ¿acorde menor?, longitud en pulsos). Normalmente un acorde
/// por compás según la variante de progresión; el Canon cambia cada
/// medio compás, como el original, y la frase cierra en la tónica.
fn chord_segments(profile: &SongProfile, bar: u32) -> Vec<(f32, i16, bool, f32)> {
    if profile.motif == SongMotif::Canon {
        // I–V–vi–iii–IV–I–IV–V en 4 compases (la rueda del Canon).
        return match bar % 4 {
            0 => vec![(0.0, 0, false, 2.0), (2.0, 7, false, 2.0)],
            1 => vec![(0.0, 9, true, 2.0), (2.0, 4, true, 2.0)],
            2 => vec![(0.0, 5, false, 2.0), (2.0, 0, false, 2.0)],
            _ => vec![(0.0, 5, false, 2.0), (2.0, 7, false, 2.0)],
        };
    }
    if bar % 8 == 7 {
        // Cierre de frase en la tónica.
        return vec![(0.0, 0, profile.minor, 4.0)];
    }
    let table: [[(i16, bool); 4]; 4] = if profile.minor {
        [
            [(0, true), (8, false), (3, false), (10, false)], // i–VI–III–VII
            [(0, true), (5, true), (8, false), (10, false)],  // i–iv–VI–VII
            [(0, true), (3, false), (10, false), (8, false)], // i–III–VII–VI
            [(0, true), (10, false), (8, false), (3, false)], // i–VII–VI–III
        ]
    } else {
        [
            [(0, false), (7, false), (9, true), (5, false)], // I–V–vi–IV
            [(0, false), (9, true), (5, false), (7, false)], // I–vi–IV–V
            [(9, true), (5, false), (0, false), (7, false)], // vi–IV–I–V
            [(0, false), (5, false), (2, true), (7, false)], // I–IV–ii–V
        ]
    };
    let (degree, chord_minor) = table[profile.progression][(bar % 4) as usize];
    vec![(0.0, degree, chord_minor, 4.0)]
}

/// Voicing del acorde según la huella de la lección: posición
/// fundamental, primera inversión o abierto.
fn voicing_notes(profile: &SongProfile, degree: i16, chord_minor: bool) -> [u8; 3] {
    let third: i16 = if chord_minor { 3 } else { 4 };
    let mut root = 60 + profile.transpose + degree;
    while root > 62 {
        root -= 12;
    }
    while root < 53 {
        root += 12;
    }
    let notes = match profile.voicing {
        0 => [root, root + third, root + 7],
        1 => [root + third, root + 7, root + 12],
        _ => [root, root + 7, root + 12 + third],
    };
    notes.map(|n| n.clamp(40, 84) as u8)
}

fn bass_root(profile: &SongProfile, degree: i16) -> i16 {
    let mut root = 36 + profile.transpose + degree;
    while root > 47 {
        root -= 12;
    }
    while root < 31 {
        root += 12;
    }
    root
}

/// Nota de melodía: (offset en pulsos, semitonos desde la tónica,
/// duración en pulsos).
type MelodyNote = (f32, i16, f32);

fn quarters(notes: &[i16]) -> Vec<MelodyNote> {
    notes
        .iter()
        .enumerate()
        .map(|(i, &n)| (i as f32, n, 1.0))
        .collect()
}

/// Melodías de dominio público (ver cabecera de la sección), adaptadas
/// y en semitonos desde la tónica para transponerlas a cada lección.
/// Frase de 8 compases (`bar8` = compás % 8).
fn pd_melody(motif: SongMotif, bar8: usize) -> Vec<MelodyNote> {
    match motif {
        SongMotif::OdeToJoy => match bar8 {
            0 | 4 => quarters(&[4, 4, 5, 7]),
            1 | 5 => quarters(&[7, 5, 4, 2]),
            2 | 6 => quarters(&[0, 0, 2, 4]),
            3 => vec![(0.0, 4, 1.0), (1.0, 2, 1.0), (2.0, 2, 1.9)],
            _ => vec![(0.0, 2, 1.0), (1.0, 0, 1.0), (2.0, 0, 1.9)],
        },
        SongMotif::Twinkle => match bar8 {
            0 => quarters(&[0, 0, 7, 7]),
            1 => vec![(0.0, 9, 1.0), (1.0, 9, 1.0), (2.0, 7, 1.9)],
            2 | 6 => quarters(&[5, 5, 4, 4]),
            3 | 7 => vec![(0.0, 2, 1.0), (1.0, 2, 1.0), (2.0, 0, 1.9)],
            4 => quarters(&[7, 7, 5, 5]),
            _ => vec![(0.0, 4, 1.0), (1.0, 4, 1.0), (2.0, 2, 1.9)],
        },
        // Línea inicial del Canon en notas blancas; la rueda de
        // acordes dura 4 compases y la melodía se repite con ella.
        SongMotif::Canon => match bar8 % 4 {
            0 => vec![(0.0, 4, 1.9), (2.0, 2, 1.9)],
            1 => vec![(0.0, 0, 1.9), (2.0, -1, 1.9)],
            2 => vec![(0.0, -3, 1.9), (2.0, -5, 1.9)],
            _ => vec![(0.0, -3, 1.9), (2.0, -1, 1.9)],
        },
        SongMotif::Greensleeves => {
            if bar8 == 7 {
                return vec![(0.0, 0, 3.9)];
            }
            match bar8 % 4 {
                0 => quarters(&[0, 3, 5, 7]),
                1 => vec![(0.0, 8, 1.5), (1.5, 7, 0.5), (2.0, 5, 1.0), (3.0, 2, 1.0)],
                2 => quarters(&[-2, 0, 2, 3]),
                _ => vec![(0.0, 0, 1.5), (1.5, 0, 0.5), (2.0, 3, 1.0), (3.0, 5, 1.0)],
            }
        }
        SongMotif::FuerElise => match bar8 {
            // El giro inicial en corcheas (Mi–Re#–Mi–Re#–Mi–Si–Re–Do).
            0 | 2 | 4 | 6 => [7, 6, 7, 6, 7, 2, 5, 3]
                .iter()
                .enumerate()
                .map(|(i, &n)| (i as f32 * 0.5, n, 0.5))
                .collect(),
            1 | 5 => vec![(0.0, 0, 1.5), (1.5, -5, 0.5), (2.0, 0, 1.0), (3.0, 2, 1.0)],
            3 => vec![(0.0, 0, 1.5), (1.5, -5, 0.5), (2.0, 7, 1.0), (3.0, 6, 1.0)],
            _ => vec![(0.0, 0, 3.9)],
        },
        SongMotif::Original => Vec::new(),
    }
}

/// Melodía original por semilla: paseo por la pentatónica del modo con
/// ritmo propio de la lección, frase A (compases 0-3, semicadencia en
/// la quinta) y A' (4-7, cierre en la tónica).
fn original_melody(profile: &SongProfile, bar8: usize) -> Vec<MelodyNote> {
    let scale: &[i16] = if profile.minor {
        &[0, 3, 5, 7, 10, 12, 15]
    } else {
        &[0, 2, 4, 7, 9, 12, 14]
    };
    let template: &[(f32, f32)] = match profile.melody_template {
        0 => &[(0.0, 1.0), (1.0, 1.0), (2.0, 1.0), (3.0, 1.0)],
        1 => &[
            (0.0, 0.5),
            (0.5, 0.5),
            (1.0, 1.0),
            (2.0, 0.5),
            (2.5, 0.5),
            (3.0, 1.0),
        ],
        2 => &[(0.0, 1.5), (1.5, 0.5), (2.0, 1.0), (3.0, 1.0)],
        _ => &[
            (0.0, 0.5),
            (1.0, 0.5),
            (1.5, 0.5),
            (2.0, 1.0),
            (3.0, 0.5),
            (3.5, 0.5),
        ],
    };
    let mut rng = profile.melody_seed;
    let mut idx: i32 = 2 + (splitmix64(&mut rng) % 2) as i32;
    let mut bars: Vec<Vec<MelodyNote>> = Vec::new();
    for _ in 0..4 {
        let mut notes = Vec::new();
        for &(offset, dur) in template {
            notes.push((offset, scale[idx as usize], dur));
            let delta = [-2, -1, -1, 0, 1, 1, 2][(splitmix64(&mut rng) % 7) as usize];
            idx = (idx + delta).clamp(0, scale.len() as i32 - 1);
        }
        bars.push(notes);
    }
    if let Some(last) = bars[3].last_mut() {
        last.1 = 7; // semicadencia: la frase pregunta en la quinta
    }
    for bar in 0..4 {
        bars.push(bars[bar].clone());
    }
    if let Some(last) = bars[7].last_mut() {
        last.1 = 0; // cierre en la tónica
        last.2 = (4.0 - last.0).max(0.5);
    }
    bars[bar8].clone()
}

fn lesson_melody(profile: &SongProfile, bar8: usize) -> Vec<MelodyNote> {
    match profile.motif {
        SongMotif::Original => original_melody(profile, bar8),
        motif => pd_melody(motif, bar8),
    }
}

/// Canción de acompañamiento de una lección: un compás de su canción
/// propia (ver cabecera de la sección), sincronizada en pulsos como
/// `backing_pattern`, al que sustituye al cablearla en app.rs:
///
/// `backing_pattern_lesson(&g.lesson.id, g.lesson.genre, pads, bar, g.step)`
///
/// - `step` 1..=4 (se satura): el paso 1 suena simple (acorde, bajo
///   raíz, media melodía y batería a pulsos) y el 4 completo (todas
///   las capas, melodía entera y un fill de hat al cerrar cada 4
///   compases); es la misma canción creciendo, no otra distinta.
/// - En Pads kick/snare/clap siguen suaves o ausentes (hueco a tus
///   golpes) y la melodía manda; en Keys la melodía va suave y por
///   encima del rango del piano para no taparlo.
/// - La melodía viaja como `BackingKind::Chord([n, n, n])` (unísono):
///   el despacho actual de app.rs la toca con la voz de melodía vía
///   `music_chord`, o se puede despachar a `music_melody` si se quiere
///   distinguir. En ambos casos es capa «Música»: respeta su volumen
///   y para con `clear_music`.
/// - «mis canciones» queda como estaba: devuelve `backing_pattern` tal
///   cual, sin canción generada encima del archivo/enlace del usuario.
pub fn backing_pattern_lesson(
    lesson_id: &str,
    genre: &str,
    pads_mode: bool,
    bar: u32,
    step: u8,
) -> Vec<BackingEvent> {
    if genre == "mis canciones" {
        return backing_pattern(genre, pads_mode, bar);
    }
    let step = step.clamp(1, 4);
    let profile = song_profile(lesson_id, genre);
    let bar8 = (bar % 8) as usize;
    let mut ev: Vec<BackingEvent> = Vec::new();

    // Batería del género (con su hueco en Pads), recortada por paso.
    for e in backing_pattern(genre, pads_mode, bar) {
        if let BackingKind::Drum(kind) = e.kind {
            let keep = match step {
                1 => e.offset.fract() == 0.0,
                2 => (e.offset * 2.0).fract() == 0.0,
                _ => true,
            };
            if keep {
                let scale = match step {
                    1 => 0.75,
                    2 => 0.9,
                    _ => 1.0,
                };
                ev.push(BackingEvent {
                    offset: e.offset,
                    kind: BackingKind::Drum(kind),
                    velocity: ((e.velocity as f32 * scale).round() as i16).clamp(1, 110) as u8,
                    dur_beats: e.dur_beats,
                });
            }
        }
    }
    // Fill de cierre en el paso completo (hat: no pisa kick/snare).
    if step == 4
        && bar % 4 == 3
        && genre != "ambient"
        && !ev
            .iter()
            .any(|e| e.offset == 3.75 && e.kind == BackingKind::Drum(2))
    {
        ev.push(BackingEvent {
            offset: 3.75,
            kind: BackingKind::Drum(2),
            velocity: if pads_mode { 56 } else { 60 },
            dur_beats: 0.25,
        });
    }
    let mut push = |offset: f32, kind: BackingKind, velocity: i16, dur_beats: f32| {
        ev.push(BackingEvent {
            offset,
            kind,
            velocity: velocity.clamp(1, 110) as u8,
            dur_beats,
        });
    };

    // Acordes y bajo de la progresión propia.
    let chord_vel: i16 = if genre == "ambient" {
        80
    } else if pads_mode {
        58
    } else {
        50
    };
    let segments = chord_segments(&profile, bar);
    for &(seg_off, degree, chord_minor, seg_len) in &segments {
        let notes = voicing_notes(&profile, degree, chord_minor);
        let chord_hits: Vec<(f32, f32, i16)> = if segments.len() > 1 || step == 1 {
            vec![(seg_off, seg_len - 0.1, 0)]
        } else if genre == "ambient" {
            if step == 4 {
                vec![(0.0, 1.9, -6), (2.0, 1.9, -10)]
            } else {
                vec![(0.0, 3.9, 0)]
            }
        } else {
            match profile.chord_rhythm {
                0 => {
                    if step >= 4 {
                        vec![(0.0, 1.9, 0), (2.0, 1.9, -6)]
                    } else {
                        vec![(0.0, 3.9, 0)]
                    }
                }
                1 => vec![(0.0, 1.9, 0), (2.0, 1.9, -4)],
                _ => vec![(0.0, 2.9, 0), (3.0, 0.9, 8)],
            }
        };
        for (offset, dur, dv) in chord_hits {
            push(offset, BackingKind::Chord(notes), chord_vel + dv, dur);
        }

        let root = bass_root(&profile, degree);
        let third: i16 = if chord_minor { 3 } else { 4 };
        // (offset, intervalo desde la raíz, duración, velocidad)
        let bass_template: Vec<(f32, i16, f32, i16)> = if segments.len() > 1 {
            // Canon: raíz en cada acorde y quinta a mitad de segmento.
            let mut v = vec![(seg_off, 0, 1.7, 84)];
            if step >= 3 {
                v.push((seg_off + 1.0, 7, 0.9, 70));
            }
            v
        } else if genre == "ambient" {
            vec![(0.0, 0, 3.6, 66), (2.0, 7, 1.7, 54)]
        } else {
            match profile.bass_pattern {
                0 => vec![(0.0, 0, 1.8, 86), (2.0, 7, 1.8, 78)],
                1 => vec![
                    (0.0, 0, 0.45, 88),
                    (1.5, 0, 0.4, 76),
                    (2.5, 12, 0.45, 84),
                    (3.5, 7, 0.4, 78),
                ],
                2 => vec![
                    (0.0, 0, 0.4, 90),
                    (0.75, 12, 0.3, 74),
                    (1.5, 7, 0.35, 80),
                    (2.0, 0, 0.4, 86),
                    (3.0, third, 0.35, 76),
                ],
                _ => vec![
                    (0.0, 0, 0.42, 86),
                    (0.5, 0, 0.42, 74),
                    (1.0, 12, 0.42, 80),
                    (1.5, 0, 0.42, 74),
                    (2.0, 7, 0.42, 84),
                    (2.5, 0, 0.42, 74),
                    (3.0, 12, 0.42, 80),
                    (3.5, 7, 0.42, 78),
                ],
            }
        };
        let keep_n = match step {
            1 => 1,
            2 => (bass_template.len() + 1) / 2,
            _ => bass_template.len(),
        };
        for (offset, interval, dur, vel) in bass_template.into_iter().take(keep_n) {
            let at = if segments.len() > 1 {
                offset
            } else {
                seg_off + offset
            };
            let note = (root + interval).clamp(28, 60) as u8;
            push(at, BackingKind::Bass(note), vel, dur);
        }
    }

    // Melodía suave encima, recortada por paso y en ambient a blancas.
    let melody_vel: i16 = if genre == "ambient" {
        42
    } else if pads_mode {
        62
    } else {
        48
    } + match step {
        1 => -4,
        4 => 4,
        _ => 0,
    };
    for (offset, semitone, dur) in lesson_melody(&profile, bar8) {
        let keep = match step {
            1 => offset < 2.0,
            2 => offset.fract() == 0.0,
            _ => true,
        };
        if !keep || (genre == "ambient" && offset != 0.0 && offset != 2.0) {
            continue;
        }
        let mut note = 72 + profile.transpose + semitone;
        while note > 84 {
            note -= 12;
        }
        while note < 62 {
            note += 12;
        }
        let note = note as u8;
        let dur = if genre == "ambient" { 1.9 } else { dur * 0.92 };
        push(offset, BackingKind::Chord([note, note, note]), melody_vel, dur);
    }

    ev.sort_by(|a, b| {
        a.offset
            .partial_cmp(&b.offset)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    ev
}


#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn render(mut v: Voice, secs: f32) -> Vec<f32> {
        let n = (secs * SR) as usize;
        (0..n).map(|_| v.next(SR)).collect()
    }

    fn peak(xs: &[f32]) -> f32 {
        xs.iter().fold(0.0f32, |m, x| m.max(x.abs()))
    }

    fn rms(xs: &[f32]) -> f32 {
        (xs.iter().map(|x| x * x).sum::<f32>() / xs.len().max(1) as f32).sqrt()
    }

    fn assert_sana(xs: &[f32], que: &str) {
        assert!(xs.iter().all(|x| x.is_finite()), "{que}: NaN o infinito");
        assert!(peak(xs) > 0.01, "{que}: silencio (pico {})", peak(xs));
        assert!(peak(xs) <= 1.5, "{que}: pico extremo {}", peak(xs));
    }

    #[test]
    fn piano_suena_y_se_apaga() {
        for midi in [48u8, 60, 71] {
            let xs = render(Voice::Piano(PianoVoice::new(midi, 100)), 2.0);
            assert_sana(&xs, "piano");
            let inicio = rms(&xs[..(0.2 * SR) as usize]);
            let cola = rms(&xs[(1.5 * SR) as usize..]);
            assert!(cola < inicio * 0.35, "piano {midi}: la cola no cae ({cola} vs {inicio})");
        }
    }

    #[test]
    fn piano_responde_a_la_velocidad() {
        let suave = render(Voice::Piano(PianoVoice::new(60, 25)), 0.5);
        let fuerte = render(Voice::Piano(PianoVoice::new(60, 127)), 0.5);
        assert!(peak(&fuerte) > peak(&suave) * 1.5, "velocidad sin efecto en volumen");
        assert!(rms(&fuerte) > rms(&suave));
    }

    #[test]
    fn bateria_completa_suena() {
        for kind in 0..4u8 {
            for row in [0u8, 3] {
                let v = Voice::Drum(DrumVoice {
                    kind,
                    row,
                    music: false,
                    delay: 0.0,
                    t: 0.0,
                    vel: 0.9,
                    pan: 0.0,
                    seed: 0x1234_5679,
                    phase: 0.0,
                    phase2: 0.0,
                    lp1: 0.0,
                    lp2: 0.0,
                });
                assert_sana(&render(v, 0.4), &format!("drum kind {kind} fila {row}"));
            }
        }
    }

    #[test]
    fn kick_baja_de_tono() {
        // Cruces por cero: al principio (tono alto) hay más que al final.
        let xs = render(
            Voice::Drum(DrumVoice {
                kind: 0,
                row: 0,
                music: false,
                delay: 0.0,
                t: 0.0,
                vel: 1.0,
                pan: 0.0,
                seed: 7,
                phase: 0.0,
                phase2: 0.0,
                lp1: 0.0,
                lp2: 0.0,
            }),
            0.3,
        );
        let crossings = |w: &[f32]| {
            w.windows(2).filter(|p| (p[0] < 0.0) != (p[1] < 0.0)).count()
        };
        let early = crossings(&xs[..(0.03 * SR) as usize]);
        let late = crossings(&xs[(0.15 * SR) as usize..(0.18 * SR) as usize]);
        assert!(early > late, "kick sin caída de tono: {early} vs {late}");
    }

    #[test]
    fn metronomo_y_cuenta_atras_suenan() {
        for kind in 0..=4u8 {
            for accent in [false, true] {
                let v = Voice::Click(ClickVoice {
                    accent,
                    kind,
                    t: 0.0,
                    seed: 0x2468_ACE1,
                    phase: 0.0,
                    lp: 0.0,
                });
                assert_sana(&render(v, 0.3), &format!("click kind {kind}"));
            }
        }
    }

    #[test]
    fn limitador_suave_sin_clipping() {
        for x in [-100.0f32, -3.0, -1.0, -0.5, 0.0, 0.5, 1.0, 3.0, 100.0] {
            let y = soft_limit(x);
            assert!(y.is_finite() && y.abs() <= 1.0, "soft_limit({x}) = {y}");
        }
        assert_eq!(soft_limit(0.0), 0.0);
        assert_eq!(soft_limit(f32::NAN), 0.0);
        // Monótono y casi lineal en pequeño.
        assert!(soft_limit(0.2) < soft_limit(0.5));
        assert!((soft_limit(0.1) - 0.1).abs() < 0.03);
    }

    #[test]
    fn mezcla_densa_no_recorta() {
        // Acorde entero + batería + click a la vez, como en el callback.
        let mut voices: Vec<Voice> = (48..=71)
            .step_by(2)
            .map(|m| Voice::Piano(PianoVoice::new(m, 127)))
            .collect();
        for pad in 0..16u8 {
            voices.push(Voice::Drum(DrumVoice {
                kind: crate::lessons::pad_sound(pad),
                row: 3 - pad / 4,
                music: false,
                delay: 0.0,
                t: 0.0,
                vel: 1.0,
                pan: 0.0,
                seed: 0x1111_1111 + pad as u32,
                phase: 0.0,
                phase2: 0.0,
                lp1: 0.0,
                lp2: 0.0,
            }));
        }
        let mut max_out = 0.0f32;
        for _ in 0..(SR as usize / 2) {
            let mut s = 0.0;
            for v in voices.iter_mut() {
                s += v.next(SR);
            }
            let out = soft_limit(s * 0.9);
            assert!(out.is_finite());
            max_out = max_out.max(out.abs());
        }
        assert!(max_out <= 1.0, "la mezcla recorta: {max_out}");
        assert!(max_out > 0.3, "la mezcla suena demasiado baja: {max_out}");
    }

    #[test]
    fn capas_y_pan_son_sensatos() {
        let gains = default_layer_gains();
        for g in &gains {
            let v = f32::from_bits(g.load(Ordering::Relaxed));
            assert!((0.0..=1.0).contains(&v), "ganancia de capa {v}");
        }
        assert!(PianoVoice::new(48, 90).pan < 0.0);
        assert!(PianoVoice::new(71, 90).pan > 0.0);
        assert_eq!(Voice::Piano(PianoVoice::new(60, 90)).layer(), 0);
        assert_eq!(Voice::Click(ClickVoice {
            accent: true,
            kind: 4,
            t: 0.0,
            seed: 1,
            phase: 0.0,
            lp: 0.0,
        })
        .layer(), 2);
    }


    #[test]
    fn sample_suena_desde_el_offset_y_es_capa_musica() {
        // Rampa 0..1 a 48 kHz: desde 0,5 s debe salir ~0,5 y avanzar.
        let data: Arc<Vec<f32>> = Arc::new((0..48_000).map(|i| i as f32 / 48_000.0).collect());
        let mut v = Voice::Sample(SampleVoice {
            data: data.clone(),
            pos: 24_000.0,
            rate: 48_000.0,
            delay: 0.0,
            gain: 1.0,
        });
        assert_eq!(v.layer(), 3);
        assert!(v.is_music());
        let first = v.next(SR);
        assert!((first - 0.5).abs() < 0.01, "offset: {first}");
        let xs = render(v, 0.6);
        assert!(xs.iter().all(|x| x.is_finite()));
        // Con retardo: silencio hasta que toca.
        let mut delayed = Voice::Sample(SampleVoice {
            data,
            pos: 0.0,
            rate: 48_000.0,
            delay: 0.1,
            gain: 1.0,
        });
        assert_eq!(delayed.next(SR), 0.0);
        // Backing de «mis canciones»: sin batería que duplique tus golpes.
        let ev = backing_pattern("mis canciones", true, 0);
        assert!(!ev.is_empty());
        assert!(
            ev.iter().all(|e| !matches!(e.kind, BackingKind::Drum(_))),
            "sin batería en mis canciones"
        );
    }

    #[test]
    fn patrones_de_base_por_genero() {
        for genre in ["pop", "house", "hip-hop", "funk", "latin", "ambient", "drum and bass", "rock"] {
            let ev = backing_pattern(genre, false, 0);
            assert!(!ev.is_empty(), "{genre} sin base");
            assert!(ev.iter().all(|e| (0.0..4.0).contains(&e.offset)), "{genre} fuera de compás");
            assert!(
                ev.iter().any(|e| matches!(e.kind, BackingKind::Chord(_))),
                "{genre} sin acorde"
            );
            assert!(
                ev.iter().any(|e| matches!(e.kind, BackingKind::Bass(_))),
                "{genre} sin bajo"
            );
        }
        // Ambient: sin batería, manda el acorde.
        let amb = backing_pattern("ambient", false, 0);
        assert!(!amb.iter().any(|e| matches!(e.kind, BackingKind::Drum(_))));
        // La progresión cambia de compás en compás.
        let roots: Vec<u8> = (0..4)
            .map(|bar| match backing_pattern("pop", false, bar)[0].kind {
                BackingKind::Chord(c) => c[0],
                _ => 0,
            })
            .collect();
        assert!(roots.windows(2).any(|w| w[0] != w[1]), "progresión plana: {roots:?}");
    }

    #[test]
    fn base_pads_deja_hueco_al_usuario() {
        // En Pads, kick/snare/clap de la base van suaves o ausentes para
        // no duplicar lo que debes tocar; hat/bajo/acordes siguen.
        let pads = backing_pattern("house", true, 0);
        for e in &pads {
            if let BackingKind::Drum(kind) = e.kind {
                if kind != 2 {
                    assert!(e.velocity <= 34, "drum {kind} demasiado fuerte en Pads: {}", e.velocity);
                }
            }
        }
        assert!(pads.iter().any(|e| e.kind == BackingKind::Drum(2)), "sin hat en Pads");
        let keys = backing_pattern("house", false, 0);
        assert!(keys.iter().any(|e| e.kind == BackingKind::Drum(0) && e.velocity > 80));
    }

    #[test]
    fn bajo_y_acorde_suenan_y_respetan_retardo() {
        let mut bass = Voice::Bass(BassVoice {
            freq: 65.4,
            t: -0.05,
            dur: 0.6,
            vel: 0.9,
            phase: 0.0,
            lp: 0.0,
        });
        let xs: Vec<f32> = (0..(0.7 * SR) as usize).map(|_| bass.next(SR)).collect();
        // Silencio durante el retardo programado.
        assert!(xs[..(0.04 * SR) as usize].iter().all(|x| *x == 0.0));
        assert_sana(&xs[(0.1 * SR) as usize..], "bajo");
        let pad = render(
            Voice::Pad(PadVoice {
                freqs: [261.6, 329.6, 392.0],
                phases: [0.0; 3],
                t: 0.0,
                dur: 2.0,
                vel: 0.8,
            }),
            1.0,
        );
        assert_sana(&pad, "acorde ambiente");
    }
    #[test]
    fn robo_de_voz_no_echa_la_base() {
        let data: Arc<Vec<f32>> = Arc::new(vec![0.5; 48_000]);
        let mut vs: Vec<Voice> = vec![Voice::Sample(SampleVoice {
            data,
            pos: 0.0,
            rate: 48_000.0,
            delay: 0.0,
            gain: 1.0,
        })];
        // Llenar de pianos hasta pasar el máximo: la base sigue.
        for i in 0..(MAX_VOICES + 20) {
            push_voice(&mut vs, Voice::Piano(PianoVoice::new(48 + (i % 24) as u8, 100)));
        }
        assert_eq!(vs.len(), MAX_VOICES);
        assert!(
            vs.iter().any(|v| matches!(v, Voice::Sample(_))),
            "la base importada fue robada por notas del usuario"
        );
    }

    #[test]
    fn ganancias_y_sample_nan_saneados() {
        assert_eq!(sane_gain(f32::NAN), 0.0);
        assert_eq!(sane_gain(f32::INFINITY), 0.0);
        assert_eq!(sane_gain(2.0), 1.0);
        // Una voz sample con posición NaN muere, no suena para siempre.
        let mut v = Voice::Sample(SampleVoice {
            data: Arc::new(vec![0.5; 100]),
            pos: f64::NAN,
            rate: f32::NAN,
            delay: 0.0,
            gain: 1.0,
        });
        assert_eq!(v.next(SR), 0.0);
        assert!(!v.alive());
    }

    #[test]
    fn piano_agudo_fases_acotadas() {
        let mut v = PianoVoice::new(127, 127);
        for _ in 0..48_000 {
            let s = v.next(SR);
            assert!(s.is_finite());
        }
        assert!(v.phases.iter().all(|p| p.is_finite() && *p <= TAU + 12.0), "{:?}", v.phases);
    }
    // ----- canción propia por lección -----

    fn event_tuple(e: &BackingEvent) -> (u32, String, u8, u32) {
        (
            e.offset.to_bits(),
            format!("{:?}", e.kind),
            e.velocity,
            e.dur_beats.to_bits(),
        )
    }

    fn pattern_hash(events: &[BackingEvent]) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for e in events {
            for b in format!("{:?}", event_tuple(e)).bytes() {
                hash ^= b as u64;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        hash
    }

    fn lesson_song(lesson: &crate::lessons::Lesson, step: u8, bars: u32) -> Vec<BackingEvent> {
        (0..bars)
            .flat_map(|bar| {
                backing_pattern_lesson(
                    lesson.id,
                    lesson.genre,
                    lesson.mode == crate::lessons::Mode::Pads,
                    bar,
                    step,
                )
            })
            .collect()
    }

    fn is_melody(e: &BackingEvent) -> bool {
        matches!(e.kind, BackingKind::Chord([n, m, k]) if n == m && m == k)
    }

    #[test]
    fn cada_leccion_tiene_su_cancion_distinta_y_determinista() {
        let lessons = crate::lessons::all_lessons();
        assert!(lessons.len() >= 40, "catálogo inesperado: {}", lessons.len());
        // Hash de 4 compases en el paso completo: único por lección.
        let mut hashes = std::collections::HashSet::new();
        for lesson in &lessons {
            let song = lesson_song(lesson, 4, 4);
            assert!(!song.is_empty(), "{} sin canción", lesson.id);
            assert!(
                hashes.insert(pattern_hash(&song)),
                "{} comparte canción con otra lección",
                lesson.id
            );
            // Determinista: misma entrada, mismo patrón exacto.
            let again = lesson_song(lesson, 4, 4);
            assert_eq!(
                song.iter().map(event_tuple).collect::<Vec<_>>(),
                again.iter().map(event_tuple).collect::<Vec<_>>(),
                "{} no es determinista",
                lesson.id
            );
            // Hay melodía (la capa que hace reconocible la canción).
            assert!(
                song.iter().any(is_melody),
                "{} sin melodía en 4 compases",
                lesson.id
            );
        }
    }

    #[test]
    fn cancion_sincronizada_y_crece_con_el_paso() {
        for lesson in crate::lessons::all_lessons() {
            for step in 1..=4u8 {
                for bar in 0..8u32 {
                    let ev = backing_pattern_lesson(
                        lesson.id,
                        lesson.genre,
                        lesson.mode == crate::lessons::Mode::Pads,
                        bar,
                        step,
                    );
                    assert!(!ev.is_empty(), "{} paso {step} compás {bar} vacío", lesson.id);
                    assert!(
                        ev.iter().all(|e| (0.0..4.0).contains(&e.offset)
                            && e.dur_beats > 0.0
                            && e.velocity > 0),
                        "{} paso {step} compás {bar} fuera de compás",
                        lesson.id
                    );
                    assert!(
                        ev.windows(2).all(|w| w[0].offset <= w[1].offset),
                        "{} paso {step} compás {bar} desordenado",
                        lesson.id
                    );
                }
            }
            // Paso 1 más simple que el 4, y es la misma canción: la
            // primera nota de melodía coincide.
            let simple = lesson_song(&lesson, 1, 4);
            let completa = lesson_song(&lesson, 4, 4);
            assert!(
                simple.len() < completa.len(),
                "{}: paso 1 ({} eventos) no es más simple que el 4 ({})",
                lesson.id,
                simple.len(),
                completa.len()
            );
            let primera = |ev: &[BackingEvent]| {
                ev.iter().find(|e| is_melody(e)).map(|e| e.kind)
            };
            assert_eq!(
                primera(&simple),
                primera(&completa),
                "{}: el paso 1 no suena a la misma canción que el 4",
                lesson.id
            );
        }
    }

    #[test]
    fn cancion_pads_deja_hueco_y_keys_no_tapa_el_piano() {
        for lesson in crate::lessons::all_lessons() {
            let song = lesson_song(&lesson, 4, 8);
            if lesson.mode == crate::lessons::Mode::Pads {
                for e in &song {
                    if let BackingKind::Drum(kind) = e.kind {
                        if kind != 2 {
                            assert!(
                                e.velocity <= 34,
                                "{}: drum {kind} demasiado fuerte en Pads ({})",
                                lesson.id,
                                e.velocity
                            );
                        }
                    }
                }
            } else {
                // En Keys la melodía va suave (por debajo del piano).
                for e in song.iter().filter(|e| is_melody(e)) {
                    assert!(
                        e.velocity <= 52,
                        "{}: melodía demasiado fuerte en Keys ({})",
                        lesson.id,
                        e.velocity
                    );
                }
            }
        }
    }

    #[test]
    fn motivos_dominio_publico_y_originales_conviven() {
        let lessons = crate::lessons::all_lessons();
        let mut counts = std::collections::HashMap::new();
        for lesson in &lessons {
            let motif = song_profile(lesson.id, lesson.genre).motif;
            *counts.entry(format!("{motif:?}")).or_insert(0usize) += 1;
            // El motivo encaja con el modo del género.
            match motif {
                SongMotif::OdeToJoy | SongMotif::Twinkle | SongMotif::Canon => {
                    assert!(!genre_is_minor(lesson.genre), "{}: motivo mayor en género menor", lesson.id)
                }
                SongMotif::Greensleeves | SongMotif::FuerElise => {
                    assert!(genre_is_minor(lesson.genre), "{}: motivo menor en género mayor", lesson.id)
                }
                SongMotif::Original => {}
            }
        }
        // Cada motivo PD suena en alguna lección y la mayoría es original.
        for motif in ["OdeToJoy", "Twinkle", "Canon", "Greensleeves", "FuerElise"] {
            assert!(
                counts.get(motif).copied().unwrap_or(0) >= 1,
                "motivo {motif} sin usar: {counts:?}"
            );
        }
        let originales = counts.get("Original").copied().unwrap_or(0);
        assert!(
            originales * 2 > lessons.len(),
            "la mayoría debería ser original: {counts:?}"
        );
    }

    #[test]
    fn mis_canciones_sin_cancion_generada_encima() {
        for bar in 0..4 {
            let lesson = backing_pattern_lesson("keys-01", "mis canciones", false, bar, 4);
            let base = backing_pattern("mis canciones", false, bar);
            assert_eq!(
                lesson.iter().map(event_tuple).collect::<Vec<_>>(),
                base.iter().map(event_tuple).collect::<Vec<_>>(),
                "«mis canciones» debe quedar como estaba"
            );
            assert!(!lesson.iter().any(is_melody));
        }
    }

    #[test]
    fn voz_de_melodia_suena_y_es_capa_musica() {
        let mut v = Voice::Melody(MelodyVoice {
            freq: 659.25,
            t: -0.05,
            dur: 0.8,
            vel: 0.5,
            phase: 0.0,
        });
        assert_eq!(v.layer(), 3, "la melodía debe respetar el volumen de música");
        assert!(v.is_music(), "la melodía debe parar con clear_music");
        let xs: Vec<f32> = (0..(0.9 * SR) as usize).map(|_| v.next(SR)).collect();
        assert!(xs[..(0.04 * SR) as usize].iter().all(|x| *x == 0.0), "retardo no respetado");
        assert_sana(&xs[(0.1 * SR) as usize..], "melodía");
        // Suave de verdad: pico por debajo de un piano a igual velocidad.
        let piano = render(Voice::Piano(PianoVoice::new(76, 64)), 0.5);
        let melodia = render(
            Voice::Melody(MelodyVoice {
                freq: AudioEngine::midi_freq(76),
                t: 0.0,
                dur: 0.5,
                vel: 64.0 / 127.0,
                phase: 0.0,
            }),
            0.5,
        );
        assert!(peak(&melodia) < peak(&piano), "la melodía tapa al piano");
    }

}
