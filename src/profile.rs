//! Perfil persistente en JSON dentro de la carpeta de datos del usuario
//! (nunca junto al ejecutable: sobrevive a las actualizaciones).

use crate::device::DeviceAssignment;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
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

fn default_pad_map() -> [Option<u8>; 16] {
    let mut pad_map = [None; 16];
    for (i, p) in pad_map.iter_mut().enumerate() {
        *p = Some(36 + i as u8);
    }
    pad_map
}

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
#[serde(default)]
pub struct Profile {
    pub xp: u64,
    pub stars: HashMap<String, u8>,
    pub best_score: HashMap<String, u32>,
    pub achievements: Vec<String>,
    /// Día (días desde epoch, hora peninsular aprox.) de la última sesión.
    pub last_day: i64,
    pub streak: u32,
    /// Nota MIDI asignada a cada pad (learn). None = sin asignar.
    #[serde(default = "default_pad_map")]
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
    /// Onboarding de primera vez completado o saltado. Los perfiles con
    /// progreso anterior a esta función nunca lo ven (ver needs_onboarding).
    #[serde(default)]
    pub onboarding_done: bool,
    /// Nivel declarado en el onboarding («principiante», «algo», «toco»).
    #[serde(default)]
    pub onboarding_level: Option<String>,
    /// Géneros de interés elegidos en el onboarding.
    #[serde(default)]
    pub onboarding_interests: Vec<String>,
    /// Protecciones de racha guardadas (máx. 3): cubren un día sin tocar.
    #[serde(default)]
    pub streak_protections: u32,
    /// Semana (día de inicio) en la que se ganó la última protección:
    /// una por semana cumpliendo el reto semanal.
    #[serde(default)]
    pub protection_week: i64,
}

impl Default for Profile {
    fn default() -> Self {
        // Asignación típica de controladores: notas 36..51.
        let pad_map = default_pad_map();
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
            onboarding_done: false,
            onboarding_level: None,
            onboarding_interests: Vec::new(),
            streak_protections: 0,
            protection_week: 0,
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

/// Día actual como días desde epoch en hora peninsular (CET/CEST).
/// Antes era UTC+1 fijo: en verano el día cambiaba a las 02:00 locales y
/// la práctica de madrugada contaba para el día anterior (racha/objetivo).
pub fn today() -> i64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    today_at(secs)
}

/// Domingo de la semana que contiene `day` (días desde epoch, jueves=3).
fn sunday_of_week(day: i64) -> i64 {
    day + (6 - (day + 3).rem_euclid(7))
}

/// Último domingo de un mes (días desde epoch).
fn last_sunday(year: i64, month: u32) -> i64 {
    let first_next = crate::logic::days_from_civil(
        if month == 12 { year + 1 } else { year },
        if month == 12 { 1 } else { month + 1 },
        1,
    );
    sunday_of_week(first_next - 7)
}

/// Día peninsular para un instante Unix: CEST (UTC+2) desde el último
/// domingo de marzo a las 01:00 UTC hasta el último de octubre a la 01:00 UTC.
pub fn today_at(secs: i64) -> i64 {
    let utc_day = secs.div_euclid(86_400);
    let (year, _, _) = crate::logic::civil_from_days(utc_day);
    let dst_start = last_sunday(year, 3) * 86_400 + 3600;
    let dst_end = last_sunday(year, 10) * 86_400 + 3600;
    let offset = if secs >= dst_start && secs < dst_end { 7200 } else { 3600 };
    (secs + offset).div_euclid(86_400)
}

/// Parsea un perfil tolerando campos ausentes (v1/v2) y recortando
/// valores imposibles. None solo si el JSON no es un objeto perfil.
pub fn parse_profile(text: &str) -> Option<Profile> {
    let mut p: Profile = serde_json::from_str(text).ok()?;
    p.sanitize();
    Some(p)
}

impl Profile {
    pub fn load() -> Self {
        match std::fs::read_to_string(profile_path()) {
            Ok(text) => match parse_profile(&text) {
                Some(p) => p,
                None => {
                    // No se pisa el archivo ilegible sin guardar copia:
                    // el siguiente save() lo sobrescribiría y se perdería
                    // cualquier progreso recuperable a mano.
                    let backup = data_dir().join("profile.json.corrupto");
                    if !backup.exists() {
                        let _ = std::fs::copy(profile_path(), &backup);
                    }
                    log_line("perfil ilegible, empiezo de cero (copia en profile.json.corrupto)");
                    Profile::default()
                }
            },
            Err(_) => Profile::default(),
        }
    }

    /// Recorta valores imposibles de un perfil editado/corrupto para que
    /// no rompan la UI (subdivisión 0 o 255 = avalancha de clics, objetivo
    /// 0 = cumplido siempre, volumen NaN, estrellas >3, tema inexistente…).
    pub fn sanitize(&mut self) {
        let st = &mut self.settings;
        let finite_or = |v: f32, d: f32| if v.is_finite() { v } else { d };
        st.offset_ms = finite_or(st.offset_ms, 0.0).clamp(-200.0, 200.0);
        st.volume = finite_or(st.volume, 0.8).clamp(0.0, 1.0);
        st.music_volume = finite_or(st.music_volume, 0.7).clamp(0.0, 1.0);
        st.daily_goal_min = finite_or(st.daily_goal_min, 5.0);
        if st.daily_goal_min < 1.0 {
            st.daily_goal_min = 5.0;
        }
        st.daily_goal_min = st.daily_goal_min.min(60.0);
        if !(1..=4).contains(&st.metronome_subdiv) {
            st.metronome_subdiv = 1;
        }
        if st.metronome_sound > 3 {
            st.metronome_sound = 0;
        }
        st.device_offsets.retain(|_, v| v.is_finite());
        for v in st.device_offsets.values_mut() {
            *v = v.clamp(-200.0, 200.0);
        }
        if let Some(v) = st.keyboard_offset_ms {
            st.keyboard_offset_ms = if v.is_finite() { Some(v.clamp(-200.0, 200.0)) } else { None };
        }
        for v in self.stars.values_mut().chain(self.step_stars.values_mut()) {
            *v = (*v).min(3);
        }
        if self.theme > 5 {
            self.theme = 0;
        }
        // Pads duplicados: la misma nota en dos pads haría que uno nunca
        // sonara (pad_for_midi_note devuelve el primero).
        let mut seen = [false; 128];
        for p in self.pad_map.iter_mut() {
            if let Some(n) = *p {
                if seen[n as usize] {
                    *p = None;
                } else {
                    seen[n as usize] = true;
                }
            }
        }
        self.streak_protections = self.streak_protections.min(3);
        self.onboarding_interests.retain(|g| !g.trim().is_empty() && g.len() <= 32);
        self.onboarding_interests.sort();
        self.onboarding_interests.dedup();
        self.onboarding_interests.truncate(12);
        if let Some(level) = &self.onboarding_level {
            if level.len() > 32 {
                self.onboarding_level = None;
            }
        }
        self.completed_lessons.sort();
        self.completed_lessons.dedup();
        self.achievements.sort();
        self.achievements.dedup();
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
        // last_day en el futuro (reloj cambiado / viaje) no borra la racha.
        if self.last_day >= t - 1 {
            self.streak
        } else {
            0
        }
    }

    /// ¿Toca enseñar el onboarding? Solo a perfiles nuevos de verdad:
    /// un perfil viejo con progreso (aunque no tenga el campo, porque
    /// se creó antes de esta función) entra directo, sin bloquear.
    pub fn needs_onboarding(&self) -> bool {
        if self.onboarding_done {
            return false;
        }
        let fresh = self.xp == 0
            && self.lessons_completed == 0
            && self.stars.is_empty()
            && self.completed_lessons.is_empty()
            && self.practice_secs.values().all(|v| *v == 0)
            && self.achievements.is_empty();
        fresh
    }

    /// Marca actividad de hoy y actualiza la racha.
    pub fn touch_day(&mut self) {
        let t = today();
        if self.last_day > t {
            // Reloj hacia atrás: no se resetea la racha ni se retrocede.
            if self.streak == 0 {
                self.streak = 1;
            }
            return;
        }
        if self.last_day == t {
            if self.streak == 0 {
                self.streak = 1;
            }
        } else if self.last_day == t - 1 {
            self.streak += 1;
        } else if self.last_day == t - 2 && self.streak > 0 && self.streak_protections > 0 {
            // Un día sin tocar cubierto por una protección guardada:
            // la racha sigue como si ayer se hubiera practicado.
            self.streak_protections -= 1;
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
            let e = self.practice_secs.entry(today().to_string()).or_insert(0);
            *e = e.saturating_add(secs);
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
    fn perfil_v1_parcial_no_se_pierde_entero() {
        // v1 sin campos posteriores y settings incompletos: antes el
        // parseo fallaba y se empezaba de cero perdiendo XP/estrellas.
        let json = r#"{"xp": 900, "stars": {"keys-01": 2},
                       "settings": {"volume": 0.5}}"#;
        let p = parse_profile(json).expect("perfil parcial");
        assert_eq!(p.xp, 900);
        assert_eq!(p.stars.get("keys-01"), Some(&2));
        assert_eq!(p.settings.volume, 0.5);
        assert_eq!(p.pad_for_midi_note(36), Some(0));
        assert!(parse_profile("esto no es json").is_none());
        assert!(parse_profile("[1,2,3]").is_none());
    }

    #[test]
    fn perfil_corrupto_se_recorta() {
        let json = r#"{"xp": 10, "theme": 99,
            "stars": {"keys-01": 9},
            "pad_map": [36,36,38,null,null,null,null,null,null,null,null,null,null,null,null,null],
            "settings": {"volume": 7.0, "daily_goal_min": 0.0,
                         "metronome_subdiv": 255, "metronome_sound": 42,
                         "offset_ms": 9999.0}}"#;
        let p = parse_profile(json).expect("perfil recortable");
        assert_eq!(p.theme, 0);
        assert_eq!(p.stars.get("keys-01"), Some(&3));
        assert_eq!(p.pad_map[0], Some(36));
        assert_eq!(p.pad_map[1], None, "pad duplicado anulado");
        assert_eq!(p.settings.volume, 1.0);
        assert_eq!(p.settings.daily_goal_min, 5.0);
        assert_eq!(p.settings.metronome_subdiv, 1);
        assert_eq!(p.settings.metronome_sound, 0);
        assert_eq!(p.settings.offset_ms, 200.0);
    }

    #[test]
    fn hoy_respeta_horario_de_verano_peninsular() {
        // 2026-07-15 22:30 UTC = 2026-07-16 00:30 CEST: ya es día 16.
        let secs = crate::logic::days_from_civil(2026, 7, 15) * 86_400 + 22 * 3600 + 1800;
        assert_eq!(today_at(secs), crate::logic::days_from_civil(2026, 7, 16));
        // Invierno: 2026-01-15 22:30 UTC = 23:30 CET, sigue siendo 15.
        let secs = crate::logic::days_from_civil(2026, 1, 15) * 86_400 + 22 * 3600 + 1800;
        assert_eq!(today_at(secs), crate::logic::days_from_civil(2026, 1, 15));
        // 23:30 UTC en invierno = 00:30 CET del 16.
        let secs = crate::logic::days_from_civil(2026, 1, 15) * 86_400 + 23 * 3600 + 1800;
        assert_eq!(today_at(secs), crate::logic::days_from_civil(2026, 1, 16));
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

    #[test]
    fn onboarding_solo_para_perfiles_nuevos() {
        // Perfil recién creado: sí.
        let p = Profile::default();
        assert!(p.needs_onboarding());
        // Perfil viejo con progreso y sin el campo (JSON anterior a la
        // función): no se bloquea con el onboarding.
        let json = r#"{"xp": 900, "stars": {"keys-01": 2},
                       "settings": {"volume": 0.5}}"#;
        let viejo = parse_profile(json).expect("perfil viejo");
        assert!(!viejo.needs_onboarding(), "perfil con progreso no ve onboarding");
        // Completado o saltado: no vuelve.
        let mut p = Profile::default();
        p.onboarding_done = true;
        assert!(!p.needs_onboarding());
        // Roundtrip de nivel e intereses.
        let mut p = Profile::default();
        p.onboarding_done = true;
        p.onboarding_level = Some("principiante".into());
        p.onboarding_interests = vec!["funk".into(), "pop".into()];
        let text = serde_json::to_string(&p).unwrap();
        let q: Profile = serde_json::from_str(&text).unwrap();
        assert!(q.onboarding_done);
        assert_eq!(q.onboarding_level.as_deref(), Some("principiante"));
        assert_eq!(q.onboarding_interests.len(), 2);
    }

    #[test]
    fn proteccion_de_racha_cubre_un_dia() {
        let mut p = Profile::default();
        p.streak = 5;
        p.last_day = today() - 2;
        p.streak_protections = 1;
        p.touch_day();
        assert_eq!(p.streak, 6, "la protección mantiene la racha");
        assert_eq!(p.streak_protections, 0, "se consume una");
        // Sin protección, un día perdido reinicia.
        let mut p = Profile::default();
        p.streak = 5;
        p.last_day = today() - 2;
        p.touch_day();
        assert_eq!(p.streak, 1);
        // Dos días perdidos no los cubre una protección.
        let mut p = Profile::default();
        p.streak = 5;
        p.last_day = today() - 3;
        p.streak_protections = 2;
        p.touch_day();
        assert_eq!(p.streak, 1);
        assert_eq!(p.streak_protections, 2);
    }
}
