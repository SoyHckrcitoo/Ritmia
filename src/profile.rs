//! Perfil persistente en JSON dentro de la carpeta de datos del usuario
//! (nunca junto al ejecutable: sobrevive a las actualizaciones).

use crate::device::DeviceAssignment;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub midi_port: Option<String>,
    /// Calibración de latencia en ms (-200..=200).
    pub offset_ms: f32,
    /// 0..=1
    pub volume: f32,
    pub muted: bool,
    pub metronome: bool,
    /// Objetivo diario de práctica en minutos (5 por defecto).
    #[serde(default = "default_daily_goal")]
    pub daily_goal_min: f32,
    /// Sonido de metrónomo: 0 click, 1 madera, 2 beep, 3 shaker.
    #[serde(default)]
    pub metronome_sound: u8,
    /// Subdivisión: 1 negras, 2 corcheas, 3 tresillos, 4 semicorcheas.
    #[serde(default = "default_subdiv")]
    pub metronome_subdiv: u8,
    /// Offset de calibración por dispositivo MIDI (clave: nombre del puerto).
    /// Cada instrumento tiene su latencia: se guarda la suya.
    #[serde(default)]
    pub device_offsets: HashMap<String, f32>,
    /// Offset para teclado/ratón del ordenador. `None` = usar el `offset_ms`
    /// histórico (perfiles v2.0.0 y anteriores).
    #[serde(default)]
    pub keyboard_offset_ms: Option<f32>,
    /// Mostrar «Escucha y posición» antes de cada lección/paso.
    #[serde(default = "default_true")]
    pub show_position_screen: bool,
    /// Distribución de pads en espejo horizontal (zurdos / otra mano).
    #[serde(default)]
    pub pad_flip: bool,
    /// Música de fondo integrada por lección (batería/bajo/acordes).
    #[serde(default = "default_true")]
    pub music_enabled: bool,
    /// Volumen de la música de fondo 0..=1 (separado del instrumento).
    #[serde(default = "default_music_volume")]
    pub music_volume: f32,
}

fn default_music_volume() -> f32 { 0.7 }

fn default_true() -> bool { true }

fn default_daily_goal() -> f32 { 5.0 }
fn default_subdiv() -> u8 { 1 }

impl Default for Settings {
    fn default() -> Self {
        Self {
            midi_port: None,
            offset_ms: 0.0,
            volume: 0.8,
            muted: false,
            metronome: true,
            daily_goal_min: 5.0,
            metronome_sound: 0,
            metronome_subdiv: 1,
            device_offsets: HashMap::new(),
            keyboard_offset_ms: None,
            show_position_screen: true,
            pad_flip: false,
            music_enabled: true,
            music_volume: 0.7,
        }
    }
}

impl Settings {
    /// Offset que se aplica a los golpes MIDI de `device` (nombre de puerto).
    /// Sin calibración propia se usa el offset general histórico.
    pub fn offset_for_device(&self, device: Option<&str>) -> f32 {
        device
            .and_then(|d| self.device_offsets.get(d).copied())
            .unwrap_or(self.offset_ms)
    }

    /// Offset para teclado/ratón del ordenador.
    pub fn offset_for_keyboard(&self) -> f32 {
        self.keyboard_offset_ms.unwrap_or(self.offset_ms)
    }

    pub fn set_device_offset(&mut self, device: &str, ms: f32) {
        self.device_offsets
            .insert(device.to_string(), crate::latency::clamp_offset(ms));
    }

    pub fn set_keyboard_offset(&mut self, ms: f32) {
        let ms = crate::latency::clamp_offset(ms);
        self.keyboard_offset_ms = Some(ms);
        // Mantén el campo histórico en sincronía para versiones anteriores.
        self.offset_ms = ms;
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub xp: u64,
    pub stars: HashMap<String, u8>,
    pub best_score: HashMap<String, u32>,
    pub achievements: Vec<String>,
    /// Día (días desde epoch, hora peninsular aprox.) de la última sesión.
    pub last_day: i64,
    pub streak: u32,
    /// Nota MIDI asignada a cada pad (learn). None = sin asignar.
    pub pad_map: [Option<u8>; 16],
    pub settings: Settings,
    pub lessons_completed: u32,
    /// Lecciones completadas (cuentan para cursos vengan de donde vengan).
    #[serde(default)]
    pub completed_lessons: Vec<String>,
    /// Estrellas por paso: clave "keys-01#2".
    #[serde(default)]
    pub step_stars: HashMap<String, u8>,
    /// Segundos de práctica por día (clave: días desde epoch).
    #[serde(default)]
    pub practice_secs: HashMap<String, u64>,
    /// Tema de color elegido (desbloqueos por rango).
    #[serde(default)]
    pub theme: u8,
    /// Curso en curso / última posición.
    #[serde(default)]
    pub current_course: Option<String>,
    /// Asignación de teclas/pads por dispositivo MIDI (clave: nombre del
    /// puerto). La próxima vez que se conecte entra ya asignado.
    #[serde(default)]
    pub device_maps: HashMap<String, DeviceAssignment>,
}

impl Default for Profile {
    fn default() -> Self {
        let mut pad_map = [None; 16];
        // Asignación típica de controladores: notas 36..51.
        for (i, p) in pad_map.iter_mut().enumerate() {
            *p = Some(36 + i as u8);
        }
        Self {
            xp: 0,
            stars: HashMap::new(),
            best_score: HashMap::new(),
            achievements: Vec::new(),
            last_day: 0,
            streak: 0,
            pad_map,
            settings: Settings::default(),
            lessons_completed: 0,
            completed_lessons: Vec::new(),
            step_stars: HashMap::new(),
            practice_secs: HashMap::new(),
            theme: 0,
            current_course: None,
            device_maps: HashMap::new(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
    base.join("Ritmia")
}

pub fn profile_path() -> PathBuf {
    data_dir().join("profile.json")
}

pub fn log_path() -> PathBuf {
    data_dir().join("ritmia.log")
}

pub fn log_line(msg: &str) {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

/// Día actual como días desde epoch (UTC+1 aprox., suficiente para la racha).
pub fn today() -> i64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    (secs + 3600).div_euclid(86_400)
}

impl Profile {
    pub fn load() -> Self {
        match std::fs::read_to_string(profile_path()) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log_line(&format!("perfil ilegible, empiezo de cero: {e}"));
                Profile::default()
            }),
            Err(_) => Profile::default(),
        }
    }

    pub fn save(&self) {
        let dir = data_dir();
        if std::fs::create_dir_all(&dir).is_ok() {
            if let Ok(text) = serde_json::to_string_pretty(self) {
                let tmp = dir.join("profile.json.tmp");
                if std::fs::write(&tmp, text).is_ok() {
                    let _ = std::fs::rename(&tmp, profile_path());
                }
            }
        }
    }

    pub fn level(&self) -> u32 {
        1 + (self.xp / 500) as u32
    }

    /// Progreso 0..1 dentro del nivel actual.
    pub fn level_progress(&self) -> f32 {
        (self.xp % 500) as f32 / 500.0
    }

    /// Racha efectiva hoy (si ayer no jugaste, la racha mostrada es 0).
    pub fn current_streak(&self) -> u32 {
        let t = today();
        if self.last_day == t || self.last_day == t - 1 {
            self.streak
        } else {
            0
        }
    }

    /// Marca actividad de hoy y actualiza la racha.
    pub fn touch_day(&mut self) {
        let t = today();
        if self.last_day == t {
            if self.streak == 0 {
                self.streak = 1;
            }
        } else if self.last_day == t - 1 {
            self.streak += 1;
        } else {
            self.streak = 1;
        }
        self.last_day = t;
    }

    pub fn total_practice_min(&self) -> f32 {
        self.practice_secs.values().sum::<u64>() as f32 / 60.0
    }

    pub fn active_days(&self) -> u32 {
        self.practice_secs.values().filter(|v| **v > 0).count() as u32
    }

    pub fn add_practice_secs(&mut self, secs: u64) {
        if secs > 0 {
            *self.practice_secs.entry(today().to_string()).or_insert(0) += secs;
        }
    }

    pub fn pad_for_midi_note(&self, note: u8) -> Option<u8> {
        self.pad_map.iter().position(|&p| p == Some(note)).map(|i| i as u8)
    }

    /// Pad para una nota del dispositivo conectado: primero su asignación
    /// guardada y, si no la tiene o la nota no está en ella, el mapa general.
    pub fn pad_for_device_note(&self, device: Option<&str>, note: u8) -> Option<u8> {
        if let Some(map) = device.and_then(|d| self.device_maps.get(d)) {
            if let Some(pad) = map.pad_for_note(note) {
                return Some(pad);
            }
        }
        self.pad_for_midi_note(note)
    }
}

pub struct Achievement {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
}

pub const ACHIEVEMENTS: &[Achievement] = &[
    Achievement { id: "primera", title: "Primera lección", desc: "Completa tu primera lección." },
    Achievement { id: "keys", title: "Manos al piano", desc: "Completa una lección de Keys." },
    Achievement { id: "pads", title: "Dedos de batería", desc: "Completa una lección de Pads." },
    Achievement { id: "tres-estrellas", title: "Perfección", desc: "Consigue 3 estrellas en una lección." },
    Achievement { id: "combo-20", title: "Combo x20", desc: "Encadena 20 aciertos seguidos." },
    Achievement { id: "cinco", title: "Constancia", desc: "Completa 5 lecciones." },
    Achievement { id: "xp-1000", title: "Nivel en serio", desc: "Acumula 1000 XP." },
    Achievement { id: "racha-3", title: "Tres días seguidos", desc: "Mantén una racha de 3 días." },
    Achievement { id: "objetivo-diario", title: "Objetivo diario", desc: "Cumple tu objetivo diario de práctica." },
    Achievement { id: "objetivo-semanal", title: "Semana cumplida", desc: "Objetivo diario en 3 días de la misma semana." },
    Achievement { id: "minutos-30", title: "Media hora de vuelo", desc: "Acumula 30 minutos de práctica." },
    Achievement { id: "practica", title: "Modo Práctica", desc: "Termina una sesión en modo Práctica." },
    Achievement { id: "wait", title: "Sin prisa", desc: "Completa una lección con Wait Mode." },
    Achievement { id: "auto-bpm", title: "Auto BPM al objetivo", desc: "Llega al BPM objetivo con Auto BPM." },
    Achievement { id: "curso", title: "Curso completado", desc: "Completa todas las lecciones de un curso." },
    Achievement { id: "estrella-plata", title: "Estrella Ritmia Plata", desc: "Alcanza el rango Estrella Ritmia Plata." },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nivel_y_progreso() {
        let mut p = Profile::default();
        assert_eq!(p.level(), 1);
        p.xp = 750;
        assert_eq!(p.level(), 2);
        assert!((p.level_progress() - 0.5).abs() < 0.001);
    }

    #[test]
    fn mapeo_pads_por_defecto() {
        let p = Profile::default();
        assert_eq!(p.pad_for_midi_note(36), Some(0));
        assert_eq!(p.pad_for_midi_note(51), Some(15));
        assert_eq!(p.pad_for_midi_note(60), None);
    }

    #[test]
    fn perfil_roundtrip_json() {
        let mut p = Profile::default();
        p.xp = 123;
        p.stars.insert("keys-01".into(), 3);
        let text = serde_json::to_string(&p).unwrap();
        let q: Profile = serde_json::from_str(&text).unwrap();
        assert_eq!(q.xp, 123);
        assert_eq!(q.stars.get("keys-01"), Some(&3));
    }

    #[test]
    fn perfil_v2_carga_sin_campos_nuevos() {
        // JSON tal y como lo guardaba la v2.0.0: sin device_maps ni offsets
        // por dispositivo. Debe cargar con los valores por defecto.
        let json = r#"{
            "xp": 500, "stars": {"keys-01": 3}, "best_score": {},
            "achievements": ["primera"], "last_day": 20000, "streak": 2,
            "pad_map": [36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51],
            "settings": {"midi_port": "MPK mini", "offset_ms": 25.0,
                         "volume": 0.8, "muted": false, "metronome": true},
            "lessons_completed": 3
        }"#;
        let p: Profile = serde_json::from_str(json).expect("perfil v2.0.0");
        assert_eq!(p.xp, 500);
        assert!(p.device_maps.is_empty());
        assert!(p.settings.device_offsets.is_empty());
        // El offset histórico sigue aplicando a todo hasta calibrar.
        assert_eq!(p.settings.offset_for_device(Some("MPK mini")), 25.0);
        assert_eq!(p.settings.offset_for_keyboard(), 25.0);
    }

    #[test]
    fn offsets_por_dispositivo_y_teclado() {
        let mut p = Profile::default();
        p.settings.set_device_offset("Launchpad Mini", 42.0);
        p.settings.set_keyboard_offset(12.0);
        assert_eq!(p.settings.offset_for_device(Some("Launchpad Mini")), 42.0);
        assert_eq!(p.settings.offset_for_device(Some("Otro")), 12.0);
        assert_eq!(p.settings.offset_for_keyboard(), 12.0);
        // Roundtrip con asignación guardada por dispositivo.
        let det = crate::device::detect("MPK mini mk3");
        p.device_maps.insert("MPK mini mk3".into(), det.assignment);
        let text = serde_json::to_string(&p).unwrap();
        let q: Profile = serde_json::from_str(&text).unwrap();
        assert_eq!(q.pad_for_device_note(Some("MPK mini mk3"), 36), Some(12));
        assert_eq!(q.settings.offset_for_device(Some("Launchpad Mini")), 42.0);
    }
}
