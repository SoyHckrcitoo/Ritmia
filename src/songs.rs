//! «Mis canciones» de Ritmia: importar MIDI/audio, enlaces de Spotify/YouTube
//! (solo embed oficial + oEmbed, SIN descargar ni ripear nada), grabación por
//! toques (tap recording) y persistencia en `data_dir()/songs.json`.
//!
//! ## Integración (coordinador)
//! 1. Añadir a `main.rs`: `mod songs;`
//! 2. Flujo MIDI: [`parse_midi_file`] → enseñar `MidiFile::tracks`
//!    (nombre/notas/rango/`suggested_mode()`) → [`chart_from_midi`].
//! 3. Flujo audio: [`decode_audio_file`] (WAV/MP3/OGG/FLAC/M4A/AAC) → [`analyze_audio`].
//!    El chart automático es aproximado: decirlo en la UI.
//! 4. Flujo enlace: [`parse_link`] → reproducir con `embed_url` en el
//!    reproductor oficial de la plataforma y grabar con [`TapRecorder`]
//!    mientras suena; título/autor/miniatura con [`fetch_oembed`]
//!    (o [`parse_oembed_json`] si la petición se hace fuera).
//! 5. Guardar: [`SongLibrary::load`] / `add` / `save`; jugar con
//!    `entry.chart.to_events()` (eventos compatibles con `lessons::Event`)
//!    y `entry.tempo_bpm`.
//!
//! Parser SMF y decodificador WAV a mano; MP3/OGG/FLAC/M4A/AAC con symphonia
//! (Rust puro, sin dependencias de sistema). oEmbed usa `ureq`.

use crate::lessons::{Event, Mode, KEYS_HIGH, KEYS_LOW};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Tipos básicos del chart
// ---------------------------------------------------------------------------

/// Modo serializable (el `lessons::Mode` no lleva serde).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum SongMode {
    Keys,
    Pads,
}

impl SongMode {
    pub fn label(self) -> &'static str {
        match self {
            SongMode::Keys => "Keys",
            SongMode::Pads => "Pads",
        }
    }
    pub fn to_mode(self) -> Mode {
        match self {
            SongMode::Keys => Mode::Keys,
            SongMode::Pads => Mode::Pads,
        }
    }
    pub fn from_mode(m: Mode) -> Self {
        match m {
            Mode::Keys => SongMode::Keys,
            Mode::Pads => SongMode::Pads,
        }
    }
}

/// Densidad del chart generado.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ChartDifficulty {
    /// Cuantiza a corchea y deja como mucho 2 notas por hueco (las fuertes).
    Facil,
    /// Cuantiza a semicorchea, hasta 4 notas por hueco.
    Normal,
    /// Sin cuantizar ni filtrar (solo deduplica).
    Completo,
}

impl ChartDifficulty {
    pub fn label(self) -> &'static str {
        match self {
            ChartDifficulty::Facil => "Fácil",
            ChartDifficulty::Normal => "Normal",
            ChartDifficulty::Completo => "Completo",
        }
    }
    /// Rejilla de cuantización en beats (None = sin cuantizar).
    pub fn grid_beats(self) -> Option<f32> {
        match self {
            ChartDifficulty::Facil => Some(0.5),
            ChartDifficulty::Normal => Some(0.25),
            ChartDifficulty::Completo => None,
        }
    }
    fn max_per_slot(self) -> usize {
        match self {
            ChartDifficulty::Facil => 2,
            ChartDifficulty::Normal => 4,
            ChartDifficulty::Completo => usize::MAX,
        }
    }
}

/// Un golpe del chart. `target`: nota MIDI 48..=71 (Keys) o pad 0..15 (Pads),
/// igual que `lessons::Event`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChartEvent {
    pub beat: f32,
    pub target: u8,
    /// 1..=127 (para filtrar por densidad y pintar intensidad).
    #[serde(default = "default_velocity")]
    pub velocity: u8,
    #[serde(default)]
    pub duration_beats: f32,
}

fn default_velocity() -> u8 {
    100
}

/// Chart jugable de una canción, con su tempo.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Chart {
    pub mode: SongMode,
    pub bpm: f32,
    #[serde(default = "default_beats_per_bar")]
    pub beats_per_bar: u8,
    /// Ordenados por beat.
    pub events: Vec<ChartEvent>,
}

fn default_beats_per_bar() -> u8 {
    4
}

/// BPM jugable: un tempo corrupto (1 µs/negra en un MIDI, JSON tocado)
/// no debe convertir la canción en un parpadeo ni en horas de espera.
pub fn sane_bpm(bpm: f32) -> f32 {
    if bpm.is_finite() && bpm > 0.0 {
        bpm.clamp(20.0, 400.0)
    } else {
        120.0
    }
}

impl Chart {
    pub fn new(mode: SongMode, bpm: f32, beats_per_bar: u8, mut events: Vec<ChartEvent>) -> Self {
        events.retain(|e| e.beat.is_finite() && (0.0..=10_000_000.0).contains(&e.beat));
        for e in &mut events {
            // Targets fuera de rango (JSON corrupto, tap de nota grave):
            // Keys se pliega por octavas y Pads se envuelve a 0..15,
            // en vez de dejar golpes imposibles de acertar.
            e.target = match mode {
                SongMode::Keys => fold_to_keys(e.target as i32),
                SongMode::Pads => e.target % 16,
            };
            e.velocity = e.velocity.clamp(1, 127);
            if !e.duration_beats.is_finite() || e.duration_beats < 0.0 {
                e.duration_beats = 0.0;
            }
        }
        events.sort_by(|a, b| a.beat.partial_cmp(&b.beat).unwrap_or(std::cmp::Ordering::Equal));
        Chart { mode, bpm: sane_bpm(bpm), beats_per_bar: beats_per_bar.max(1), events }
    }

    /// Eventos compatibles con el motor de lecciones actual.
    pub fn to_events(&self) -> Vec<Event> {
        self.events.iter().map(|e| Event { beat: e.beat, target: e.target }).collect()
    }

    pub fn total_beats(&self) -> f32 {
        self.events.iter().map(|e| e.beat + e.duration_beats).fold(0.0, f32::max) + 2.0
    }

    pub fn duration_secs(&self) -> f32 {
        self.total_beats() * 60.0 / sane_bpm(self.bpm)
    }
}

/// Cuantiza + filtra por densidad según dificultad y deduplica
/// (mismo hueco + mismo target: se queda la velocidad mayor).
fn apply_difficulty(mut events: Vec<ChartEvent>, difficulty: ChartDifficulty) -> Vec<ChartEvent> {
    if let Some(grid) = difficulty.grid_beats() {
        for e in &mut events {
            e.beat = (e.beat / grid).round() * grid;
        }
    }
    events.sort_by(|a, b| {
        a.beat
            .partial_cmp(&b.beat)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.velocity.cmp(&a.velocity))
    });
    let max = difficulty.max_per_slot();
    let mut out: Vec<ChartEvent> = Vec::with_capacity(events.len());
    let mut slot_beat = f32::NAN;
    let mut in_slot = 0usize;
    // Targets ya vistos en el hueco actual: buscarlos recorriendo `out`
    // por cada evento era cuadrático con acordes/archivos enormes.
    let mut slot_targets: std::collections::HashSet<u8> = std::collections::HashSet::new();
    for e in events {
        if (e.beat - slot_beat).abs() > 1e-4 {
            slot_beat = e.beat;
            in_slot = 0;
            slot_targets.clear();
        }
        if !slot_targets.insert(e.target) {
            continue; // duplicado en el hueco
        }
        if in_slot >= max {
            continue;
        }
        in_slot += 1;
        out.push(e);
    }
    out.sort_by(|a, b| a.beat.partial_cmp(&b.beat).unwrap_or(std::cmp::Ordering::Equal));
    out
}

// ---------------------------------------------------------------------------
// MIDI (SMF formatos 0 y 1, parser a mano)
// ---------------------------------------------------------------------------

/// Una nota MIDI ya convertida a beats/segundos con el mapa de tempo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MidiNote {
    pub beat: f32,
    pub seconds: f32,
    pub note: u8,
    pub velocity: u8,
    /// Canal 0..15 (9 = percusión GM, «canal 10»).
    pub channel: u8,
    pub duration_beats: f32,
}

/// Pista del archivo, para que el usuario elija cuál jugar.
#[derive(Clone, Debug)]
pub struct MidiTrackInfo {
    pub index: usize,
    pub name: String,
    pub channels: Vec<u8>,
    pub notes: Vec<MidiNote>,
    pub min_note: Option<u8>,
    pub max_note: Option<u8>,
    /// Mayoría de notas en el canal de percusión (9).
    pub is_percussion: bool,
}

impl MidiTrackInfo {
    pub fn note_count(&self) -> usize {
        self.notes.len()
    }
    pub fn suggested_mode(&self) -> SongMode {
        if self.is_percussion {
            SongMode::Pads
        } else {
            SongMode::Keys
        }
    }
}

/// Archivo MIDI parseado.
#[derive(Clone, Debug)]
pub struct MidiFile {
    pub format: u16,
    pub ticks_per_beat: u16,
    /// Tempo principal (el que más dura; 120 si el archivo no trae tempo).
    pub bpm: f32,
    pub time_signature: (u8, u8),
    pub tracks: Vec<MidiTrackInfo>,
    pub duration_beats: f32,
    pub duration_secs: f32,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if n > self.data.len().saturating_sub(self.pos) {
            return Err("Archivo MIDI truncado o corrupto.".into());
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16be(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32be(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn vlq(&mut self) -> Result<u32, String> {
        // En SMF un VLQ son como mucho 4 bytes (28 bits). Aceptar un 5º
        // desbordaba el u32: panic en debug, delta absurdo en release.
        let mut value: u32 = 0;
        for _ in 0..4 {
            let b = self.u8()?;
            value = (value << 7) | (b & 0x7f) as u32;
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("Archivo MIDI corrupto (número variable demasiado largo).".into())
    }
    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
}

/// Parsea un MIDI estándar (SMF formato 0/1) desde bytes.
pub fn parse_midi(data: &[u8]) -> Result<MidiFile, String> {
    let mut r = Reader { data, pos: 0 };
    if r.take(4)? != b"MThd" {
        return Err("Eso no parece un archivo MIDI (.mid): falta la cabecera MThd.".into());
    }
    let header_len = r.u32be()? as usize;
    if header_len < 6 {
        return Err("Cabecera MIDI inválida.".into());
    }
    let format = r.u16be()?;
    let n_tracks = r.u16be()? as usize;
    let division = r.u16be()?;
    if header_len > 6 {
        r.take(header_len - 6)?;
    }
    if format > 1 {
        return Err(format!("Formato MIDI {format} no soportado (solo 0 y 1)."));
    }
    if division & 0x8000 != 0 {
        return Err("MIDI con división SMPTE no soportado todavía.".into());
    }
    if division == 0 {
        return Err("MIDI corrupto: división de tiempo a cero.".into());
    }
    let ticks_per_beat = division;

    // Primera pasada: eventos crudos por pista + tempo/firma globales.
    struct RawNote {
        tick: u64,
        note: u8,
        velocity: u8,
        channel: u8,
        end_tick: u64,
    }
    let mut raw_tracks: Vec<(String, Vec<RawNote>)> = Vec::new();
    let mut tempo_map: Vec<(u64, u32)> = vec![(0, 500_000)]; // µs por negra
    let mut time_signature = (4u8, 4u8);
    let mut max_tick: u64 = 0;

    for _ in 0..n_tracks {
        // Saltar chunks desconocidos hasta el MTrk.
        loop {
            if r.remaining() < 8 {
                return Err("Archivo MIDI truncado: faltan pistas.".into());
            }
            let kind = r.take(4)?.to_vec();
            let len = r.u32be()? as usize;
            if &kind == b"MTrk" {
                let end = r.pos + len;
                if end > data.len() {
                    return Err("Archivo MIDI truncado en una pista.".into());
                }
                let mut tick: u64 = 0;
                let mut running: Option<u8> = None;
                let mut name = String::new();
                // (canal, nota) -> cola FIFO de (tick, velocidad)
                let mut open: std::collections::HashMap<
                    (u8, u8),
                    std::collections::VecDeque<(u64, u8)>,
                > = std::collections::HashMap::new();
                let mut notes: Vec<RawNote> = Vec::new();
                while r.pos < end {
                    tick += r.vlq()? as u64;
                    let mut status = r.u8()?;
                    if status & 0x80 == 0 {
                        // Running status: ese byte ya es el primer dato.
                        match running {
                            Some(s) => {
                                r.pos -= 1;
                                status = s;
                            }
                            None => return Err("MIDI corrupto: running status sin estado previo.".into()),
                        }
                    }
                    match status {
                        0xFF => {
                            running = None;
                            let meta = r.u8()?;
                            let mlen = r.vlq()? as usize;
                            let payload = r.take(mlen)?.to_vec();
                            match meta {
                                0x03 | 0x04 if name.is_empty() => {
                                    name = String::from_utf8_lossy(&payload)
                                        .trim()
                                        .chars()
                                        .take(120)
                                        .collect();
                                }
                                0x51 if payload.len() == 3 => {
                                    let us = ((payload[0] as u32) << 16)
                                        | ((payload[1] as u32) << 8)
                                        | payload[2] as u32;
                                    if us > 0 {
                                        tempo_map.push((tick, us));
                                    }
                                }
                                0x58 if payload.len() >= 2 => {
                                    time_signature = (payload[0].max(1), 1u8 << payload[1].min(5));
                                }
                                _ => {}
                            }
                        }
                        0xF0 | 0xF7 => {
                            running = None;
                            let slen = r.vlq()? as usize;
                            r.take(slen)?;
                        }
                        0x80..=0xEF => {
                            running = Some(status);
                            let channel = status & 0x0F;
                            let d1 = r.u8()? & 0x7F;
                            let d2 = if matches!(status & 0xF0, 0xC0 | 0xD0) { 0 } else { r.u8()? & 0x7F };
                            match status & 0xF0 {
                                0x90 if d2 > 0 => {
                                    open.entry((channel, d1)).or_default().push_back((tick, d2));
                                }
                                0x80 | 0x90 => {
                                    if let Some((start, vel)) = open
                                        .get_mut(&(channel, d1))
                                        .and_then(|q| q.pop_front())
                                    {
                                        notes.push(RawNote { tick: start, note: d1, velocity: vel, channel, end_tick: tick });
                                    }
                                }
                                _ => {}
                            }
                        }
                        _ => return Err(format!("MIDI corrupto: byte de estado {status:#04x} inesperado.")),
                    }
                }
                r.pos = end;
                for ((channel, note), queue) in open {
                    for (start, vel) in queue {
                        notes.push(RawNote { tick: start, note, velocity: vel, channel, end_tick: tick.max(start + 1) });
                    }
                }
                if notes.len() > MAX_MIDI_NOTES {
                    return Err(
                        "El MIDI tiene demasiadas notas para importarlo (¿archivo corrupto?)."
                            .into(),
                    );
                }
                max_tick = max_tick.max(tick);
                notes.sort_by_key(|n| n.tick);
                raw_tracks.push((name, notes));
                break;
            } else {
                r.take(len)?;
            }
        }
    }

    // Mapa de tempo: ordenado, último gana en el mismo tick.
    tempo_map.sort_by_key(|&(t, _)| t);
    tempo_map.dedup_by(|b, a| {
        if a.0 == b.0 {
            a.1 = b.1;
            true
        } else {
            false
        }
    });
    // Segmentos de tempo con segundos acumulados: convertir cada nota
    // recorriendo todo el mapa era cuadrático con muchos cambios de tempo.
    let mut tempo_segments: Vec<(u64, u32, f64)> = Vec::with_capacity(tempo_map.len());
    {
        let mut acc = 0.0f64;
        for i in 0..tempo_map.len() {
            let (t0, us) = tempo_map[i];
            tempo_segments.push((t0, us, acc));
            if let Some(&(t1, _)) = tempo_map.get(i + 1) {
                acc += (t1 - t0) as f64 / ticks_per_beat as f64 * (us as f64 / 1e6);
            }
        }
    }
    let tick_to_secs = |tick: u64| -> f64 {
        let idx = tempo_segments
            .partition_point(|&(t0, _, _)| t0 <= tick)
            .saturating_sub(1);
        let (t0, us, acc) = tempo_segments[idx];
        acc + (tick - t0) as f64 / ticks_per_beat as f64 * (us as f64 / 1e6)
    };
    // Tempo principal: el segmento más largo en ticks.
    let mut main_us = 500_000u32;
    let mut best_span = 0u64;
    for i in 0..tempo_map.len() {
        let (t0, us) = tempo_map[i];
        let t1 = tempo_map.get(i + 1).map(|&(t, _)| t).unwrap_or(max_tick.max(t0));
        if t1 - t0 >= best_span {
            best_span = t1 - t0;
            main_us = us;
        }
    }
    let bpm = sane_bpm(60_000_000.0 / main_us as f32);

    let mut tracks = Vec::new();
    for (index, (name, raw)) in raw_tracks.into_iter().enumerate() {
        let mut channels: Vec<u8> = raw.iter().map(|n| n.channel).collect();
        channels.sort_unstable();
        channels.dedup();
        let perc = raw.iter().filter(|n| n.channel == 9).count();
        let notes: Vec<MidiNote> = raw
            .iter()
            .map(|n| MidiNote {
                beat: n.tick as f32 / ticks_per_beat as f32,
                seconds: tick_to_secs(n.tick) as f32,
                note: n.note,
                velocity: n.velocity,
                channel: n.channel,
                duration_beats: (n.end_tick.saturating_sub(n.tick)) as f32 / ticks_per_beat as f32,
            })
            .collect();
        tracks.push(MidiTrackInfo {
            index,
            name: if name.is_empty() { format!("Pista {}", index + 1) } else { name },
            channels,
            min_note: notes.iter().map(|n| n.note).min(),
            max_note: notes.iter().map(|n| n.note).max(),
            is_percussion: !notes.is_empty() && perc * 2 >= notes.len(),
            notes,
        });
    }
    if tracks.iter().all(|t| t.notes.is_empty()) {
        return Err("El MIDI no tiene notas que tocar.".into());
    }
    Ok(MidiFile {
        format,
        ticks_per_beat,
        bpm,
        time_signature,
        tracks,
        duration_beats: max_tick as f32 / ticks_per_beat as f32,
        duration_secs: tick_to_secs(max_tick) as f32,
    })
}

/// Topes de importación: una canción MIDI normal pesa KB o pocos MB.
const MAX_MIDI_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_MIDI_NOTES: usize = 2_000_000;
const MAX_AUDIO_FILE_BYTES: u64 = 512 * 1024 * 1024;

/// Error de E/S en español para la UI (el detalle crudo va al log).
fn io_error_es(context: &str, path: &Path, e: &std::io::Error) -> String {
    crate::profile::log_line(&format!("mis canciones: {context} «{}»: {e}", path.display()));
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!("{context} «{}»: el archivo ya no está ahí.", path.display())
        }
        std::io::ErrorKind::PermissionDenied => {
            format!("{context} «{}»: sin permisos para leerlo.", path.display())
        }
        std::io::ErrorKind::StorageFull => {
            format!("{context} «{}»: no queda espacio en el disco.", path.display())
        }
        _ => format!("{context} «{}».", path.display()),
    }
}

fn check_file_size(path: &Path, max_bytes: u64, que: &str) -> Result<(), String> {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > max_bytes {
            return Err(format!(
                "«{}» es demasiado grande para importarlo como {que} ({} MB).",
                path.display(),
                meta.len() / (1024 * 1024)
            ));
        }
    }
    Ok(())
}

/// Lee y parsea un `.mid` de disco.
pub fn parse_midi_file(path: &Path) -> Result<MidiFile, String> {
    check_file_size(path, MAX_MIDI_FILE_BYTES, "MIDI")?;
    let data = std::fs::read(path).map_err(|e| io_error_es("No se pudo leer", path, &e))?;
    parse_midi(&data)
}

/// Mapa General MIDI de percusión → 16 pads de Ritmia.
/// Columnas: 0=kick, 1=snare, 2=hat, 3=clap; la fila es la variante.
pub fn gm_drum_to_pad(note: u8) -> u8 {
    // Mismo mapa que la asignación GM del dispositivo y que el fallback
    // de canal 10 (device::classify_gm_note): si no, el pad que tocas
    // no es el pad que pide el chart y cuentas como fallo.
    crate::device::pad_for_gm_note(note).unwrap_or(note % 16)
}

/// Pliega una nota al rango jugable Keys (48..=71) por octavas.
fn fold_to_keys(note: i32) -> u8 {
    let mut n = note;
    while n < KEYS_LOW as i32 {
        n += 12;
    }
    while n > KEYS_HIGH as i32 {
        n -= 12;
    }
    n as u8
}

/// Genera el chart de una pista MIDI.
/// `track: None` = la pista con más notas; `mode: None` = según contenido
/// (percusión→Pads, melódico→Keys). En Keys transpone por octavas para
/// centrar la melodía en C3..B4 y pliega lo que sobre.
pub fn chart_from_midi(
    midi: &MidiFile,
    track: Option<usize>,
    mode: Option<SongMode>,
    difficulty: ChartDifficulty,
) -> Result<Chart, String> {
    let info = match track {
        Some(i) => midi.tracks.get(i).ok_or_else(|| format!("La pista {i} no existe."))?,
        None => midi
            .tracks
            .iter()
            .max_by_key(|t| t.notes.len())
            .ok_or("El MIDI no tiene pistas.")?,
    };
    if info.notes.is_empty() {
        return Err(format!("La pista «{}» no tiene notas.", info.name));
    }
    let mode = mode.unwrap_or_else(|| info.suggested_mode());
    let events: Vec<ChartEvent> = match mode {
        SongMode::Pads => info
            .notes
            .iter()
            .map(|n| ChartEvent { beat: n.beat, target: gm_drum_to_pad(n.note), velocity: n.velocity.max(1), duration_beats: 0.0 })
            .collect(),
        SongMode::Keys => {
            // Desplazamiento por octavas según la mediana.
            let mut pitches: Vec<i32> = info.notes.iter().map(|n| n.note as i32).collect();
            pitches.sort_unstable();
            let median = pitches[pitches.len() / 2];
            let center = (KEYS_LOW as i32 + KEYS_HIGH as i32) / 2; // 59
            let shift = ((center - median) as f32 / 12.0).round() as i32 * 12;
            info.notes
                .iter()
                .map(|n| ChartEvent {
                    beat: n.beat,
                    target: fold_to_keys(n.note as i32 + shift),
                    velocity: n.velocity.max(1),
                    duration_beats: n.duration_beats,
                })
                .collect()
        }
    };
    let events = apply_difficulty(events, difficulty);
    if events.is_empty() {
        return Err("No quedó ninguna nota tras filtrar por dificultad.".into());
    }
    Ok(Chart::new(mode, midi.bpm, midi.time_signature.0, events))
}

// ---------------------------------------------------------------------------
// Audio: WAV a mano + análisis local (onsets, tempo, croma, bandas)
// ---------------------------------------------------------------------------

/// Audio decodificado, mezclado a mono en -1..=1.
#[derive(Clone, Debug)]
pub struct WavData {
    pub sample_rate: u32,
    pub channels: u16,
    /// Muestras mono (media de canales).
    pub samples: Vec<f32>,
}

impl WavData {
    pub fn duration_secs(&self) -> f32 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.samples.len() as f32 / self.sample_rate as f32
        }
    }
}

/// Decodifica WAV PCM 8/16/24/32 bits y float 32/64, mono o multicanal.
pub fn decode_wav(data: &[u8]) -> Result<WavData, String> {
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err("Eso no parece un archivo WAV.".into());
    }
    let mut fmt: Option<(u16, u16, u32, u16)> = None; // formato, canales, rate, bits
    let mut pcm: Option<&[u8]> = None;
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]) as usize;
        let start = pos + 8;
        let end = (start + size).min(data.len());
        match id {
            b"fmt " if end - start >= 16 => {
                let f = &data[start..end];
                let mut format = u16::from_le_bytes([f[0], f[1]]);
                let channels = u16::from_le_bytes([f[2], f[3]]);
                let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                let bits = u16::from_le_bytes([f[14], f[15]]);
                if format == 0xFFFE && f.len() >= 26 {
                    // WAVE_FORMAT_EXTENSIBLE: el formato real va en el GUID.
                    format = u16::from_le_bytes([f[24], f[25]]);
                }
                fmt = Some((format, channels, rate, bits));
            }
            b"data" => pcm = Some(&data[start..end]),
            _ => {}
        }
        pos = start + size + (size % 2);
    }
    let (format, channels, rate, bits) = fmt.ok_or("WAV sin bloque fmt: archivo dañado.")?;
    let pcm = pcm.ok_or("WAV sin datos de audio.")?;
    if channels == 0 || rate == 0 {
        return Err("WAV con canales o frecuencia inválidos.".into());
    }
    let bytes_per_sample = (bits as usize).div_ceil(8);
    if bytes_per_sample == 0 || pcm.len() < bytes_per_sample * channels as usize {
        return Err("WAV demasiado corto o dañado.".into());
    }
    let frames = pcm.len() / (bytes_per_sample * channels as usize);
    // Mismo tope que MP3/OGG/FLAC: sin él, un WAV de horas se
    // decodificaba entero a memoria antes de poder decir que no.
    if frames as f64 / rate as f64 > MAX_AUDIO_SECS as f64 {
        return Err("La canción dura más de 15 minutos: recórtala antes de importarla.".into());
    }
    let mut samples = Vec::with_capacity(frames);
    for frame in 0..frames {
        let mut sum = 0.0f32;
        for ch in 0..channels as usize {
            let i = (frame * channels as usize + ch) * bytes_per_sample;
            let b = &pcm[i..i + bytes_per_sample];
            let v = match (format, bits) {
                (1, 8) => (b[0] as f32 - 128.0) / 128.0,
                (1, 16) => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
                (1, 24) => {
                    let v = (b[0] as i32) | ((b[1] as i32) << 8) | ((b[2] as i32) << 16);
                    let v = if v & 0x0080_0000 != 0 { v - 0x0100_0000 } else { v };
                    v as f32 / 8_388_608.0
                }
                (1, 32) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
                (3, 32) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                (3, 64) => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
                _ => {
                    return Err(format!(
                        "WAV con formato {format} de {bits} bits no soportado; usa PCM 16 bits o float."
                    ))
                }
            };
            // Float corrupto puede traer NaN/infinito: a silencio, que
            // si no envenena el análisis y la reproducción.
            sum += if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
        }
        samples.push(sum / channels as f32);
    }
    Ok(WavData { sample_rate: rate, channels, samples })
}

/// Formatos de audio que el importador acepta de verdad.
pub const SUPPORTED_AUDIO_EXTS: &[&str] =
    &["wav", "mp3", "ogg", "oga", "flac", "m4a", "aac"];

/// Ruta pegada a mano, tolerante con lo que la gente pega de verdad:
/// comillas simples/dobles envolventes (copiar como ruta en Finder/
/// Explorador a veces las añade), `~/` inicial y URLs `file://` con
/// `%20` y demás escapes. Función pura salvo el directorio personal.
pub fn normalize_import_path(input: &str) -> PathBuf {
    normalize_import_path_with_home(input, dirs::home_dir().as_deref())
}

fn normalize_import_path_with_home(input: &str, home: Option<&Path>) -> PathBuf {
    let mut s = input.trim();
    // Comillas envolventes, también repetidas («"'/ruta'"»).
    loop {
        let stripped = s
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .or_else(|| s.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')));
        match stripped {
            Some(inner) => s = inner.trim(),
            None => break,
        }
    }
    if s.is_empty() {
        return PathBuf::new();
    }
    // URL file:// (el esquema puede venir en mayúsculas).
    if s.len() >= 7 && s[..7].eq_ignore_ascii_case("file://") {
        return PathBuf::from(decode_file_url(&s[7..]));
    }
    // ~/… y ~\… (y «~» a secas): al directorio personal.
    if s == "~" {
        if let Some(home) = home {
            return home.to_path_buf();
        }
    } else if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        if let Some(home) = home {
            return home.join(rest);
        }
    }
    PathBuf::from(s)
}

/// `file://` sin el esquema → ruta local: quita el host (`localhost` o
/// vacío), el fragmento/consulta y decodifica los `%XX` como UTF-8
/// (`%20` = espacio, `%C3%B3` = ó). Un `%` que no forma escape válido
/// se queda tal cual, y `+` es un más literal, no un espacio.
fn decode_file_url(rest: &str) -> String {
    // Host: lo que hay hasta la primera barra. file:///ruta → host vacío;
    // file://localhost/ruta → localhost. Otro host (recurso de red) se
    // conserva como //host/ruta, que es como lo entiende el sistema.
    let path = if let Some(after) = rest.strip_prefix('/') {
        format!("/{after}")
    } else {
        match rest.split_once('/') {
            Some((host, after)) if host.eq_ignore_ascii_case("localhost") => {
                format!("/{after}")
            }
            Some(_) => format!("//{rest}"),
            None => format!("/{rest}"),
        }
    };
    let path = path.split(['#', '?']).next().unwrap_or("");
    let bytes = path.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && (bytes[i + 1] as char).is_ascii_hexdigit()
            && (bytes[i + 2] as char).is_ascii_hexdigit()
        {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8_lossy(&out).into_owned();
    // file:///C:/Users/… en Windows es C:\Users\…: sobra la barra inicial
    // delante de la letra de unidad.
    let b = decoded.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        decoded[1..].to_string()
    } else {
        decoded
    }
}

/// Salida del selector nativo de archivos → ruta elegida. Solo se quita
/// el salto de línea final: la ruta puede llevar espacios y acentos, y
/// recortarla por los lados la rompería. Vacío = canceló.
pub fn picker_output_path(stdout: &str) -> Option<PathBuf> {
    let s = stdout.trim_end_matches(['\r', '\n']);
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

/// Lee un archivo de audio del usuario: WAV (decodificador propio) y
/// MP3/OGG(Vorbis)/FLAC/M4A/AAC con symphonia (Rust puro, sin
/// dependencias de sistema: compila igual en Linux, Windows-gnu y Mac).
/// El resto da un error claro en español, sin fingir soporte.
pub fn decode_audio_file(path: &Path) -> Result<WavData, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "wav" | "wave" => {
            check_file_size(path, MAX_AUDIO_FILE_BYTES, "audio")?;
            let data = std::fs::read(path).map_err(|e| io_error_es("No se pudo leer", path, &e))?;
            decode_wav(&data)
        }
        "mp3" | "ogg" | "oga" | "flac" | "m4a" | "aac" => decode_with_symphonia(path, &ext),
        "opus" | "wma" => Err(format!(
            "El formato .{ext} no está soportado. Convierte la canción a MP3, WAV, OGG, FLAC o M4A (o impórtala como MIDI) y vuelve a intentarlo."
        )),
        "" => Err("El archivo no tiene extensión; usa un .mp3, .m4a, .wav o un .mid.".into()),
        other => Err(format!(
            "Formato .{other} no soportado; usa MP3, WAV, OGG, FLAC, M4A o MIDI (.mid)."
        )),
    }
}

/// Tope de duración importable: protege la memoria (mono f32) y el tiempo
/// de análisis. Una canción normal dura mucho menos.
const MAX_AUDIO_SECS: f32 = 15.0 * 60.0;

fn decode_with_symphonia(path: &Path, ext: &str) -> Result<WavData, String> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error as SymError;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    check_file_size(path, MAX_AUDIO_FILE_BYTES, "audio")?;
    let file = std::fs::File::open(path).map_err(|e| io_error_es("No se pudo leer", path, &e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|_| {
            if ext == "ogg" || ext == "oga" {
                "No se pudo leer el .ogg: puede estar dañado o ser Opus (no soportado; usa Vorbis, MP3, WAV, FLAC o M4A).".to_string()
            } else {
                format!(
                    "No se pudo leer el archivo .{ext}: puede estar dañado o no ser {} de verdad.",
                    ext.to_uppercase()
                )
            }
        })?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or("El archivo no contiene una pista de audio.")?;
    let track_id = track.id;
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or("El archivo no contiene una pista de audio.")?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
        .map_err(|_| format!("Códec .{ext} no soportado en este archivo."))?;

    let mut mono: Vec<f32> = Vec::new();
    let mut sample_rate = 0u32;
    let mut channels = 0u16;
    let mut interleaved: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::IoError(_)) => break, // fin de archivo
            Err(_) => break,
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = buf.spec();
                sample_rate = spec.rate();
                channels = spec.channels().count() as u16;
                if sample_rate == 0 || channels == 0 {
                    continue;
                }
                interleaved.resize(buf.samples_interleaved(), 0.0);
                buf.copy_to_slice_interleaved(&mut interleaved);
                let ch = channels as usize;
                mono.reserve(interleaved.len() / ch);
                for frame in interleaved.chunks_exact(ch) {
                    let v = frame.iter().sum::<f32>() / ch as f32;
                    mono.push(if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 });
                }
                if mono.len() as f32 / sample_rate as f32 > MAX_AUDIO_SECS {
                    return Err(
                        "La canción dura más de 15 minutos: recórtala antes de importarla."
                            .into(),
                    );
                }
            }
            Err(SymError::DecodeError(_)) => continue, // paquete dañado: se salta
            Err(_) => break,
        }
    }
    if mono.is_empty() || sample_rate == 0 {
        return Err(format!(
            "No se pudo decodificar el audio .{ext}: archivo dañado o vacío."
        ));
    }
    Ok(WavData { sample_rate, channels: channels.max(1), samples: mono })
}

/// Resultado del análisis automático de audio. El chart es APROXIMADO:
/// onsets y tempo estimados localmente, sin IA ni servicios externos.
#[derive(Clone, Debug)]
pub struct AudioAnalysis {
    pub chart: Chart,
    pub bpm: f32,
    /// Desplazamiento del primer pulso estimado, en segundos.
    pub offset_secs: f32,
    pub onsets_secs: Vec<f32>,
    /// 0..1, fuerza relativa del pico de autocorrelación del tempo.
    pub tempo_confidence: f32,
}

const FFT_SIZE: usize = 1024;
const HOP: usize = 512;

/// FFT iterativa radix-2 (magnitudes), suficiente para flujo espectral.
fn fft_magnitudes(frame: &[f32]) -> Vec<f32> {
    let n = FFT_SIZE;
    let mut re = vec![0.0f32; n];
    let mut im = vec![0.0f32; n];
    for i in 0..n.min(frame.len()) {
        // Ventana de Hann.
        let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (n - 1) as f32).cos();
        re[i] = frame[i] * w;
    }
    // Bit-reversal.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -std::f32::consts::TAU / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for i in (0..n).step_by(len) {
            let (mut cwr, mut cwi) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (ur, ui) = (re[i + k], im[i + k]);
                let (vr, vi) = (re[i + k + len / 2], im[i + k + len / 2]);
                let tr = vr * cwr - vi * cwi;
                let ti = vr * cwi + vi * cwr;
                re[i + k] = ur + tr;
                im[i + k] = ui + ti;
                re[i + k + len / 2] = ur - tr;
                im[i + k + len / 2] = ui - ti;
                let nwr = cwr * wr - cwi * wi;
                cwi = cwr * wi + cwi * wr;
                cwr = nwr;
            }
        }
        len <<= 1;
    }
    (0..n / 2).map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt()).collect()
}

struct FrameInfo {
    flux: f32,
    low: f32,  // <150 Hz
    mid: f32,  // 150..2000 Hz
    high: f32, // >2000 Hz
    chroma: [f32; 12],
}

fn analyze_frames(wav: &WavData) -> Vec<FrameInfo> {
    let sr = wav.sample_rate as f32;
    let bin_hz = sr / FFT_SIZE as f32;
    let mut frames = Vec::new();
    // Previo a ceros: un golpe en el primer sample también es un onset.
    let mut prev: Option<Vec<f32>> = Some(vec![0.0; FFT_SIZE / 2]);
    let mut start = 0usize;
    while start + HOP <= wav.samples.len() {
        let end = (start + FFT_SIZE).min(wav.samples.len());
        let mags = fft_magnitudes(&wav.samples[start..end]);
        let mut info = FrameInfo { flux: 0.0, low: 0.0, mid: 0.0, high: 0.0, chroma: [0.0; 12] };
        for (bin, &m) in mags.iter().enumerate().skip(1) {
            let freq = bin as f32 * bin_hz;
            if freq < 150.0 {
                info.low += m;
            } else if freq < 2000.0 {
                info.mid += m;
            } else {
                info.high += m;
            }
            if (50.0..2000.0).contains(&freq) && m > 0.0 {
                let midi = 69.0 + 12.0 * (freq / 440.0).log2();
                let pc = (midi.round() as i32).rem_euclid(12) as usize;
                info.chroma[pc] += m;
            }
            if let Some(p) = &prev {
                let d = m - p[bin];
                if d > 0.0 {
                    info.flux += d;
                }
            }
        }
        prev = Some(mags);
        frames.push(info);
        start += HOP;
    }
    frames
}

/// Tempo por autocorrelación de la envolvente de onsets (60..=180 BPM).
fn estimate_tempo(flux: &[f32], hop_secs: f32) -> (f32, f32) {
    let mean = flux.iter().sum::<f32>() / flux.len().max(1) as f32;
    // Sobremuestreo ×4: el periodo real rara vez es un nº entero de frames
    // y sin esto el doble lag (mitad de tempo) alinea mejor por casualidad.
    let base: Vec<f32> = flux.iter().map(|f| (f - mean).max(0.0)).collect();
    let mut env = Vec::with_capacity(base.len() * 4);
    for i in 0..base.len() {
        let next = base.get(i + 1).copied().unwrap_or(base[i]);
        for k in 0..4 {
            env.push(base[i] + (next - base[i]) * k as f32 / 4.0);
        }
    }
    let hop_secs = hop_secs / 4.0;
    // Suavizado (media móvil ~3 frames): la altura del pico de flujo depende
    // de cómo caiga el golpe dentro de la ventana FFT y eso crea un falso
    // patrón de acentos a mitad de tempo si no se suaviza.
    let width = 12usize;
    let mut prefix = vec![0.0f32; env.len() + 1];
    for i in 0..env.len() {
        prefix[i + 1] = prefix[i] + env[i];
    }
    let env: Vec<f32> = (0..env.len())
        .map(|i| {
            let lo = i.saturating_sub(width / 2);
            let hi = (i + width / 2).min(env.len());
            (prefix[hi] - prefix[lo]) / (hi - lo) as f32
        })
        .collect();
    let min_lag = (60.0 / 180.0 / hop_secs).round() as usize;
    let max_lag = ((60.0 / 60.0 / hop_secs).round() as usize).min(env.len().saturating_sub(1));
    if max_lag <= min_lag || env.iter().all(|&v| v == 0.0) {
        return (120.0, 0.0);
    }
    let score = |lag: usize| -> f32 {
        let mut s = 0.0f32;
        for i in lag..env.len() {
            s += env[i] * env[i - lag];
        }
        s / (env.len() - lag) as f32
    };
    let mut best_lag = min_lag;
    let mut best = f32::MIN;
    let mut scores = Vec::new();
    for lag in min_lag..=max_lag {
        let s = score(lag);
        scores.push(s);
        if s > best {
            best = s;
            best_lag = lag;
        }
    }
    // Corrección de octava: la autocorrelación también pica en múltiplos del
    // periodo (mitad de tempo). El periodo real es el lag MÁS CORTO que
    // puntúa casi como el máximo.
    for lag in min_lag..=max_lag {
        if scores[lag - min_lag] >= best * 0.9 {
            best_lag = lag;
            best = scores[lag - min_lag];
            break;
        }
    }
    let avg = scores.iter().sum::<f32>() / scores.len() as f32;
    let confidence = if best > 0.0 { ((best - avg) / best).clamp(0.0, 1.0) } else { 0.0 };
    (60.0 / (best_lag as f32 * hop_secs), confidence)
}

/// Analiza un WAV y genera un chart aproximado sincronizado.
/// `sensitivity` 0..=1: más alto = más golpes (umbral de onset más bajo).
pub fn analyze_audio(
    wav: &WavData,
    mode: SongMode,
    difficulty: ChartDifficulty,
    sensitivity: f32,
) -> Result<AudioAnalysis, String> {
    if wav.duration_secs() < 1.0 {
        return Err("El audio dura menos de un segundo: no da para generar un chart.".into());
    }
    if wav.duration_secs() > MAX_AUDIO_SECS {
        return Err("La canción dura más de 15 minutos: recórtala antes de importarla.".into());
    }
    let frames = analyze_frames(wav);
    if frames.len() < 8 {
        return Err("Audio demasiado corto para analizar.".into());
    }
    let hop_secs = HOP as f32 / wav.sample_rate as f32;
    let flux: Vec<f32> = frames.iter().map(|f| f.flux).collect();
    let max_flux = flux.iter().cloned().fold(0.0f32, f32::max);
    if max_flux <= 0.0 {
        return Err("El audio parece silencio: no se detectan golpes.".into());
    }
    // Umbral adaptativo: media local + factor según sensibilidad.
    let sens = if sensitivity.is_finite() { sensitivity.clamp(0.0, 1.0) } else { 0.5 };
    let factor = 2.2 - 1.7 * sens; // 2.2 (pocos) .. 0.5 (muchos)
    let min_gap_frames = match difficulty {
        ChartDifficulty::Facil => (0.25 / hop_secs) as usize,
        ChartDifficulty::Normal => (0.15 / hop_secs) as usize,
        ChartDifficulty::Completo => (0.09 / hop_secs) as usize,
    }
    .max(1);
    let mut onset_frames: Vec<usize> = Vec::new();
    for i in 0..frames.len() - 1 {
        let lo = i.saturating_sub(16);
        let hi = (i + 16).min(frames.len());
        let local_mean = flux[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
        let threshold = local_mean * factor + max_flux * 0.02;
        if flux[i] > threshold && (i == 0 || flux[i] >= flux[i - 1]) && flux[i] >= flux[i + 1] {
            if onset_frames.last().map(|&p| i - p >= min_gap_frames).unwrap_or(true) {
                onset_frames.push(i);
            } else if let Some(&last) = onset_frames.last() {
                if flux[i] > flux[last] {
                    *onset_frames.last_mut().unwrap() = i;
                }
            }
        }
    }
    if onset_frames.len() < 2 {
        return Err("No se detectan golpes claros en el audio. Prueba a subir la sensibilidad.".into());
    }
    let (bpm, confidence) = estimate_tempo(&flux, hop_secs);
    let spb = 60.0 / bpm;
    let onsets_secs: Vec<f32> = onset_frames.iter().map(|&i| i as f32 * hop_secs).collect();
    // Fase: desplazamiento que mejor alinea los onsets con la rejilla.
    let mut best_offset = 0.0f32;
    let mut best_align = f32::MIN;
    for step in 0..50 {
        let offset = spb * step as f32 / 50.0;
        let mut align = 0.0f32;
        for &t in &onsets_secs {
            let phase = ((t - offset) / spb).fract().abs();
            let dist = phase.min(1.0 - phase);
            align += (0.25 - dist).max(0.0);
        }
        if align > best_align {
            best_align = align;
            best_offset = offset;
        }
    }
    // Si el primer onset cae antes del offset, la rejilla empieza antes:
    // se desplaza una negra hacia atrás para no perderlo.
    let mut offset = best_offset;
    while offset > onsets_secs[0] + 0.02 && offset >= spb {
        offset -= spb;
    }
    if offset > onsets_secs[0] + 0.02 {
        offset = onsets_secs[0];
    }

    let events: Vec<ChartEvent> = onset_frames
        .iter()
        .map(|&i| {
            let t = i as f32 * hop_secs;
            let beat = ((t - offset) / spb).max(0.0);
            let f = &frames[i];
            let velocity = (40.0 + 87.0 * (f.flux / max_flux)).clamp(1.0, 127.0) as u8;
            let target = match mode {
                SongMode::Keys => {
                    let pc = (0..12)
                        .max_by(|&a, &b| f.chroma[a].partial_cmp(&f.chroma[b]).unwrap_or(std::cmp::Ordering::Equal))
                        .unwrap_or(0) as u8;
                    // Octava según brillo: grave→C3.., agudo→C4...
                    let total = f.low + f.mid + f.high + 1e-6;
                    let base = if f.low / total > 0.55 { KEYS_LOW } else { 60 };
                    fold_to_keys(base as i32 + pc as i32)
                }
                SongMode::Pads => {
                    let total = f.low + f.mid + f.high + 1e-6;
                    let (lo, mi, hi) = (f.low / total, f.mid / total, f.high / total);
                    if lo >= mi && lo >= hi {
                        0 // grave → kick
                    } else if hi > 0.55 {
                        2 // ruido agudo → hat
                    } else if mi > 0.45 && hi > 0.25 {
                        3 // banda ancha media-aguda → clap
                    } else {
                        1 // medio → snare
                    }
                }
            };
            ChartEvent { beat, target, velocity, duration_beats: 0.0 }
        })
        .collect();
    let events = apply_difficulty(events, difficulty);
    if events.is_empty() {
        return Err("No quedó ningún golpe tras filtrar por dificultad.".into());
    }
    Ok(AudioAnalysis {
        chart: Chart::new(mode, bpm, 4, events),
        bpm,
        offset_secs: offset,
        onsets_secs,
        tempo_confidence: confidence,
    })
}

// ---------------------------------------------------------------------------
// Persistencia: «Mis canciones»
// ---------------------------------------------------------------------------

/// De dónde salió la canción.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum SongOrigin {
    ArchivoMidi,
    ArchivoAudio,
    LinkSpotify,
    LinkYouTube,
    /// Chart grabado a golpes (tap recording) con metrónomo.
    Grabada,
}

impl SongOrigin {
    pub fn label(self) -> &'static str {
        match self {
            SongOrigin::ArchivoMidi => "Archivo MIDI",
            SongOrigin::ArchivoAudio => "Archivo de audio",
            SongOrigin::LinkSpotify => "Spotify",
            SongOrigin::LinkYouTube => "YouTube",
            SongOrigin::Grabada => "Grabada a golpes",
        }
    }
}

/// Una canción guardada. `chart` puede ser None en enlaces aún sin grabar
/// (se crea con TapRecorder mientras suena el embed oficial).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SongEntry {
    pub id: String,
    pub title: String,
    pub origin: SongOrigin,
    /// Ruta local (archivo importado o copia en data_dir()/songs/).
    #[serde(default)]
    pub path: Option<String>,
    /// URL canónica del enlace (Spotify/YouTube).
    #[serde(default)]
    pub url: Option<String>,
    /// ID en la plataforma (track/vídeo).
    #[serde(default)]
    pub platform_id: Option<String>,
    #[serde(default)]
    pub chart: Option<Chart>,
    pub tempo_bpm: f32,
    pub mode: SongMode,
    /// Autor (oEmbed de Spotify/YouTube), si se conoce.
    #[serde(default)]
    pub author: Option<String>,
    /// Desfase de sincronía en ms: en audio, dónde cae el pulso 0 del
    /// chart dentro del archivo; en enlaces, ajuste manual del usuario
    /// (positivo = la música va por detrás del chart).
    #[serde(default)]
    pub offset_ms: f32,
    /// Segundos desde epoch.
    pub created_unix: u64,
    pub difficulty: ChartDifficulty,
}

impl SongEntry {
    pub fn new(title: impl Into<String>, origin: SongOrigin, mode: SongMode, tempo_bpm: f32) -> Self {
        SongEntry {
            id: new_song_id(),
            title: title.into(),
            origin,
            path: None,
            url: None,
            platform_id: None,
            chart: None,
            tempo_bpm: sane_bpm(tempo_bpm),
            mode,
            author: None,
            offset_ms: 0.0,
            created_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            difficulty: ChartDifficulty::Normal,
        }
    }
}

static ID_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn new_song_id() -> String {
    let n = ID_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("song-{now}-{n}")
}

/// `data_dir()/songs.json`
pub fn songs_path() -> PathBuf {
    crate::profile::data_dir().join("songs.json")
}

/// `data_dir()/songs/` — copias de archivos importados, si se decide copiar.
pub fn songs_files_dir() -> PathBuf {
    crate::profile::data_dir().join("songs")
}

/// Copia un archivo importado a `data_dir()/songs/` (nombre único) y
/// devuelve la ruta destino. Opcional: el coordinador decide si copiar o
/// guardar la ruta original en `SongEntry::path`.
pub fn copy_import_to_library(src: &Path) -> Result<PathBuf, String> {
    copy_import_to_dir(src, &songs_files_dir())
}

pub fn copy_import_to_dir(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| io_error_es("No se pudo crear la carpeta", dir, &e))?;
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "cancion".into());
    let ext_raw = src.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "dat".into());
    // Nombre seguro y con tope: un título larguísimo/raro no debe hacer
    // fallar la copia por límite del sistema de archivos.
    let safe: String = stem
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(80)
        .collect();
    let safe = if safe.trim_matches('_').is_empty() { "cancion".to_string() } else { safe };
    let ext: String = ext_raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(10)
        .collect();
    let ext = if ext.is_empty() { "dat".to_string() } else { ext };
    // create_new: dos importaciones a la vez con el mismo nombre no se
    // pisan (antes exists()+copy tenía carrera y una machacaba a otra,
    // dejando dos entradas apuntando al mismo archivo).
    for n in 0..1000 {
        let dest = if n == 0 {
            dir.join(format!("{safe}.{ext}"))
        } else {
            dir.join(format!("{safe}-{n}.{ext}"))
        };
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&dest) {
            Ok(mut out) => {
                let mut input = std::fs::File::open(src)
                    .map_err(|e| io_error_es("No se pudo copiar", src, &e))?;
                if let Err(e) = std::io::copy(&mut input, &mut out) {
                    let _ = std::fs::remove_file(&dest);
                    return Err(io_error_es("No se pudo copiar", src, &e));
                }
                return Ok(dest);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_error_es("No se pudo copiar a la biblioteca", &dest, &e)),
        }
    }
    Err("Hay demasiadas copias con el mismo nombre en la biblioteca.".into())
}

/// Biblioteca «Mis canciones» persistente.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SongLibrary {
    #[serde(default)]
    pub entries: Vec<SongEntry>,
}

impl SongLibrary {
    pub fn load() -> Self {
        Self::load_from(&songs_path())
    }

    /// Carga tolerante: si no existe, biblioteca vacía. Si está corrupto,
    /// se guarda una copia de seguridad antes de empezar de cero (antes
    /// el siguiente guardado machacaba el archivo y se perdía todo).
    pub fn load_from(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<SongLibrary>(&text) {
                Ok(mut lib) => {
                    lib.sanitize();
                    lib
                }
                Err(e) => {
                    crate::profile::log_line(&format!(
                        "songs.json corrupto ({e}); se guarda copia de seguridad"
                    ));
                    if !text.trim().is_empty() {
                        let backup = path.with_extension("json.corrupto");
                        if !backup.exists() {
                            let _ = std::fs::copy(path, &backup);
                        }
                    }
                    SongLibrary::default()
                }
            },
            Err(_) => SongLibrary::default(),
        }
    }

    /// Deja las entradas cargadas en valores jugables (JSON tocado a
    /// mano o de una versión vieja): bpm, offset y targets saneados.
    fn sanitize(&mut self) {
        for entry in &mut self.entries {
            entry.tempo_bpm = sane_bpm(entry.tempo_bpm);
            if !entry.offset_ms.is_finite() {
                entry.offset_ms = 0.0;
            }
            entry.offset_ms = entry.offset_ms.clamp(-60_000.0, 60_000.0);
            if let Some(chart) = entry.chart.take() {
                entry.chart = Some(Chart::new(
                    chart.mode,
                    chart.bpm,
                    chart.beats_per_bar,
                    chart.events,
                ));
            }
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&songs_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| io_error_es("No se pudo crear la carpeta", parent, &e))?;
            }
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| {
            crate::profile::log_line(&format!("songs: serializar falló: {e}"));
            "No se pudo guardar la biblioteca.".to_string()
        })?;
        // Escritura atómica básica: temporal único por proceso + renombrar.
        let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
        std::fs::write(&tmp, text).map_err(|e| io_error_es("No se pudo guardar", &tmp, &e))?;
        std::fs::rename(&tmp, path).map_err(|e| io_error_es("No se pudo guardar", path, &e))
    }

    /// Añade y devuelve el id. Si el id ya existe (o viene vacío), se
    /// genera uno nuevo: dos entradas con el mismo id hacen ambiguos
    /// buscar/borrar/renombrar.
    pub fn add(&mut self, mut entry: SongEntry) -> String {
        if entry.id.is_empty() || self.entries.iter().any(|e| e.id == entry.id) {
            entry.id = new_song_id();
        }
        let id = entry.id.clone();
        self.entries.push(entry);
        id
    }

    pub fn get(&self, id: &str) -> Option<&SongEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut SongEntry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }

    /// Borra la entrada (no borra el archivo copiado; eso lo decide la UI).
    /// Solo la primera con ese id: con ids duplicados (JSON tocado) no
    /// deben desaparecer varias canciones de un golpe.
    pub fn remove(&mut self, id: &str) -> bool {
        match self.entries.iter().position(|e| e.id == id) {
            Some(i) => {
                self.entries.remove(i);
                true
            }
            None => false,
        }
    }

    pub fn rename(&mut self, id: &str, title: impl Into<String>) -> bool {
        let title = title.into();
        let title = title.trim();
        if title.is_empty() {
            return false;
        }
        match self.get_mut(id) {
            Some(e) => {
                e.title = title.to_string();
                true
            }
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Enlaces Spotify / YouTube (solo embed + oEmbed oficiales, sin ripear)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum LinkPlatform {
    YouTube,
    Spotify,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum LinkKind {
    Video,
    Short,
    Track,
    Episode,
    Album,
}

impl LinkKind {
    fn spotify_path(self) -> &'static str {
        match self {
            LinkKind::Track => "track",
            LinkKind::Episode => "episode",
            LinkKind::Album => "album",
            _ => "track",
        }
    }
}

/// Enlace validado, listo para reproducir con el embed oficial.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedLink {
    pub platform: LinkPlatform,
    pub kind: LinkKind,
    pub id: String,
    pub canonical_url: String,
    /// URL del reproductor oficial embebido.
    pub embed_url: String,
    /// URL oEmbed oficial (título/autor/miniatura, sin claves).
    pub oembed_url: String,
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn valid_youtube_id(id: &str) -> bool {
    id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_spotify_id(id: &str) -> bool {
    id.len() == 22 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Parsea y valida un enlace de YouTube o Spotify.
/// Acepta: youtube.com/watch?v=, youtu.be/, /shorts/, /live/, /embed/,
/// music.youtube.com, open.spotify.com/track|episode|album (con /intl-xx/)
/// y spotify:track:ID. Nunca descarga audio: solo embed/oEmbed oficiales.
pub fn parse_link(input: &str) -> Result<ParsedLink, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("Pega un enlace de Spotify o YouTube.".into());
    }
    // URI spotify:track:ID (también en mayúsculas al pegar)
    if raw.to_ascii_lowercase().starts_with("spotify:") {
        let rest = &raw[8..];
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.len() == 2 {
            return spotify_link(parts[0], parts[1]);
        }
        return Err("URI de Spotify no válida; usa spotify:track:… o el enlace web.".into());
    }
    // El esquema puede venir en mayúsculas al pegar desde algunas apps.
    let lower = raw.to_ascii_lowercase();
    let without_scheme = if lower.starts_with("https://") {
        &raw[8..]
    } else if lower.starts_with("http://") {
        &raw[7..]
    } else {
        raw
    };
    let (host, rest) = match without_scheme.split_once('/') {
        Some((h, r)) => (h.to_ascii_lowercase(), r),
        None => (without_scheme.to_ascii_lowercase(), ""),
    };
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let (path, query) = match rest.split_once('?') {
        Some((p, q)) => (p, q),
        None => (rest, ""),
    };
    let path = path.trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

    match host.as_str() {
        "youtu.be" => {
            let id = segments.first().copied().unwrap_or("");
            youtube_link(id, LinkKind::Video)
        }
        "youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtube-nocookie.com" => {
            match segments.first().copied() {
                Some("watch") => {
                    let id = query
                        .split('&')
                        .find_map(|kv| kv.strip_prefix("v="))
                        .unwrap_or("");
                    youtube_link(id, LinkKind::Video)
                }
                Some("shorts") => youtube_link(segments.get(1).copied().unwrap_or(""), LinkKind::Short),
                Some("live") | Some("embed") | Some("v") => {
                    youtube_link(segments.get(1).copied().unwrap_or(""), LinkKind::Video)
                }
                _ => Err("Enlace de YouTube no reconocido; pega el enlace del vídeo o del Short.".into()),
            }
        }
        "open.spotify.com" => {
            // Puede venir /intl-es/track/ID o /embed/track/ID (código
            // de inserción que comparte la propia plataforma).
            let segs: Vec<&str> = segments
                .iter()
                .copied()
                .skip_while(|s| s.starts_with("intl-") || *s == "embed")
                .collect();
            match (segs.first().copied(), segs.get(1).copied()) {
                (Some(kind), Some(id)) => spotify_link(kind, id),
                _ => Err("Enlace de Spotify no reconocido; pega el enlace de la canción.".into()),
            }
        }
        _ => Err("Solo se aceptan enlaces de Spotify o YouTube.".into()),
    }
}

fn youtube_link(id: &str, kind: LinkKind) -> Result<ParsedLink, String> {
    let id = id.split(['&', '#', '?']).next().unwrap_or("");
    if !valid_youtube_id(id) {
        return Err("El ID del vídeo de YouTube no es válido (deben ser 11 caracteres).".into());
    }
    let canonical_url = format!("https://www.youtube.com/watch?v={id}");
    Ok(ParsedLink {
        platform: LinkPlatform::YouTube,
        kind,
        id: id.to_string(),
        embed_url: format!("https://www.youtube-nocookie.com/embed/{id}"),
        oembed_url: format!(
            "https://www.youtube.com/oembed?url={}&format=json",
            percent_encode(&canonical_url)
        ),
        canonical_url,
    })
}

fn spotify_link(kind: &str, id: &str) -> Result<ParsedLink, String> {
    let kind = match kind.to_ascii_lowercase().as_str() {
        "track" => LinkKind::Track,
        "episode" => LinkKind::Episode,
        "album" => LinkKind::Album,
        "playlist" => {
            return Err("Las listas de Spotify no se pueden importar; pega el enlace de una canción.".into())
        }
        _ => return Err("Enlace de Spotify no reconocido; pega el enlace de la canción.".into()),
    };
    let id = id.split(['&', '#', '?']).next().unwrap_or("");
    if !valid_spotify_id(id) {
        return Err("El ID de Spotify no es válido (deben ser 22 caracteres).".into());
    }
    let canonical_url = format!("https://open.spotify.com/{}/{id}", kind.spotify_path());
    Ok(ParsedLink {
        platform: LinkPlatform::Spotify,
        kind,
        id: id.to_string(),
        embed_url: format!("https://open.spotify.com/embed/{}/{id}", kind.spotify_path()),
        oembed_url: format!(
            "https://open.spotify.com/oembed?url={}",
            percent_encode(&canonical_url)
        ),
        canonical_url,
    })
}

/// Metadatos públicos vía oEmbed oficial.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OEmbedInfo {
    pub title: String,
    pub author: String,
    pub thumbnail_url: Option<String>,
    pub provider: String,
}

/// Parsea la respuesta JSON de oEmbed (YouTube y Spotify comparten campos).
pub fn parse_oembed_json(text: &str) -> Result<OEmbedInfo, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| {
        crate::profile::log_line(&format!("oEmbed: respuesta no válida: {e}"));
        "La plataforma devolvió una respuesta no válida.".to_string()
    })?;
    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let title = get("title");
    if title.trim().is_empty() {
        return Err("No se pudo obtener el título (¿enlace privado o borrado?).".into());
    }
    Ok(OEmbedInfo {
        title,
        author: get("author_name"),
        thumbnail_url: v
            .get("thumbnail_url")
            .and_then(|x| x.as_str())
            .filter(|u| u.starts_with("https://"))
            .map(|s| s.to_string()),
        provider: get("provider_name"),
    })
}

/// Pide los metadatos al oEmbed oficial (sin claves, sin descargar audio).
/// Bloqueante: llamar desde un hilo, no desde la UI.
pub fn fetch_oembed(link: &ParsedLink) -> Result<OEmbedInfo, String> {
    use std::io::Read;
    let resp = ureq::get(&link.oembed_url)
        .timeout(std::time::Duration::from_secs(10))
        .call()
        .map_err(|e| {
            crate::profile::log_line(&format!("oEmbed: {e}"));
            match &e {
                ureq::Error::Status(401 | 403 | 404, _) => {
                    "Ese enlace no se puede consultar: puede ser privado, estar borrado o no permitir reproducción embebida.".to_string()
                }
                ureq::Error::Status(code, _) => {
                    format!("La plataforma respondió con un error ({code}). Prueba de nuevo más tarde.")
                }
                ureq::Error::Transport(_) => {
                    "Sin conexión: no se pudo consultar el enlace. Revisa tu internet.".to_string()
                }
            }
        })?;
    // Respuesta con tope: oEmbed es un JSON pequeño.
    let mut text = String::new();
    resp.into_reader()
        .take(256 * 1024)
        .read_to_string(&mut text)
        .map_err(|e| {
            crate::profile::log_line(&format!("oEmbed: lectura falló: {e}"));
            "La plataforma devolvió una respuesta ilegible.".to_string()
        })?;
    parse_oembed_json(&text)
}

// ---------------------------------------------------------------------------
// Tap recording: grabar golpes mientras suena la canción
// ---------------------------------------------------------------------------

/// Grabadora de golpes en vivo. La UI llama a `tap_at_secs` (tiempo del
/// reproductor) o `tap_at_beat` cada vez que el usuario toca una tecla/pad,
/// y al terminar convierte con `to_chart`.
#[derive(Clone, Debug)]
pub struct TapRecorder {
    pub mode: SongMode,
    pub bpm: f32,
    /// Segundos del primer pulso (offset del reproductor).
    pub offset_secs: f32,
    taps: Vec<ChartEvent>,
}

impl TapRecorder {
    pub fn new(mode: SongMode, bpm: f32) -> Self {
        TapRecorder { mode, bpm: sane_bpm(bpm), offset_secs: 0.0, taps: Vec::new() }
    }

    pub fn with_offset(mut self, offset_secs: f32) -> Self {
        self.offset_secs = if offset_secs.is_finite() { offset_secs } else { 0.0 };
        self
    }

    pub fn tap_at_beat(&mut self, beat: f32, target: u8, velocity: u8) {
        if beat.is_finite() && beat >= 0.0 {
            // Keys: pliega por octavas al rango jugable (tocar un Do
            // grave grababa un golpe imposible de acertar en el juego).
            let target = match self.mode {
                SongMode::Keys => fold_to_keys(target as i32),
                SongMode::Pads => target % 16,
            };
            self.taps.push(ChartEvent { beat, target, velocity: velocity.clamp(1, 127), duration_beats: 0.0 });
        }
    }

    /// `secs`: posición actual de reproducción. Convierte con bpm+offset.
    pub fn tap_at_secs(&mut self, secs: f32, target: u8, velocity: u8) {
        // bpm/offset son campos públicos que la UI reasigna: sanear aquí
        // para que un NaN no descarte todos los golpes en silencio.
        let bpm = sane_bpm(self.bpm);
        let offset = if self.offset_secs.is_finite() { self.offset_secs } else { 0.0 };
        let beat = (secs - offset) * bpm / 60.0;
        self.tap_at_beat(beat, target, velocity);
    }

    pub fn undo(&mut self) -> bool {
        self.taps.pop().is_some()
    }

    pub fn clear(&mut self) {
        self.taps.clear();
    }

    pub fn len(&self) -> usize {
        self.taps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.taps.is_empty()
    }

    pub fn taps(&self) -> &[ChartEvent] {
        &self.taps
    }

    /// Convierte a chart. `quantize_beats`: Some(0.25) = semicorchea,
    /// None = tal cual se tocó. Deduplica hueco+target.
    pub fn to_chart(&self, quantize_beats: Option<f32>) -> Chart {
        let mut events = self.taps.clone();
        if let Some(grid) = quantize_beats.filter(|g| *g > 0.0) {
            for e in &mut events {
                e.beat = (e.beat / grid).round() * grid;
            }
        }
        events.sort_by(|a, b| a.beat.partial_cmp(&b.beat).unwrap_or(std::cmp::Ordering::Equal));
        // Deduplica hueco+target aunque haya otro golpe entre medias
        // (dedup_by solo miraba vecinos y dejaba duplicados).
        let mut seen: std::collections::HashSet<(i64, u8)> = std::collections::HashSet::new();
        events.retain(|e| seen.insert(((e.beat * 10_000.0).round() as i64, e.target)));
        Chart::new(self.mode, self.bpm, 4, events)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn vlq(mut v: u32) -> Vec<u8> {
        let mut bytes = vec![(v & 0x7f) as u8];
        v >>= 7;
        while v > 0 {
            bytes.push(((v & 0x7f) as u8) | 0x80);
            v >>= 7;
        }
        bytes.reverse();
        bytes
    }

    fn track(events: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (delta, ev) in events {
            body.extend(vlq(*delta));
            body.extend(ev);
        }
        body.extend(vlq(0));
        body.extend([0xFF, 0x2F, 0x00]);
        let mut out = b"MTrk".to_vec();
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
        out
    }

    /// MIDI formato 1: tempo 120, melodía C E G C' y batería GM.
    fn sample_midi() -> Vec<u8> {
        let mut data = b"MThd".to_vec();
        data.extend(6u32.to_be_bytes());
        data.extend(1u16.to_be_bytes()); // formato 1
        data.extend(3u16.to_be_bytes()); // 3 pistas
        data.extend(480u16.to_be_bytes()); // ticks por negra
        // Pista 0: nombre, firma 4/4, tempo 500000 µs = 120 BPM.
        data.extend(track(&[
            (0, vec![0xFF, 0x03, 4, b'T', b'e', b's', b't']),
            (0, vec![0xFF, 0x58, 4, 4, 2, 24, 8]),
            (0, vec![0xFF, 0x51, 3, 0x07, 0xA1, 0x20]),
        ]));
        // Pista 1: melodía, una nota por negra (con running status en offs).
        let mut melody = vec![(0, vec![0xFF, 0x03, 7, b'M', b'e', b'l', b'o', b'd', b'i', b'a'])];
        for (i, note) in [60u8, 64, 67, 72].iter().enumerate() {
            melody.push((if i == 0 { 0 } else { 0 }, vec![0x90, *note, 100]));
            melody.push((480, vec![0x80, *note, 0]));
        }
        data.extend(track(&melody));
        // Pista 2: batería canal 10: kick, snare, hat, clap.
        let mut drums = vec![(0, vec![0xFF, 0x03, 5, b'D', b'r', b'u', b'm', b's'])];
        for note in [36u8, 38, 42, 39] {
            drums.push((0, vec![0x99, note, 110]));
            drums.push((480, vec![0x89, note, 0]));
        }
        data.extend(track(&drums));
        data
    }

    #[test]
    fn midi_parsea_formato1_tempo_y_pistas() {
        let midi = parse_midi(&sample_midi()).unwrap();
        assert_eq!(midi.format, 1);
        assert_eq!(midi.ticks_per_beat, 480);
        assert!((midi.bpm - 120.0).abs() < 0.01);
        assert_eq!(midi.time_signature, (4, 4));
        assert_eq!(midi.tracks.len(), 3);
        assert_eq!(midi.tracks[1].name, "Melodia");
        assert_eq!(midi.tracks[1].note_count(), 4);
        assert_eq!(midi.tracks[1].min_note, Some(60));
        assert_eq!(midi.tracks[1].max_note, Some(72));
        assert!(!midi.tracks[1].is_percussion);
        assert!(midi.tracks[2].is_percussion);
        assert_eq!(midi.tracks[2].suggested_mode(), SongMode::Pads);
        assert!((midi.duration_beats - 4.0).abs() < 0.01);
        assert!((midi.duration_secs - 2.0).abs() < 0.01);
        // Beats y segundos de la melodía.
        let beats: Vec<f32> = midi.tracks[1].notes.iter().map(|n| n.beat).collect();
        assert_eq!(beats, vec![0.0, 1.0, 2.0, 3.0]);
        assert!((midi.tracks[1].notes[2].seconds - 1.0).abs() < 0.01);
    }

    #[test]
    fn midi_chart_keys_transpone_al_rango() {
        let midi = parse_midi(&sample_midi()).unwrap();
        let chart = chart_from_midi(&midi, Some(1), None, ChartDifficulty::Completo).unwrap();
        assert_eq!(chart.mode, SongMode::Keys);
        assert!((chart.bpm - 120.0).abs() < 0.01);
        let targets: Vec<u8> = chart.events.iter().map(|e| e.target).collect();
        // Transpone una octava abajo para centrar la melodía en C3..B4
        // (mediana 67 → queda 48..60, todo dentro sin plegar).
        assert_eq!(targets, vec![48, 52, 55, 60]);
        assert!(targets.iter().all(|t| (KEYS_LOW..=KEYS_HIGH).contains(t)));
        assert_eq!(chart.to_events().len(), 4);
    }

    #[test]
    fn midi_chart_pads_mapa_gm() {
        let midi = parse_midi(&sample_midi()).unwrap();
        let chart = chart_from_midi(&midi, Some(2), None, ChartDifficulty::Completo).unwrap();
        assert_eq!(chart.mode, SongMode::Pads);
        let targets: Vec<u8> = chart.events.iter().map(|e| e.target).collect();
        assert_eq!(targets, vec![0, 1, 2, 3]); // kick, snare, hat, clap
        assert_eq!(gm_drum_to_pad(46), 6); // open hat
        assert_eq!(gm_drum_to_pad(49), 11); // crash, mismo pad que en el dispositivo GM
    }

    #[test]
    fn midi_dificultad_cuantiza_y_filtra() {
        // 8 notas en semicorcheas dentro de un beat: Fácil deja ≤2 por corchea.
        let mut events: Vec<ChartEvent> = (0..8)
            .map(|i| ChartEvent { beat: i as f32 * 0.125, target: 60 + i, velocity: 50 + i * 10, duration_beats: 0.0 })
            .collect();
        events.push(events[0]); // duplicado
        let facil = apply_difficulty(events.clone(), ChartDifficulty::Facil);
        assert!(facil.len() <= 4);
        assert!(facil.iter().all(|e| (e.beat * 2.0).fract() == 0.0));
        let completo = apply_difficulty(events, ChartDifficulty::Completo);
        assert_eq!(completo.len(), 8); // sin duplicado
    }

    #[test]
    fn midi_errores_claros() {
        assert!(parse_midi(b"no es midi").unwrap_err().contains("MIDI"));
        assert!(parse_midi(&[]).is_err());
        let midi = parse_midi(&sample_midi()).unwrap();
        assert!(chart_from_midi(&midi, Some(99), None, ChartDifficulty::Normal).is_err());
        assert!(chart_from_midi(&midi, Some(0), None, ChartDifficulty::Normal).is_err()); // sin notas
    }

    // --- WAV sintético -----------------------------------------------------

    fn wav_bytes(samples: &[f32], sample_rate: u32, channels: u16) -> Vec<u8> {
        let mut data = Vec::new();
        let byte_rate = sample_rate * channels as u32 * 2;
        data.extend(b"RIFF");
        data.extend((36 + samples.len() as u32 * channels as u32 * 2).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes()); // PCM
        data.extend(channels.to_le_bytes());
        data.extend(sample_rate.to_le_bytes());
        data.extend(byte_rate.to_le_bytes());
        data.extend((channels * 2).to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend((samples.len() as u32 * channels as u32 * 2).to_le_bytes());
        for &s in samples {
            for _ in 0..channels {
                data.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
        }
        data
    }

    /// Clics/tonos a 120 BPM durante 8 s: tono Do (261,63 Hz) en cada negra.
    fn synthetic_120bpm() -> WavData {
        let sr = 22050u32;
        let mut samples = vec![0.0f32; sr as usize * 8];
        for beat in 0..16 {
            let start = (beat as f32 * 0.5 * sr as f32) as usize;
            for i in 0..(sr as usize / 4) {
                let t = i as f32 / sr as f32;
                let env = (-t * 18.0).exp();
                samples[start + i] += 0.8 * env * (std::f32::consts::TAU * 261.63 * t).sin();
            }
        }
        decode_wav(&wav_bytes(&samples, sr, 2)).unwrap()
    }

    #[test]
    fn wav_decodifica_estereo_y_duracion() {
        let wav = synthetic_120bpm();
        assert_eq!(wav.sample_rate, 22050);
        assert_eq!(wav.channels, 2);
        assert!((wav.duration_secs() - 8.0).abs() < 0.01);
    }

    #[test]
    fn wav_formatos_8_24_float() {
        // Construye WAVs mínimos PCM8, PCM24 y float32 con un valor conocido.
        fn make(format: u16, bits: u16, payload: &[u8]) -> Vec<u8> {
            let mut d = Vec::new();
            d.extend(b"RIFF");
            d.extend((36 + payload.len() as u32).to_le_bytes());
            d.extend(b"WAVEfmt ");
            d.extend(16u32.to_le_bytes());
            d.extend(format.to_le_bytes());
            d.extend(1u16.to_le_bytes());
            d.extend(8000u32.to_le_bytes());
            d.extend(8000u32.to_le_bytes());
            d.extend(1u16.to_le_bytes());
            d.extend(bits.to_le_bytes());
            d.extend(b"data");
            d.extend((payload.len() as u32).to_le_bytes());
            d.extend(payload);
            d
        }
        let w8 = decode_wav(&make(1, 8, &[255, 128, 0])).unwrap();
        assert!(w8.samples[0] > 0.98 && w8.samples[1].abs() < 0.01 && w8.samples[2] < -0.99);
        let w24 = decode_wav(&make(1, 24, &[0xFF, 0xFF, 0x7F, 0x00, 0x00, 0x80])).unwrap();
        assert!(w24.samples[0] > 0.99 && w24.samples[1] < -0.99);
        let mut payload = Vec::new();
        payload.extend(0.5f32.to_le_bytes());
        payload.extend((-0.25f32).to_le_bytes());
        let wf = decode_wav(&make(3, 32, &payload)).unwrap();
        assert!((wf.samples[0] - 0.5).abs() < 1e-6);
        assert!((wf.samples[1] + 0.25).abs() < 1e-6);
        assert!(decode_wav(b"RIFFxxxxNOPE").is_err());
    }

    #[test]
    fn audio_no_soportado_error_claro() {
        // MP3/OGG/FLAC/M4A/AAC ya se decodifican (symphonia); lo no
        // soportado sigue dando un error claro que nombra las alternativas.
        let err = decode_audio_file(Path::new("cancion.opus")).unwrap_err();
        assert!(err.contains("no está soportado") && err.contains("MP3"), "{err}");
        assert!(decode_audio_file(Path::new("cancion.xyz")).is_err());
        assert!(SUPPORTED_AUDIO_EXTS.contains(&"m4a"));
        assert!(SUPPORTED_AUDIO_EXTS.contains(&"aac"));
    }

    #[test]
    fn m4a_y_aac_se_decodifican_con_symphonia() {
        // Regresión: el .m4a (formato típico de Mac) estaba rechazado.
        // Se genera un AAC real con ffmpeg; sin ffmpeg (CI pelada) el
        // test se salta limpio en vez de fallar.
        let dir = std::env::temp_dir().join(format!("ritmia-test-m4a-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for ext in ["m4a", "aac"] {
            let path = dir.join(format!("tono con espacios.{ext}"));
            let gen = std::process::Command::new("ffmpeg")
                .args([
                    "-y", "-v", "error", "-f", "lavfi", "-i",
                    "sine=frequency=440:duration=2:sample_rate=44100",
                    "-c:a", "aac", "-b:a", "64k",
                ])
                .arg(&path)
                .output();
            let out = match gen {
                Ok(out) => out,
                Err(_) => {
                    eprintln!("sin ffmpeg: se salta el test .m4a/.aac");
                    let _ = std::fs::remove_dir_all(&dir);
                    return;
                }
            };
            assert!(
                out.status.success(),
                "ffmpeg no generó el .{ext}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let wav = decode_audio_file(&path)
                .unwrap_or_else(|e| panic!(".{ext} debería decodificarse: {e}"));
            assert_eq!(wav.sample_rate, 44_100, ".{ext}");
            assert!(
                wav.duration_secs() > 1.5 && wav.duration_secs() < 2.5,
                ".{ext}: duración {}",
                wav.duration_secs()
            );
            assert!(wav.samples.iter().any(|s| s.abs() > 0.05), ".{ext} no es silencio");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ruta_pegada_tolerante() {
        let home = Path::new("/home/prueba");
        let norm = |s: &str| normalize_import_path_with_home(s, Some(home));
        // Espacios y acentos tal cual, con aire alrededor.
        assert_eq!(
            norm("  /Users/papá/Música/mi canción.m4a  "),
            PathBuf::from("/Users/papá/Música/mi canción.m4a")
        );
        // Comillas simples y dobles envolventes.
        assert_eq!(
            norm("\"/Users/papá/Música/mi canción.m4a\""),
            PathBuf::from("/Users/papá/Música/mi canción.m4a")
        );
        assert_eq!(
            norm("'/home/prueba/mi tema.mp3'"),
            PathBuf::from("/home/prueba/mi tema.mp3")
        );
        // ~/ se expande al directorio personal.
        assert_eq!(
            norm("~/Música/mi canción.m4a"),
            PathBuf::from("/home/prueba/Música/mi canción.m4a")
        );
        assert_eq!(norm("~"), PathBuf::from("/home/prueba"));
        // Sin home conocido, ~/ se queda como está (error claro después).
        assert_eq!(
            normalize_import_path_with_home("~/x.mp3", None),
            PathBuf::from("~/x.mp3")
        );
        // file:// con %20 y acentos escapados en UTF-8.
        assert_eq!(
            norm("file:///Users/pap%C3%A1/M%C3%BAsica/mi%20canci%C3%B3n.m4a"),
            PathBuf::from("/Users/papá/Música/mi canción.m4a")
        );
        assert_eq!(
            norm("FILE://localhost/home/prueba/mi%20tema.mp3"),
            PathBuf::from("/home/prueba/mi tema.mp3")
        );
        // file:///C:/… pierde la barra delante de la unidad.
        assert_eq!(
            norm("file:///C:/Users/pap%C3%A1/mi%20tema.m4a"),
            PathBuf::from("C:/Users/papá/mi tema.m4a")
        );
        // Un % que no es escape y un + se quedan literales.
        assert_eq!(norm("/tmp/100%+real.mp3"), PathBuf::from("/tmp/100%+real.mp3"));
        assert_eq!(norm("   "), PathBuf::new());
        // Comillas dentro del nombre no se tocan si no envuelven todo.
        assert_eq!(
            norm("/tmp/la \"buena\".mp3"),
            PathBuf::from("/tmp/la \"buena\".mp3")
        );
    }

    #[test]
    fn salida_del_selector_conserva_la_ruta() {
        // Solo cae el salto final; espacios y acentos intactos.
        assert_eq!(
            picker_output_path("/Users/papá/Música/mi canción.m4a\n"),
            Some(PathBuf::from("/Users/papá/Música/mi canción.m4a"))
        );
        assert_eq!(
            picker_output_path("C:\\Users\\papá\\mi canción.m4a\r\n"),
            Some(PathBuf::from("C:\\Users\\papá\\mi canción.m4a"))
        );
        assert_eq!(picker_output_path(""), None);
        assert_eq!(picker_output_path("\n"), None);
    }

    #[test]
    fn archivo_inexistente_error_en_espanol() {
        // Nada de «No such file or directory» en la cara del usuario.
        for path in [
            "/no/existe/mi canción.m4a",
            "/no/existe/mi canción.mp3",
            "/no/existe/mi canción.wav",
        ] {
            let err = decode_audio_file(Path::new(path)).unwrap_err();
            assert!(err.contains("ya no está ahí"), "{path}: {err}");
            assert!(!err.contains("No such file"), "{path}: {err}");
        }
        let err = parse_midi_file(Path::new("/no/existe/tema.mid")).unwrap_err();
        assert!(err.contains("ya no está ahí"), "{err}");
        assert!(!err.contains("No such file"), "{err}");
    }

    #[test]
    fn analisis_detecta_tempo_y_onsets_120() {
        let wav = synthetic_120bpm();
        let a = analyze_audio(&wav, SongMode::Keys, ChartDifficulty::Normal, 0.5).unwrap();
        assert!((a.bpm - 120.0).abs() < 6.0, "bpm estimado {}", a.bpm);
        assert!(a.onsets_secs.len() >= 12, "onsets: {}", a.onsets_secs.len());
        // Primer onset cerca de 0 y chart empezando cerca del beat 0.
        assert!(a.onsets_secs[0] < 0.15);
        assert!(a.chart.events[0].beat < 0.5);
        // Do dominante → clase 0 → target 48 o 60.
        assert!(a.chart.events.iter().all(|e| e.target == 48 || e.target == 60),
            "targets: {:?}", a.chart.events.iter().map(|e| e.target).collect::<Vec<_>>());
    }

    #[test]
    fn analisis_pads_grave_es_kick() {
        let sr = 22050u32;
        let mut samples = vec![0.0f32; sr as usize * 6];
        for beat in 0..12 {
            let start = (beat as f32 * 0.5 * sr as f32) as usize;
            for i in 0..(sr as usize / 5) {
                let t = i as f32 / sr as f32;
                samples[start + i] += 0.9 * (-t * 25.0).exp() * (std::f32::consts::TAU * 55.0 * t).sin();
            }
        }
        let wav = decode_wav(&wav_bytes(&samples, sr, 1)).unwrap();
        let a = analyze_audio(&wav, SongMode::Pads, ChartDifficulty::Normal, 0.5).unwrap();
        assert!((a.bpm - 120.0).abs() < 8.0, "bpm {}", a.bpm);
        let kicks = a.chart.events.iter().filter(|e| e.target == 0).count();
        assert!(kicks * 2 >= a.chart.events.len(), "kicks {kicks}/{}", a.chart.events.len());
    }

    #[test]
    fn analisis_silencio_error() {
        let wav = WavData { sample_rate: 22050, channels: 1, samples: vec![0.0; 22050 * 3] };
        assert!(analyze_audio(&wav, SongMode::Keys, ChartDifficulty::Normal, 0.5).is_err());
    }

    // --- Persistencia ------------------------------------------------------

    #[test]
    fn biblioteca_guardar_cargar_renombrar_borrar() {
        let dir = std::env::temp_dir().join(format!("ritmia-songs-test-{}", std::process::id()));
        let path = dir.join("songs.json");
        let mut lib = SongLibrary::default();
        let mut entry = SongEntry::new("Mi tema", SongOrigin::ArchivoMidi, SongMode::Keys, 120.0);
        entry.chart = Some(Chart::new(
            SongMode::Keys,
            120.0,
            4,
            vec![ChartEvent { beat: 0.0, target: 60, velocity: 100, duration_beats: 1.0 }],
        ));
        let id = lib.add(entry);
        lib.add(SongEntry::new("Otra", SongOrigin::LinkYouTube, SongMode::Pads, 90.0));
        lib.save_to(&path).unwrap();

        let mut loaded = SongLibrary::load_from(&path);
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.get(&id).unwrap().title, "Mi tema");
        assert_eq!(loaded.get(&id).unwrap().chart.as_ref().unwrap().events[0].target, 60);
        assert!(loaded.rename(&id, "Renombrada"));
        assert_eq!(loaded.get(&id).unwrap().title, "Renombrada");
        assert!(!loaded.rename("no-existe", "x"));
        assert!(loaded.remove(&id));
        assert!(!loaded.remove(&id));
        assert_eq!(loaded.entries.len(), 1);
        // Archivo corrupto → biblioteca vacía, sin panic.
        std::fs::write(&path, "{no json").unwrap();
        assert!(SongLibrary::load_from(&path).entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copiar_importado_a_biblioteca() {
        let dir = std::env::temp_dir().join(format!("ritmia-copy-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("mi canción!.mid");
        std::fs::write(&src, b"MThd").unwrap();
        let dest_dir = dir.join("songs");
        let dest = copy_import_to_dir(&src, &dest_dir).unwrap();
        assert!(dest.exists());
        assert!(dest.file_name().unwrap().to_str().unwrap().ends_with(".mid"));
        // Segunda copia: nombre distinto, no pisa.
        let dest2 = copy_import_to_dir(&src, &dest_dir).unwrap();
        assert_ne!(dest, dest2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- Enlaces -----------------------------------------------------------

    #[test]
    fn links_youtube_variados() {
        for (url, kind) in [
            ("https://www.youtube.com/watch?v=dQw4w9WgXcQ", LinkKind::Video),
            ("https://youtube.com/watch?v=dQw4w9WgXcQ&t=42s", LinkKind::Video),
            ("https://youtu.be/dQw4w9WgXcQ?si=abc", LinkKind::Video),
            ("https://www.youtube.com/shorts/dQw4w9WgXcQ", LinkKind::Short),
            ("https://music.youtube.com/watch?v=dQw4w9WgXcQ", LinkKind::Video),
            ("https://m.youtube.com/watch?v=dQw4w9WgXcQ", LinkKind::Video),
        ] {
            let link = parse_link(url).unwrap_or_else(|e| panic!("{url}: {e}"));
            assert_eq!(link.platform, LinkPlatform::YouTube);
            assert_eq!(link.kind, kind);
            assert_eq!(link.id, "dQw4w9WgXcQ");
            assert_eq!(link.embed_url, "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ");
            assert!(link.oembed_url.starts_with("https://www.youtube.com/oembed?url="));
        }
    }

    #[test]
    fn links_spotify_variados() {
        for (url, kind) in [
            ("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC", LinkKind::Track),
            ("https://open.spotify.com/intl-es/track/4uLU6hMCjMI75M1A2tKUQC?si=x", LinkKind::Track),
            ("https://open.spotify.com/episode/4uLU6hMCjMI75M1A2tKUQC", LinkKind::Episode),
            ("https://open.spotify.com/album/4uLU6hMCjMI75M1A2tKUQC", LinkKind::Album),
            ("spotify:track:4uLU6hMCjMI75M1A2tKUQC", LinkKind::Track),
        ] {
            let link = parse_link(url).unwrap_or_else(|e| panic!("{url}: {e}"));
            assert_eq!(link.platform, LinkPlatform::Spotify);
            assert_eq!(link.kind, kind);
            assert!(link.embed_url.starts_with("https://open.spotify.com/embed/"));
            assert!(link.oembed_url.starts_with("https://open.spotify.com/oembed?url="));
        }
    }

    #[test]
    fn links_invalidos() {
        for url in [
            "",
            "https://www.youtube.com/watch?v=corto",
            "https://www.youtube.com/watch",
            "https://youtu.be/",
            "https://open.spotify.com/track/corto",
            "https://open.spotify.com/playlist/4uLU6hMCjMI75M1A2tKUQC",
            "https://example.com/watch?v=dQw4w9WgXcQ",
            "no es un enlace",
        ] {
            assert!(parse_link(url).is_err(), "debería fallar: {url}");
        }
    }

    #[test]
    fn oembed_parsea_json() {
        let info = parse_oembed_json(
            r#"{"title":"Tema","author_name":"Artista","thumbnail_url":"https://i.ytimg.com/x.jpg","provider_name":"YouTube"}"#,
        )
        .unwrap();
        assert_eq!(info.title, "Tema");
        assert_eq!(info.author, "Artista");
        assert_eq!(info.thumbnail_url.as_deref(), Some("https://i.ytimg.com/x.jpg"));
        assert!(parse_oembed_json("{}").is_err());
        assert!(parse_oembed_json("no json").is_err());
    }

    // --- Tap recording -----------------------------------------------------

    #[test]
    fn tap_recording_cuantiza_y_deduplica() {
        let mut rec = TapRecorder::new(SongMode::Pads, 120.0);
        rec.tap_at_secs(0.51, 0, 100); // beat 1.02 → 1.0
        rec.tap_at_secs(1.0, 1, 90); // beat 2.0
        rec.tap_at_secs(1.01, 1, 90); // duplicado tras cuantizar
        rec.tap_at_beat(3.13, 2, 80); // → 3.25 en semicorchea
        assert_eq!(rec.len(), 4);
        let chart = rec.to_chart(Some(0.25));
        let got: Vec<(f32, u8)> = chart.events.iter().map(|e| (e.beat, e.target)).collect();
        assert_eq!(got, vec![(1.0, 0), (2.0, 1), (3.25, 2)]);
        assert_eq!(chart.mode, SongMode::Pads);
        // Sin cuantizar conserva el tiempo real.
        assert!((rec.to_chart(None).events[0].beat - 1.02).abs() < 0.01);
        assert!(rec.undo());
        rec.clear();
        assert!(rec.is_empty());
    }

    #[test]
    fn tap_recording_con_offset() {
        let mut rec = TapRecorder::new(SongMode::Keys, 60.0).with_offset(2.0);
        rec.tap_at_secs(2.0, 60, 100);
        rec.tap_at_secs(3.0, 62, 100);
        rec.tap_at_secs(1.0, 64, 100); // antes del offset: se ignora
        let chart = rec.to_chart(Some(0.25));
        let beats: Vec<f32> = chart.events.iter().map(|e| e.beat).collect();
        assert_eq!(beats, vec![0.0, 1.0]);
    }
    #[test]
    fn ogg_y_flac_se_decodifican_si_hay_fixture() {
        // Verificación manual con archivos reales generados (ffmpeg):
        // RITMIA_TEST_OGG=/tmp/x.ogg RITMIA_TEST_FLAC=/tmp/x.flac
        for var in ["RITMIA_TEST_OGG", "RITMIA_TEST_FLAC"] {
            if let Ok(path) = std::env::var(var) {
                let wav = decode_audio_file(Path::new(&path))
                    .unwrap_or_else(|e| panic!("{var}: {e}"));
                assert_eq!(wav.sample_rate, 44_100, "{var}");
                assert!(wav.samples.len() > 20_000, "{var}: {}", wav.samples.len());
            }
        }
    }

    #[test]
    fn mp3_se_decodifica_con_symphonia() {
        // Primeros frames de un MP3 real (tono 440 Hz, 32 kbps, generado
        // para el test): debe salir audio mono a 44,1 kHz, no un error.
        let hex = concat!(
            "49443304000000000023545353450000000f0000034c61766636332e31362e3130300000000000000000000000fffb40",
            "c40000000000000000000000000000000000496e666f0000000f000000280000110a00101016161d1d1d23232929292f",
            "2f3535353b3b41414148484e4e4e54545a5a5a60606666666c6c72727279797f7f7f85858b8b8b91919797979d9da3a3",
            "a3aaaab0b0b0b6b6bcbcbcc2c2c8c8c8ceced5d5d5dbdbe1e1e1e7e7edededf3f3f9f9f9ffff000000004c6176633633",
            "2e323400000000000000000000000024057c000000000000110afa4b1ebb0000000000fffb10c4000004741355549080",
            "30a609af371a20020001ad39400001593a3d505008060901f07c1f07ca02008061107c1fd4083b1387f883700493f6c0",
            "60381c0e000000000028892a99146408e9024816a3f78501f0131bf022942fa81a12fc240d2a0a00183000fffb12c402",
            "83c5581d201de000289b03e341af684ccc0900bc40048600e07867eef6a663039661c411260c007e6042060605204c60",
            "5e03c59ab4958798208664f9c4b4617e28a6abd4a26a7e28a61840cc73de99f4a668f19b8e6242b894e09bbe9a30d0e3",
            "0e1d31d3fffb10c40383c5041f180dfb2240ad846281bf6c48833e8330af1be350ce1c34eb1b4309e06d35cc02066ea8",
            "757e6b06c9a5a1cfd7f42441898899b1c1bbc698970ed1c15f5c1bfc0ee189a84f9c23219e231999f9993c18b0b3078c",
            "53e01ffabe8a30a1130f1c31fffb12c40303c5001f180dfb2240ab042281bf6c48a3b33d8630a61c934dbe6b34b81bf3",
            "097070349101046f2676f86b84cd67837fafe847f3140e3393537a8431351c73856e2138231c9313a09a3856533b4733",
            "03e32f7d315175d12fa80e7ecfba30b1030c1f3193fffb10c40383c5001f180dfb2240a7042281af6c48c33889309f1d",
            "234a4eb434851c8308c0753354030a70a077726c02cda7439fa7e849032e34dd303fbfcc4e86c0e1ff608e1286d0c4fc",
            "254e1988ce920cbd04cb1f8c486175ca3304ff77aa30a1130d1e3163d3fffb12c40403c4fc1f180dfb22409c83e301af",
            "684c358c30941dd346fefb344e1d3308507832190714711a78e802c97ecf06ff4fd8afcc50034e74ee5430f113736a49",
            "e5367b13b30f20663c314d2b1334b0ccdd30e35ae5382673eb30a28c31931ed0d37b30791a63fffb10c40683c4a41f1a",
            "0d7b22609003e381af684d3aed5a339519c306806b00a81c29ba31cd382a566d3a6bf5340070733030e0b730b60dc352",
            "d734350c0de30b9045388b0ca1e31a74c54202047fea06553082cc298318d4d1fc306e1ad337bd9133601a530610fffb",
            "12c40b03c4ac1f1a0d7b22608483a3c19f644d6c062e2c51b829d3103aa6833c1bfd4d5c30034c53da8309f0b134985f",
            "5347d0b530a00363e6333d9319630f90683180c530218004cc2ac331acc15c5e8cb6b038cb145c8c12017c4690f0a06b",
            "8e06431d6facacfffb10c41183c45c1f1c0d7b22688f03e381af684dc7430599a107156985e0601aa9b2f1a98061185e",
            "81e9c454650f18b3a61a203023ff50b23040b303183083731b80305e1b9330bded32f41b1304d0721874992017a75b41",
            "153419e33fa16f070833614e22830bfffb12c41783c4b81f1a0dfb22608f03e381af684df0b135625ed35410b530be03",
            "838ea4c99f31078c2c70685862b91a00860213302b0c86f30471843274c58326317c30380632c3050603b238910e75be",
            "b26bf5acd121e67011c74661801406ae6ae86a9c14c61820fffb10c41c83c4841f1c0d7b22608e83e381af684d6a7114",
            "1924061cf9808c14090dd4aa3020b3011a3023931384304a1c33293e39327e1bb3039076198479b078276a41973419e3",
            "3fad490b0c013b38c78c30c244d5f93e4d57425cc3080c0e2a73227cc21e00c9fffb12c42203c4b81f1a0dfb22609603",
            "e381af68480b8786",
        );
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let dir = std::env::temp_dir().join(format!("ritmia-test-mp3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tono.mp3");
        std::fs::write(&path, &bytes).unwrap();
        let wav = decode_audio_file(&path).expect("MP3 decodificable");
        assert_eq!(wav.sample_rate, 44_100);
        assert!(wav.samples.len() > 4_000, "muestras: {}", wav.samples.len());
        assert!(wav.samples.iter().any(|s| s.abs() > 0.05), "no es silencio");
        let _ = std::fs::remove_dir_all(&dir);
        // Formatos no soportados: error claro en español.
        let err = decode_audio_file(Path::new("cancion.wma")).unwrap_err();
        assert!(err.contains("MP3"), "{err}");
    }

    #[test]
    fn midi_corrupto_vlq_y_division() {
        // VLQ de 5 bytes: antes desbordaba (panic en debug).
        let mut data = b"MThd".to_vec();
        data.extend(6u32.to_be_bytes());
        data.extend(0u16.to_be_bytes());
        data.extend(1u16.to_be_bytes());
        data.extend(480u16.to_be_bytes());
        let body = [0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 0x90, 60, 100];
        data.extend(b"MTrk");
        data.extend((body.len() as u32).to_be_bytes());
        data.extend(body);
        assert!(parse_midi(&data).is_err());
        // División cero.
        let mut data2 = b"MThd".to_vec();
        data2.extend(6u32.to_be_bytes());
        data2.extend(0u16.to_be_bytes());
        data2.extend(1u16.to_be_bytes());
        data2.extend(0u16.to_be_bytes());
        assert!(parse_midi(&data2).unwrap_err().contains("división"));
        // Tempo absurdo (1 µs/negra): bpm saneado, no millones.
        let mut data3 = b"MThd".to_vec();
        data3.extend(6u32.to_be_bytes());
        data3.extend(1u16.to_be_bytes());
        data3.extend(2u16.to_be_bytes());
        data3.extend(480u16.to_be_bytes());
        data3.extend(track(&[(0, vec![0xFF, 0x51, 3, 0, 0, 1])]));
        data3.extend(track(&[(0, vec![0x90, 60, 100]), (480, vec![0x80, 60, 0])]));
        let midi = parse_midi(&data3).unwrap();
        assert!(midi.bpm <= 400.0, "bpm {}", midi.bpm);
    }

    #[test]
    fn wav_largo_y_nan() {
        // >15 min a 8 kHz mono: error antes de decodificar entero.
        let samples = vec![0.0f32; 8000 * 901];
        let err = decode_wav(&wav_bytes(&samples, 8000, 1)).unwrap_err();
        assert!(err.contains("15 minutos"), "{err}");
        // Float con NaN/infinito: se sanea a silencio.
        let mut d = Vec::new();
        d.extend(b"RIFF");
        d.extend(36u32.to_le_bytes());
        d.extend(b"WAVEfmt ");
        d.extend(16u32.to_le_bytes());
        d.extend(3u16.to_le_bytes());
        d.extend(1u16.to_le_bytes());
        d.extend(8000u32.to_le_bytes());
        d.extend(32000u32.to_le_bytes());
        d.extend(4u16.to_le_bytes());
        d.extend(32u16.to_le_bytes());
        d.extend(b"data");
        d.extend(12u32.to_le_bytes());
        d.extend(f32::NAN.to_le_bytes());
        d.extend(f32::INFINITY.to_le_bytes());
        d.extend(0.5f32.to_le_bytes());
        let wav = decode_wav(&d).unwrap();
        assert_eq!(wav.samples, vec![0.0, 0.0, 0.5]);
    }

    #[test]
    fn biblioteca_corrupta_con_respaldo_y_saneada() {
        let dir = std::env::temp_dir().join(format!("ritmia-lib-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("songs.json");
        std::fs::write(&path, "{corrupto").unwrap();
        assert!(SongLibrary::load_from(&path).entries.is_empty());
        assert!(dir.join("songs.json.corrupto").exists(), "sin copia de seguridad");
        // JSON válido pero con valores imposibles: se sanean al cargar.
        let mut lib = SongLibrary::default();
        let mut entry = SongEntry::new("Tema", SongOrigin::ArchivoMidi, SongMode::Keys, 120.0);
        entry.tempo_bpm = 99999.0;
        entry.offset_ms = 1e9;
        entry.chart = Some(Chart {
            mode: SongMode::Keys,
            bpm: 0.0,
            beats_per_bar: 0,
            events: vec![ChartEvent { beat: 0.0, target: 36, velocity: 0, duration_beats: -1.0 }],
        });
        let id = lib.add(entry);
        lib.save_to(&path).unwrap();
        let loaded = SongLibrary::load_from(&path);
        let e = loaded.get(&id).unwrap();
        assert!(e.tempo_bpm <= 400.0);
        assert!(e.offset_ms.abs() <= 60_000.0);
        let chart = e.chart.as_ref().unwrap();
        assert_eq!(chart.bpm, 120.0);
        assert_eq!(chart.events[0].target, 48); // 36 plegado por octava
        assert_eq!(chart.events[0].velocity, 1);
        // Renombrar a vacío no; borrar con id duplicado solo una.
        let mut lib2 = loaded;
        assert!(!lib2.rename(&id, "   "));
        let dup = lib2.entries[0].clone();
        lib2.entries.push(dup);
        assert!(lib2.remove(&id));
        assert_eq!(lib2.entries.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copiar_nombre_largo_y_raro() {
        let dir = std::env::temp_dir().join(format!("ritmia-copy2-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join(format!("{}.mid", "canción ".repeat(25)));
        std::fs::write(&src, b"MThd").unwrap();
        let dest = copy_import_to_dir(&src, &dir.join("songs")).unwrap();
        assert!(dest.exists());
        assert!(dest.file_name().unwrap().to_string_lossy().chars().count() <= 90);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn links_esquema_mayusculas_y_embed_spotify() {
        let link = parse_link("HTTPS://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap();
        assert_eq!(link.id, "dQw4w9WgXcQ");
        let link =
            parse_link("https://open.spotify.com/embed/track/4uLU6hMCjMI75M1A2tKUQC").unwrap();
        assert_eq!(link.kind, LinkKind::Track);
        assert_eq!(link.canonical_url, "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC");
    }

    #[test]
    fn tap_dedup_no_adyacente_y_nota_grave() {
        let mut rec = TapRecorder::new(SongMode::Pads, 120.0);
        rec.tap_at_beat(1.0, 0, 100);
        rec.tap_at_beat(1.0, 1, 100);
        rec.tap_at_beat(1.0, 0, 100); // duplicado no adyacente tras ordenar
        assert_eq!(rec.to_chart(Some(0.25)).events.len(), 2);
        // Keys: Do grave (36) se graba plegado al rango jugable.
        let mut rec = TapRecorder::new(SongMode::Keys, f32::NAN);
        rec.tap_at_secs(0.0, 36, 100);
        let chart = rec.to_chart(None);
        assert_eq!(chart.events[0].target, 48);
        assert_eq!(chart.bpm, 120.0);
    }

    #[test]
    fn dificultad_muchas_notas_mismo_hueco() {
        // 50k notas en el mismo beat: no debe ser cuadrático ni duplicar.
        let events: Vec<ChartEvent> = (0..50_000)
            .map(|i| ChartEvent {
                beat: 0.0,
                target: (i % 24) as u8 + 48,
                velocity: 100,
                duration_beats: 0.0,
            })
            .collect();
        let out = apply_difficulty(events, ChartDifficulty::Completo);
        assert_eq!(out.len(), 24);
    }
    #[test]
    fn ids_duplicados_y_uri_spotify_mayusculas() {
        let mut lib = SongLibrary::default();
        let e1 = SongEntry::new("Una", SongOrigin::Grabada, SongMode::Pads, 120.0);
        let id1 = lib.add(e1.clone());
        let id2 = lib.add(e1);
        assert_ne!(id1, id2);
        assert_eq!(lib.entries.len(), 2);
        let link = parse_link("SPOTIFY:TRACK:4uLU6hMCjMI75M1A2tKUQC").unwrap();
        assert_eq!(link.kind, LinkKind::Track);
    }
}
