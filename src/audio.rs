//! Audio sintetizado propio con cpal: piano por armónicos con decay y
//! batería (kick/snare/hat/clap) con osciladores + ruido filtrado.
//! Si cpal falla, la app sigue sin sonido y lo indica en Ajustes.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy)]
enum Voice {
    Piano { freq: f32, t: f32, vel: f32 },
    Drum { kind: u8, row: u8, t: f32, vel: f32, seed: u32, prev_noise: f32 },
    Click { accent: bool, t: f32, kind: u8, seed: u32 },
}

impl Voice {
    fn alive(&self) -> bool {
        match *self {
            Voice::Piano { t, .. } => t < 2.5,
            Voice::Drum { kind, t, .. } => t < [0.45, 0.35, 0.12, 0.4][kind as usize],
            Voice::Click { t, .. } => t < 0.12,
        }
    }

    fn next(&mut self, sr: f32) -> f32 {
        let dt = 1.0 / sr;
        match self {
            Voice::Piano { freq, t, vel } => {
                let time = *t;
                *t += dt;
                let attack = (time / 0.004).min(1.0);
                let decay = (-3.2 * time).exp();
                let mut s = 0.0;
                for (i, amp) in [1.0f32, 0.55, 0.28, 0.14, 0.06].iter().enumerate() {
                    let f = *freq * (i as f32 + 1.0);
                    s += amp * (2.0 * std::f32::consts::PI * f * time).sin() * (-(i as f32) * 1.8 * time).exp();
                }
                s * attack * decay * *vel * 0.5
            }
            Voice::Drum { kind, row, t, vel, seed, prev_noise } => {
                let time = *t;
                *t += dt;
                // Ruido blanco xorshift.
                let mut x = *seed;
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *seed = x;
                let noise = (x as f32 / u32::MAX as f32) * 2.0 - 1.0;
                let pitch = 1.0 + (*row as f32) * 0.18; // fila superior = más agudo
                let s = match kind {
                    0 => {
                        // Kick: seno con caída de tono 150 -> 45 Hz.
                        let f = (45.0 + 105.0 * (-28.0 * time).exp()) * pitch;
                        (2.0 * std::f32::consts::PI * f * time).sin() * (-9.0 * time).exp()
                    }
                    1 => {
                        // Snare: ruido + cuerpo a 190 Hz.
                        let body = (2.0 * std::f32::consts::PI * 190.0 * pitch * time).sin() * (-22.0 * time).exp() * 0.6;
                        noise * (-14.0 * time).exp() * 0.8 + body
                    }
                    2 => {
                        // Hat: ruido pasa-altos (diferencia) muy corto.
                        let hp = noise - *prev_noise;
                        *prev_noise = noise;
                        hp * (-55.0 * time).exp() * 0.55
                    }
                    _ => {
                        // Clap: ráfagas de ruido pasa-banda aprox.
                        let hp = noise - *prev_noise * 0.7;
                        *prev_noise = noise;
                        let bursts = if time < 0.03 {
                            0.6 + 0.4 * (time * 320.0).sin().abs()
                        } else {
                            (-11.0 * (time - 0.03)).exp()
                        };
                        hp * bursts * 0.7
                    }
                };
                s * *vel
            }
            Voice::Click { accent, t, kind, seed } => {
                let time = *t;
                *t += dt;
                let a = if *accent { 1.0 } else { 0.65 };
                match kind {
                    1 => {
                        // Madera: seno grave corto con armónico.
                        let f = if *accent { 880.0 } else { 660.0 };
                        ((2.0 * std::f32::consts::PI * f * time).sin()
                            + 0.4 * (4.0 * std::f32::consts::PI * f * time).sin())
                            * (-45.0 * time).exp() * 0.4 * a
                    }
                    2 => {
                        // Beep electrónico.
                        let f = if *accent { 2000.0 } else { 1500.0 };
                        (2.0 * std::f32::consts::PI * f * time).sin() * (-35.0 * time).exp() * 0.22 * a
                    }
                    3 => {
                        // Shaker: ruido corto.
                        let mut x = *seed;
                        x ^= x << 13;
                        x ^= x >> 17;
                        x ^= x << 5;
                        *seed = x;
                        let noise = (x as f32 / u32::MAX as f32) * 2.0 - 1.0;
                        noise * (-40.0 * time).exp() * 0.3 * a
                    }
                    _ => {
                        let f = if *accent { 1560.0 } else { 1040.0 };
                        (2.0 * std::f32::consts::PI * f * time).sin() * (-60.0 * time).exp() * 0.35 * a
                    }
                }
            }
        }
    }
}

pub struct AudioEngine {
    _stream: Option<cpal::Stream>,
    voices: Arc<Mutex<Vec<Voice>>>,
    volume: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    pub status: String,
    seed_counter: u32,
}

impl AudioEngine {
    pub fn new(volume: f32, muted: bool) -> Self {
        let voices = Arc::new(Mutex::new(Vec::<Voice>::new()));
        let vol = Arc::new(AtomicU32::new(volume.to_bits()));
        let mute = Arc::new(AtomicBool::new(muted));
        match Self::build_stream(voices.clone(), vol.clone(), mute.clone()) {
            Ok((stream, name)) => {
                let _ = stream.play();
                Self {
                    _stream: Some(stream),
                    voices,
                    volume: vol,
                    muted: mute,
                    status: format!("Audio activo: {name}"),
                    seed_counter: 0x1234_5678,
                }
            }
            Err(e) => Self {
                _stream: None,
                voices,
                volume: vol,
                muted: mute,
                status: format!("Sin sonido (la app sigue funcionando): {e}"),
                seed_counter: 0x1234_5678,
            },
        }
    }

    fn build_stream(
        voices: Arc<Mutex<Vec<Voice>>>,
        volume: Arc<AtomicU32>,
        muted: Arc<AtomicBool>,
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
                device
                    .build_output_stream(
                        &config.clone().into(),
                        move |data: &mut [$t], _: &cpal::OutputCallbackInfo| {
                            let vol = if muted.load(Ordering::Relaxed) {
                                0.0
                            } else {
                                f32::from_bits(volume.load(Ordering::Relaxed))
                            };
                            let mut vs = voices.lock().unwrap();
                            for frame in data.chunks_mut(channels) {
                                let mut s = 0.0f32;
                                for v in vs.iter_mut() {
                                    s += v.next(sr);
                                }
                                vs.retain(|v| v.alive());
                                let out = (s * vol).clamp(-1.0, 1.0);
                                for ch in frame.iter_mut() {
                                    *ch = $conv(out);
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

    fn push(&mut self, v: Voice) {
        if let Ok(mut vs) = self.voices.lock() {
            if vs.len() < 64 {
                vs.push(v);
            }
        }
    }

    pub fn piano(&mut self, midi: u8, velocity: u8) {
        let freq = 440.0 * 2f32.powf((midi as f32 - 69.0) / 12.0);
        let vel = (velocity.max(1) as f32 / 127.0).clamp(0.15, 1.0);
        self.push(Voice::Piano { freq, t: 0.0, vel });
    }

    pub fn drum(&mut self, pad: u8, velocity: u8) {
        self.seed_counter = self.seed_counter.wrapping_mul(1664525).wrapping_add(1013904223);
        let vel = (velocity.max(1) as f32 / 127.0).clamp(0.2, 1.0);
        self.push(Voice::Drum {
            kind: crate::lessons::pad_sound(pad),
            row: 3 - (pad / 4),
            t: 0.0,
            vel,
            seed: self.seed_counter | 1,
            prev_noise: 0.0,
        });
    }

    pub fn click(&mut self, accent: bool) {
        self.click_kind(accent, 0);
    }

    pub fn click_kind(&mut self, accent: bool, kind: u8) {
        self.seed_counter = self.seed_counter.wrapping_mul(1664525).wrapping_add(1013904223);
        self.push(Voice::Click { accent, t: 0.0, kind, seed: self.seed_counter | 1 });
    }
}
