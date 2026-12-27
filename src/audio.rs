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
//! (también `click_kind(_, 4)`).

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
                self.phases[i] -= TAU;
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

#[derive(Clone, Copy)]
enum Voice {
    Piano(PianoVoice),
    Drum(DrumVoice),
    Click(ClickVoice),
}

/// Capa de mezcla para el volumen por capas: 0 piano, 1 batería, 2 metrónomo.
impl Voice {
    fn alive(&self) -> bool {
        match self {
            Voice::Piano(v) => v.t < v.dur,
            Voice::Drum(v) => v.t < v.dur(),
            Voice::Click(v) => v.t < v.dur(),
        }
    }

    fn layer(&self) -> usize {
        match self {
            Voice::Piano(_) => 0,
            Voice::Drum(_) => 1,
            Voice::Click(_) => 2,
        }
    }

    fn pan(&self) -> f32 {
        match self {
            Voice::Piano(v) => v.pan,
            Voice::Drum(v) => v.pan,
            Voice::Click(_) => 0.0,
        }
    }

    fn next(&mut self, sr: f32) -> f32 {
        match self {
            Voice::Piano(v) => v.next(sr),
            Voice::Drum(v) => v.next(sr),
            Voice::Click(v) => v.next(sr),
        }
    }
}

/// Ganancias por capa compartidas con el callback de audio.
type LayerGains = [Arc<AtomicU32>; 3];

fn default_layer_gains() -> LayerGains {
    // Piano algo por debajo de la batería para que el groove se oiga;
    // metrónomo presente pero sin tapar lo que tocas.
    [
        Arc::new(AtomicU32::new(0.9f32.to_bits())),
        Arc::new(AtomicU32::new(1.0f32.to_bits())),
        Arc::new(AtomicU32::new(0.8f32.to_bits())),
    ]
}

pub struct AudioEngine {
    _stream: Option<cpal::Stream>,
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
        let vol = Arc::new(AtomicU32::new(volume.clamp(0.0, 1.0).to_bits()));
        let mute = Arc::new(AtomicBool::new(muted));
        let layers = default_layer_gains();
        match Self::build_stream(voices.clone(), vol.clone(), mute.clone(), layers.clone()) {
            Ok((stream, name)) => {
                let _ = stream.play();
                Self {
                    _stream: Some(stream),
                    voices,
                    volume: vol,
                    muted: mute,
                    layers,
                    status: format!("Audio activo: {name}"),
                    seed_counter: 0x1234_5678,
                }
            }
            Err(e) => Self {
                _stream: None,
                voices,
                volume: vol,
                muted: mute,
                layers,
                status: format!("Sin sonido (la app sigue funcionando): {e}"),
                seed_counter: 0x1234_5678,
            },
        }
    }

    fn build_stream(
        voices: Arc<Mutex<Vec<Voice>>>,
        volume: Arc<AtomicU32>,
        muted: Arc<AtomicBool>,
        layers: LayerGains,
    ) -> Result<(cpal::Stream, String), String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no hay dispositivo de salida")?;
        let name = device.name().unwrap_or_else(|_| "salida por defecto".into());
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let sr = config.sample_rate().0 as f32;
        let channels = config.channels() as usize;
        let err_fn = |e| crate::profile::log_line(&format!("error de audio: {e}"));

        macro_rules! make {
            ($t:ty, $conv:expr) => {{
                let voices = voices.clone();
                let volume = volume.clone();
                let muted = muted.clone();
                let layers = layers.clone();
                device
                    .build_output_stream(
                        &config.clone().into(),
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
                            ];
                            let mut vs = voices.lock().unwrap();
                            for frame in data.chunks_mut(channels) {
                                let (mut left, mut right) = (0.0f32, 0.0f32);
                                for v in vs.iter_mut() {
                                    let s = v.next(sr) * gains[v.layer()];
                                    // Pan de potencia constante.
                                    let pan = v.pan().clamp(-1.0, 1.0);
                                    let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
                                    left += s * angle.cos();
                                    right += s * angle.sin();
                                }
                                vs.retain(|v| v.alive());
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
                        },
                        err_fn,
                        None,
                    )
                    .map_err(|e| e.to_string())?
            }};
        }

        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => make!(f32, |s: f32| s),
            cpal::SampleFormat::I16 => make!(i16, |s: f32| (s * i16::MAX as f32) as i16),
            cpal::SampleFormat::U16 => make!(u16, |s: f32| ((s * 0.5 + 0.5) * u16::MAX as f32) as u16),
            other => return Err(format!("formato de audio no soportado: {other:?}")),
        };
        Ok((stream, name))
    }

    pub fn set_volume(&self, v: f32) {
        self.volume.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, m: bool) {
        self.muted.store(m, Ordering::Relaxed);
    }

    #[allow(dead_code)] // API opcional para app.rs, aún sin conectar
    /// Volumen por capas (0..=1 cada una). Opcional: app.rs no lo llama
    /// todavía y los valores por defecto ya están equilibrados.
    pub fn set_layer_volumes(&self, piano: f32, drums: f32, metronome: f32) {
        for (slot, v) in self.layers.iter().zip([piano, drums, metronome]) {
            slot.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }

    fn next_seed(&mut self) -> u32 {
        self.seed_counter = self
            .seed_counter
            .wrapping_mul(1664525)
            .wrapping_add(1013904223);
        self.seed_counter | 1
    }

    fn push(&mut self, v: Voice) {
        if let Ok(mut vs) = self.voices.lock() {
            if vs.len() >= MAX_VOICES {
                // Robo de voz: fuera la más antigua (la primera), no la nueva.
                vs.remove(0);
            }
            vs.push(v);
        }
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
}
