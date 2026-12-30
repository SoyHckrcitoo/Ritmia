//! Detección automática de dispositivo MIDI y autoasignación de teclas/pads.
//!
//! Al conectar, el nombre USB/MIDI se compara con perfiles de modelos
//! conocidos (Akai, Novation, Native Instruments, Arturia, Korg, Roland,
//! Yamaha, Alesis, M-Audio, Nektar…) y se propone la asignación completa:
//! rango de teclas por número de nota y pads según el layout típico del
//! modelo. Si no se reconoce, el asistente guiado deduce el mapa tocando
//! 4 pads/teclas indicados. La asignación se guarda por dispositivo
//! (ver `profile.rs`) y el learn manual queda como ajuste fino.
//!
//! Los layouts de pads son convenciones públicas de los controladores
//! (cromático 36–51 estilo MPC, rejilla tipo Launchpad, percusión
//! General MIDI); no se copia marca, textos ni assets de nadie.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceKind {
    Keys,
    Pads,
    Both,
    Unknown,
}

impl DeviceKind {
    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Keys => "Teclado",
            DeviceKind::Pads => "Pads",
            DeviceKind::Both => "Teclas + pads",
            DeviceKind::Unknown => "Sin reconocer",
        }
    }
}

/// Layout de pads propuesto para un perfil.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PadLayout {
    /// 16 pads cromáticos 36–51, fila inferior primero (estilo MPC/Maschine):
    /// la nota 36 es el pad inferior izquierdo (nuestro pad 13).
    ChromaticBottomUp16,
    /// 16 pads cromáticos 36–51, fila superior primero.
    ChromaticTopDown16,
    /// 8 pads cromáticos 36–43 en las dos filas inferiores.
    EightPads,
    /// Percusión General MIDI (36 kick, 38 snare, 42/46 hat, 39 clap…).
    GeneralMidi,
    /// Sin pads.
    None,
}

impl PadLayout {
    pub fn label(self) -> &'static str {
        match self {
            PadLayout::ChromaticBottomUp16 => "16 pads cromáticos (36–51, desde abajo)",
            PadLayout::ChromaticTopDown16 => "16 pads cromáticos (36–51, desde arriba)",
            PadLayout::EightPads => "8 pads cromáticos (36–43)",
            PadLayout::GeneralMidi => "Percusión General MIDI",
            PadLayout::None => "Sin pads",
        }
    }

    /// Nota MIDI asignada a cada pad de Ritmia (0 = arriba a la izquierda).
    pub fn pad_map(self) -> [Option<u8>; 16] {
        let mut map = [None; 16];
        match self {
            PadLayout::ChromaticBottomUp16 => {
                for pad in 0..16u8 {
                    let (row, col) = (pad / 4, pad % 4);
                    map[pad as usize] = Some(36 + (3 - row) * 4 + col);
                }
            }
            PadLayout::ChromaticTopDown16 => {
                for pad in 0..16u8 {
                    map[pad as usize] = Some(36 + pad);
                }
            }
            PadLayout::EightPads => {
                for i in 0..8u8 {
                    let pad = 8 + i; // dos filas inferiores
                    let (row, col) = (pad / 4, pad % 4);
                    map[pad as usize] = Some(36 + (3 - row) * 4 + col);
                }
            }
            PadLayout::GeneralMidi => {
                map = GM_PAD_NOTES.map(Some);
            }
            PadLayout::None => {}
        }
        map
    }
}

/// Notas General MIDI por pad de Ritmia. Columnas: kick, snare, hat, clap;
/// las filas bajan el tono. La primera fila es el kit básico GM:
/// 36 kick, 38 snare, 42 hat cerrado, 39 clap.
pub const GM_PAD_NOTES: [u8; 16] = [
    36, 38, 42, 39, // kick, snare, hat cerrado, clap
    35, 40, 46, 37, // kick acústico, snare eléctrico, hat abierto, aro
    41, 43, 44, 49, // tom grave, tom, pedal de hat, crash
    45, 47, 51, 57, // tom medio, tom agudo, ride, crash 2
];

/// Clasifica una nota de percusión General MIDI en (sonido, fila) de Ritmia:
/// sonido 0 kick, 1 snare, 2 hat, 3 clap. `None` si no es percusión GM.
///
/// Debe coincidir con `GM_PAD_NOTES`: si el dispositivo está asignado con
/// el layout GM, la nota 45 es el pad 12; sin asignar (canal 10) tiene que
/// caer en el mismo pad, y el chart importado (songs::gm_drum_to_pad)
/// también. Antes cada sitio mapeaba distinto y un crash/tom tocado en su
/// pad contaba como fallo.
pub fn classify_gm_note(note: u8) -> Option<(u8, u8)> {
    // Notas del layout GM: pad = fila·4 + sonido, igual que GM_PAD_NOTES.
    if let Some(pad) = GM_PAD_NOTES.iter().position(|&n| n == note) {
        return Some(((pad % 4) as u8, (pad / 4) as u8));
    }
    Some(match note {
        48 | 50 => (1, 3),  // tom agudo → pad del tom medio (47)
        53 | 59 => (2, 3),  // ride bell / ride 2 → pad del ride (51)
        52 | 55 => (3, 3),  // china / splash → pad del crash 2 (57)
        54 => (2, 2),       // pandereta → columna hat
        56 => (3, 2),       // cencerro → columna clap
        _ => return None,
    })
}

/// Pad de Ritmia para una nota GM (fila·4 + columna).
pub fn pad_for_gm_note(note: u8) -> Option<u8> {
    classify_gm_note(note).map(|(sound, row)| row * 4 + sound)
}

/// Asignación guardada por dispositivo (se serializa en el perfil).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceAssignment {
    /// Modelo detectado o «Dispositivo desconocido».
    pub model: String,
    /// Nombre del layout aplicado (para enseñar en la UI).
    #[serde(default)]
    pub layout: String,
    /// Nota MIDI de cada pad (None = sin asignar).
    pub pad_map: [Option<u8>; 16],
    /// Tecla más grave/aguda detectadas (rango real del instrumento).
    #[serde(default)]
    pub key_low: Option<u8>,
    #[serde(default)]
    pub key_high: Option<u8>,
    /// Transposición en semitonos: nota de Ritmia = nota recibida + esto.
    /// Sirve si el Do central del instrumento no envía la nota 60.
    #[serde(default)]
    pub transpose: i8,
    /// true si el usuario ya confirmó/corrigió la asignación en el asistente.
    #[serde(default)]
    pub confirmed: bool,
}

impl Default for DeviceAssignment {
    fn default() -> Self {
        Self {
            model: "Dispositivo desconocido".into(),
            layout: String::new(),
            pad_map: [None; 16],
            key_low: None,
            key_high: None,
            transpose: 0,
            confirmed: false,
        }
    }
}

impl DeviceAssignment {
    pub fn pad_for_note(&self, note: u8) -> Option<u8> {
        self.pad_map.iter().position(|&p| p == Some(note)).map(|i| i as u8)
    }

    pub fn assigned_pads(&self) -> usize {
        self.pad_map.iter().filter(|p| p.is_some()).count()
    }

    pub fn key_count(&self) -> Option<u8> {
        match (self.key_low, self.key_high) {
            (Some(lo), Some(hi)) if hi >= lo => Some(hi - lo + 1),
            _ => None,
        }
    }

    /// Asigna `note` a `pad` quitándola de cualquier otro pad (sin duplicados).
    pub fn learn_pad(&mut self, pad: u8, note: u8) {
        if (pad as usize) >= 16 {
            return; // pad inválido: no tocar la asignación existente
        }
        for p in self.pad_map.iter_mut() {
            if *p == Some(note) {
                *p = None;
            }
        }
        self.pad_map[pad as usize] = Some(note);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Confidence {
    /// Modelo concreto reconocido por nombre.
    Exact,
    /// Marca/tipo reconocido, modelo aproximado.
    Brand,
    /// Solo se deduce por el nombre genérico (nº de teclas, «pad»…).
    Generic,
    /// Nada reconocido: hace falta el asistente guiado.
    Unknown,
}

/// Resultado de detectar un dispositivo por su nombre MIDI.
#[derive(Clone, Debug)]
pub struct DetectedDevice {
    pub model: String,
    pub kind: DeviceKind,
    pub confidence: Confidence,
    pub assignment: DeviceAssignment,
}

struct ProfileDef {
    /// Patrones normalizados (minúsculas, sin puntuación) que deben aparecer.
    patterns: &'static [&'static str],
    model: &'static str,
    kind: DeviceKind,
    keys: Option<(u8, u8)>,
    pads: PadLayout,
    confidence: Confidence,
}

const fn keys_range(count: u8) -> (u8, u8) {
    // Rangos típicos: 25 Do–Do, 32 Fa–Do, 37 Do–Do, 49 Do–Do,
    // 61 Do–Do, 76 Mi–Sol, 88 La–Do (piano completo).
    match count {
        25 => (48, 72),
        32 => (41, 72),
        37 => (48, 84),
        49 => (36, 84),
        61 => (36, 96),
        76 => (28, 103),
        88 => (21, 108),
        _ => (48, 72),
    }
}

use Confidence::{Brand, Exact};
use DeviceKind::{Both, Keys, Pads};
use PadLayout::{ChromaticBottomUp16 as BU16, ChromaticTopDown16 as TD16, EightPads as P8, GeneralMidi as GM, None as NoPads};

/// Perfiles conocidos. El patrón más largo que coincida gana, así
/// «launchkey mini» vence a «launchkey» y «mpk mini» a «mpk».
const PROFILES: &[ProfileDef] = &[
    // --- Akai ---
    ProfileDef { patterns: &["mpk mini"], model: "Akai MPK Mini", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["mpk249", "mpk 249"], model: "Akai MPK249", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["mpk261", "mpk 261"], model: "Akai MPK261", kind: Both, keys: Some(keys_range(61)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["mpk"], model: "Akai MPK", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Brand },
    ProfileDef { patterns: &["mpd218", "mpd226", "mpd232", "mpd"], model: "Akai MPD", kind: Pads, keys: None, pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["mpc one", "mpc live", "mpc x", "mpc studio", "mpc key", "mpc"], model: "Akai MPC", kind: Pads, keys: None, pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["lpk25", "lpk"], model: "Akai LPK25", kind: Keys, keys: Some(keys_range(25)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["apc mini", "apc key", "apc40", "apc"], model: "Akai APC", kind: Pads, keys: None, pads: TD16, confidence: Brand },
    ProfileDef { patterns: &["akai"], model: "Akai (genérico)", kind: Both, keys: Some(keys_range(25)), pads: BU16, confidence: Brand },
    // --- Novation ---
    ProfileDef { patterns: &["launchpad"], model: "Novation Launchpad", kind: Pads, keys: None, pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["launchkey mini"], model: "Novation Launchkey Mini", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["launchkey 88"], model: "Novation Launchkey 88", kind: Both, keys: Some(keys_range(88)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["launchkey 61"], model: "Novation Launchkey 61", kind: Both, keys: Some(keys_range(61)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["launchkey 49"], model: "Novation Launchkey 49", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["launchkey 37"], model: "Novation Launchkey 37", kind: Both, keys: Some(keys_range(37)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["launchkey 25"], model: "Novation Launchkey 25", kind: Both, keys: Some(keys_range(25)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["launchkey"], model: "Novation Launchkey", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Brand },
    ProfileDef { patterns: &["launch control"], model: "Novation Launch Control", kind: Pads, keys: None, pads: P8, confidence: Brand },
    ProfileDef { patterns: &["impulse"], model: "Novation Impulse", kind: Both, keys: Some(keys_range(49)), pads: P8, confidence: Brand },
    ProfileDef { patterns: &["novation"], model: "Novation (genérico)", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Brand },
    // --- Native Instruments ---
    ProfileDef { patterns: &["maschine"], model: "NI Maschine", kind: Pads, keys: None, pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["komplete kontrol m32"], model: "NI Komplete Kontrol M32", kind: Keys, keys: Some(keys_range(32)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["komplete kontrol a25", "komplete kontrol s25"], model: "NI Komplete Kontrol 25", kind: Keys, keys: Some(keys_range(25)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["komplete kontrol a49", "komplete kontrol s49"], model: "NI Komplete Kontrol 49", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["komplete kontrol a61", "komplete kontrol s61"], model: "NI Komplete Kontrol 61", kind: Keys, keys: Some(keys_range(61)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["komplete kontrol s88"], model: "NI Komplete Kontrol S88", kind: Keys, keys: Some(keys_range(88)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["komplete kontrol"], model: "NI Komplete Kontrol", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Brand },
    // --- Arturia ---
    ProfileDef { patterns: &["minilab"], model: "Arturia MiniLab", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["beatstep"], model: "Arturia BeatStep", kind: Pads, keys: None, pads: GM, confidence: Exact },
    ProfileDef { patterns: &["keylab 88", "keylab essential 88", "keylab mk2 88"], model: "Arturia KeyLab 88", kind: Both, keys: Some(keys_range(88)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["keylab 61", "keylab essential 61", "keylab mk2 61"], model: "Arturia KeyLab 61", kind: Both, keys: Some(keys_range(61)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["keylab 49", "keylab essential 49", "keylab mk2 49"], model: "Arturia KeyLab 49", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["keylab"], model: "Arturia KeyLab", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Brand },
    ProfileDef { patterns: &["keystep 37"], model: "Arturia KeyStep 37", kind: Keys, keys: Some(keys_range(37)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["keystep"], model: "Arturia KeyStep", kind: Keys, keys: Some(keys_range(32)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["microfreak", "minifreak"], model: "Arturia Freak", kind: Keys, keys: Some(keys_range(25)), pads: NoPads, confidence: Brand },
    ProfileDef { patterns: &["arturia"], model: "Arturia (genérico)", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Brand },
    // --- Korg ---
    ProfileDef { patterns: &["nanokey"], model: "Korg nanoKEY", kind: Keys, keys: Some(keys_range(25)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["nanopad"], model: "Korg nanoPAD", kind: Pads, keys: None, pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["microkey 61"], model: "Korg microKEY 61", kind: Keys, keys: Some(keys_range(61)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["microkey 49"], model: "Korg microKEY 49", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["microkey 37"], model: "Korg microKEY 37", kind: Keys, keys: Some(keys_range(37)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["microkey"], model: "Korg microKEY", kind: Keys, keys: Some(keys_range(25)), pads: NoPads, confidence: Brand },
    ProfileDef { patterns: &["taktile"], model: "Korg taktile", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Brand },
    ProfileDef { patterns: &["korg"], model: "Korg (genérico)", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Brand },
    // --- Roland ---
    ProfileDef { patterns: &["spd"], model: "Roland SPD", kind: Pads, keys: None, pads: GM, confidence: Exact },
    ProfileDef { patterns: &["handsonic"], model: "Roland HandSonic", kind: Pads, keys: None, pads: GM, confidence: Exact },
    ProfileDef { patterns: &["a 88", "rd 88", "fp 90", "fp 60", "fp 30", "fp 10"], model: "Roland piano 88", kind: Keys, keys: Some(keys_range(88)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["a 49"], model: "Roland A-49", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["juno", "fantom", "gaia", "roland"], model: "Roland (genérico)", kind: Keys, keys: Some(keys_range(61)), pads: NoPads, confidence: Brand },
    // --- Yamaha ---
    ProfileDef { patterns: &["reface"], model: "Yamaha reface", kind: Keys, keys: Some(keys_range(37)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["mx49"], model: "Yamaha MX49", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["mx61"], model: "Yamaha MX61", kind: Keys, keys: Some(keys_range(61)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["p 45", "p 125", "p 225", "dgx", "yamaha"], model: "Yamaha (genérico)", kind: Keys, keys: Some(keys_range(88)), pads: NoPads, confidence: Brand },
    // --- Alesis ---
    ProfileDef { patterns: &["samplepad", "strike", "nitro", "surge", "turbo mesh"], model: "Alesis batería/pads", kind: Pads, keys: None, pads: GM, confidence: Exact },
    ProfileDef { patterns: &["v25", "vi25"], model: "Alesis V25", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["v49", "vi49"], model: "Alesis V49", kind: Both, keys: Some(keys_range(49)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["v61", "vi61"], model: "Alesis V61", kind: Both, keys: Some(keys_range(61)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["q88"], model: "Alesis Q88", kind: Keys, keys: Some(keys_range(88)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["q49"], model: "Alesis Q49", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["alesis"], model: "Alesis (genérico)", kind: Both, keys: Some(keys_range(49)), pads: P8, confidence: Brand },
    // --- M-Audio ---
    ProfileDef { patterns: &["keystation 88", "hammer 88"], model: "M-Audio 88 teclas", kind: Keys, keys: Some(keys_range(88)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["keystation 61"], model: "M-Audio Keystation 61", kind: Keys, keys: Some(keys_range(61)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["keystation 49"], model: "M-Audio Keystation 49", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["keystation 32"], model: "M-Audio Keystation 32", kind: Keys, keys: Some(keys_range(32)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["keystation"], model: "M-Audio Keystation", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Brand },
    ProfileDef { patterns: &["oxygen pro 61", "oxygen 61"], model: "M-Audio Oxygen 61", kind: Both, keys: Some(keys_range(61)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["oxygen pro 49", "oxygen 49"], model: "M-Audio Oxygen 49", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Exact },
    ProfileDef { patterns: &["oxygen pro mini", "oxygen 25"], model: "M-Audio Oxygen 25", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["oxygen", "axiom", "code"], model: "M-Audio controlador", kind: Both, keys: Some(keys_range(49)), pads: BU16, confidence: Brand },
    ProfileDef { patterns: &["m audio", "maudio"], model: "M-Audio (genérico)", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Brand },
    // --- Nektar ---
    ProfileDef { patterns: &["impact lx88", "gx88", "se88"], model: "Nektar 88 teclas", kind: Keys, keys: Some(keys_range(88)), pads: NoPads, confidence: Exact },
    ProfileDef { patterns: &["impact lx61", "gx61", "se61", "lx61"], model: "Nektar 61 teclas", kind: Both, keys: Some(keys_range(61)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["impact lx49", "gx49", "se49", "lx49"], model: "Nektar 49 teclas", kind: Both, keys: Some(keys_range(49)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["impact lx25", "se25", "lx25"], model: "Nektar 25 teclas", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Exact },
    ProfileDef { patterns: &["panorama"], model: "Nektar Panorama", kind: Both, keys: Some(keys_range(61)), pads: BU16, confidence: Brand },
    ProfileDef { patterns: &["nektar"], model: "Nektar (genérico)", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Brand },
    // --- Otros frecuentes ---
    ProfileDef { patterns: &["keylab", "minilab"], model: "Arturia (genérico)", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Brand },
    ProfileDef { patterns: &["studiologic", "numa"], model: "Studiologic", kind: Keys, keys: Some(keys_range(88)), pads: NoPads, confidence: Brand },
    ProfileDef { patterns: &["casio"], model: "Casio", kind: Keys, keys: Some(keys_range(61)), pads: NoPads, confidence: Brand },
    ProfileDef { patterns: &["donner", "dep 20", "dck"], model: "Donner", kind: Both, keys: Some(keys_range(49)), pads: P8, confidence: Brand },
    ProfileDef { patterns: &["worlde", "easykey", "panda mini"], model: "Worlde", kind: Both, keys: Some(keys_range(25)), pads: P8, confidence: Brand },
    ProfileDef { patterns: &["icon pro", "icon ikeys", "ikeys"], model: "iCON", kind: Keys, keys: Some(keys_range(49)), pads: NoPads, confidence: Brand },
];

/// Normaliza un nombre de puerto: minúsculas, sin puntuación, espacios únicos.
/// «MPK mini mk3» → «mpk mini mk3»; «Launchkey-49 MK3» → «launchkey 49 mk3».
pub fn normalize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_space = true;
    for ch in name.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Nº de teclas si el nombre lo dice («…49…», «88-key»…).
fn key_count_in_name(normalized: &str) -> Option<u8> {
    for token in normalized.split(' ') {
        if let Ok(n) = token.parse::<u8>() {
            if matches!(n, 25 | 32 | 37 | 49 | 61 | 76 | 88) {
                return Some(n);
            }
        }
        // Pegado a letras: «lx49», «a88»…
        let digits: String = token.chars().skip_while(|c| !c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u8>() {
            if matches!(n, 25 | 32 | 37 | 49 | 61 | 76 | 88) {
                return Some(n);
            }
        }
    }
    None
}

fn assignment_from(model: &str, keys: Option<(u8, u8)>, pads: PadLayout) -> DeviceAssignment {
    DeviceAssignment {
        model: model.to_string(),
        layout: pads.label().to_string(),
        pad_map: pads.pad_map(),
        key_low: keys.map(|k| k.0),
        key_high: keys.map(|k| k.1),
        transpose: 0,
        confirmed: false,
    }
}

/// Detecta el dispositivo por su nombre MIDI y propone su asignación.
/// Nunca falla: si no reconoce nada devuelve `Confidence::Unknown` y el
/// asistente guiado debe deducir el mapa.
pub fn detect(name: &str) -> DetectedDevice {
    let normalized = normalize_name(name);
    // Gana el perfil exacto sobre el de marca, y dentro de la misma
    // confianza el patrón más largo («launchkey mini» > «launchkey»).
    let mut best: Option<(&ProfileDef, (u8, usize))> = None;
    for def in PROFILES {
        for pat in def.patterns {
            if normalized.contains(pat) {
                let score = (u8::from(def.confidence == Confidence::Exact), pat.len());
                if best.map(|(_, s)| score > s).unwrap_or(true) {
                    best = Some((def, score));
                }
            }
        }
    }
    if let Some((def, _)) = best {
        // Si el nombre dice otro nº de teclas que el perfil, manda el nombre.
        let keys = match (def.keys, key_count_in_name(&normalized)) {
            (Some(_), Some(n)) => Some(keys_range(n)),
            (k, _) => k,
        };
        return DetectedDevice {
            model: def.model.to_string(),
            kind: def.kind,
            confidence: def.confidence,
            assignment: assignment_from(def.model, keys, def.pads),
        };
    }
    // Genéricos por palabras del nombre. Por tokens, no por subcadena:
    // «monkey» no es un teclado ni «thinkpad» un controlador de pads.
    let tokens: Vec<&str> = normalized.split(' ').filter(|t| !t.is_empty()).collect();
    let has_pad = tokens.iter().any(|t| {
        matches!(*t, "pad" | "pads" | "drum" | "drums" | "percussion")
            || (t.ends_with("pad") && *t != "thinkpad")
            || t.starts_with("pad")
    });
    let has_keys = tokens.iter().any(|t| {
        matches!(*t, "key" | "keys" | "keyboard" | "piano") || t.starts_with("key")
    });
    if has_pad || has_keys {
        let count = key_count_in_name(&normalized).unwrap_or(49);
        let kind = match (has_keys, has_pad) {
            (true, true) => Both,
            (true, false) => Keys,
            _ => Pads,
        };
        let model = format!("Controlador genérico ({})", kind.label().to_lowercase());
        return DetectedDevice {
            model: model.clone(),
            kind,
            confidence: Confidence::Generic,
            assignment: assignment_from(
                &model,
                if has_keys { Some(keys_range(count)) } else { None },
                if has_pad { BU16 } else { NoPads },
            ),
        };
    }
    if let Some(count) = key_count_in_name(&normalized) {
        let model = format!("Teclado genérico de {count} teclas");
        return DetectedDevice {
            model: model.clone(),
            kind: Keys,
            confidence: Confidence::Generic,
            assignment: assignment_from(&model, Some(keys_range(count)), NoPads),
        };
    }
    DetectedDevice {
        model: "Dispositivo desconocido".into(),
        kind: DeviceKind::Unknown,
        confidence: Confidence::Unknown,
        assignment: DeviceAssignment::default(),
    }
}

// ---------- asistente guiado para desconocidos ----------

/// Pads que pide el asistente, en orden: fila inferior de izquierda a derecha.
pub const WIZARD_PAD_ORDER: [u8; 4] = [12, 13, 14, 15];

/// Deduce el mapa de pads a partir de las 4 notas tocadas en la fila
/// inferior (izquierda → derecha). Devuelve (mapa, explicación).
pub fn deduce_pad_map(taps: [u8; 4]) -> ([Option<u8>; 16], String) {
    let mut map = [None; 16];
    // Misma nota tocada dos veces (despiste o dos pads con la misma
    // nota): deducir un layout dejaría un pad fantasma inalcanzable.
    // Se guardan solo los pads distintos y se avisa para repetir.
    let mut seen: Vec<u8> = Vec::new();
    let mut repeated = false;
    for (i, note) in taps.iter().enumerate() {
        if seen.contains(note) {
            repeated = true;
        } else {
            seen.push(*note);
            map[WIZARD_PAD_ORDER[i] as usize] = Some(*note);
        }
    }
    if repeated {
        return (
            map,
            "Has tocado dos veces la misma nota: guardados los pads distintos; repite el asistente o asigna el resto con «Asignar»"
                .into(),
        );
    }
    map = [None; 16];
    // Firma General MIDI: kick/snare/hat/clap en algún orden reconocible.
    let gm_hits = taps.iter().filter(|n| classify_gm_note(**n).is_some()).count();
    let consecutive = taps.windows(2).all(|w| w[1] as i16 - w[0] as i16 == 1);
    if gm_hits >= 3 && taps.contains(&36) && taps.contains(&38) && !consecutive {
        map = GM_PAD_NOTES.map(Some);
        for (i, note) in taps.iter().enumerate() {
            let pad = WIZARD_PAD_ORDER[i];
            for p in map.iter_mut() {
                if *p == Some(*note) {
                    *p = None;
                }
            }
            map[pad as usize] = Some(*note);
        }
        return (map, "Layout General MIDI detectado (kick/snare/hat/clap)".into());
    }
    let diffs = [taps[1] as i16 - taps[0] as i16, taps[2] as i16 - taps[1] as i16, taps[3] as i16 - taps[2] as i16];
    if diffs.iter().all(|d| *d == diffs[0]) && diffs[0] != 0 {
        let step = diffs[0];
        // Progresión regular: extrapola las 4 filas con el mismo paso.
        for pad in 0..16u8 {
            let (row, col) = ((pad / 4) as i16, (pad % 4) as i16);
            let note = taps[0] as i16 + (3 - row) * 4 * step + col * step;
            if (0..=127).contains(&note) {
                map[pad as usize] = Some(note as u8);
            }
        }
        let desc = if step == 1 {
            format!("16 pads cromáticos desde la nota {}", taps[0])
        } else if step == -1 {
            format!("16 pads cromáticos en espejo desde la nota {}", taps[0])
        } else {
            format!("Pads en progresión de {step} semitonos desde la nota {}", taps[0])
        };
        return (map, desc);
    }
    // Sin patrón: se guardan los 4 tocados y el resto se asigna con learn.
    for (i, note) in taps.iter().enumerate() {
        map[WIZARD_PAD_ORDER[i] as usize] = Some(*note);
    }
    (map, "Sin patrón claro: guardados los 4 pads tocados; asigna el resto con «Asignar»".into())
}

/// Deduce rango y transposición de teclas: el asistente pide, en orden,
/// la tecla más grave, la más aguda, el Do central y cualquier tecla negra.
/// Devuelve (key_low, key_high, transpose, explicación).
pub fn deduce_keys(taps: [u8; 4]) -> (Option<u8>, Option<u8>, i8, String) {
    let (low, high, middle_c, black) = (taps[0], taps[1], taps[2], taps[3]);
    let (lo, hi) = if low <= high { (low, high) } else { (high, low) };
    let count = hi - lo + 1;
    // El tercer toque debe ser un Do dentro del rango. Si no lo es
    // (despiste al tocar), transponer por semitonos sueltos desplazaría
    // TODAS las notas de clase y el teclado quedaría desafinado en el
    // juego: mejor no transponer y avisar para repetir el asistente.
    let mut warnings: Vec<String> = Vec::new();
    let transpose = if middle_c % 12 != 0 {
        warnings.push(format!(
            "el tercer toque (nota {middle_c}) no es un Do: no se transpone, repite el asistente tocando el Do central"
        ));
        0
    } else if !(lo..=hi).contains(&middle_c) {
        warnings.push(format!(
            "el Do central tocado (nota {middle_c}) queda fuera del rango {lo}–{hi}: no se transpone, repite el asistente"
        ));
        0
    } else {
        // Si su Do central no envía 60, transponemos por octavas.
        (60i16 - middle_c as i16).clamp(-24, 24) as i8
    };
    if !matches!(black % 12, 1 | 3 | 6 | 8 | 10) || !(lo..=hi).contains(&black) {
        warnings.push(format!(
            "el cuarto toque (nota {black}) no parece una tecla negra del rango"
        ));
    }
    if lo == hi {
        warnings.push("la tecla más grave y la más aguda son la misma".into());
    }
    let mut desc = if transpose == 0 && warnings.is_empty() {
        format!("{count} teclas, de la nota {lo} a la {hi}; Do central correcto (60)")
    } else if transpose != 0 {
        format!("{count} teclas, de la nota {lo} a la {hi}; Do central en {middle_c}, transposición {transpose:+} semitonos")
    } else {
        format!("{count} teclas, de la nota {lo} a la {hi}")
    };
    if !warnings.is_empty() {
        desc = format!("{desc}; ojo: {}", warnings.join("; "));
    }
    (Some(lo), Some(hi), transpose, desc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres_reales_tipicos() {
        let cases: &[(&str, &str, DeviceKind)] = &[
            ("MPK mini mk3", "Akai MPK Mini", Both),
            ("Akai MPK249", "Akai MPK249", Both),
            ("MPD218", "Akai MPD", Pads),
            ("MPC One", "Akai MPC", Pads),
            ("Launchpad Mini MK3", "Novation Launchpad", Pads),
            ("Launchkey 49 MK3", "Novation Launchkey 49", Both),
            ("Launchkey Mini MK3", "Novation Launchkey Mini", Both),
            ("Maschine Mikro MK3", "NI Maschine", Pads),
            ("Komplete Kontrol A49", "NI Komplete Kontrol 49", Keys),
            ("Komplete Kontrol M32", "NI Komplete Kontrol M32", Keys),
            ("Arturia MiniLab mkII", "Arturia MiniLab", Both),
            ("BeatStep Pro", "Arturia BeatStep", Pads),
            ("KeyLab Essential 61", "Arturia KeyLab 61", Both),
            ("nanoKEY2", "Korg nanoKEY", Keys),
            ("nanoPAD2", "Korg nanoPAD", Pads),
            ("microKEY-49", "Korg microKEY 49", Keys),
            ("Roland FP-30X", "Roland piano 88", Keys),
            ("SPD-SX", "Roland SPD", Pads),
            ("Yamaha P-125", "Yamaha (genérico)", Keys),
            ("reface CP", "Yamaha reface", Keys),
            ("Alesis V49", "Alesis V49", Both),
            ("SamplePad Pro", "Alesis batería/pads", Pads),
            ("Keystation 61 MK3", "M-Audio Keystation 61", Keys),
            ("Oxygen Pro 49", "M-Audio Oxygen 49", Both),
            ("Impact LX61+", "Nektar 61 teclas", Both),
            ("USB MIDI Keyboard 49", "Controlador genérico (teclado)", Keys),
            ("MIDI Pad Controller", "Controlador genérico (pads)", Pads),
        ];
        for (name, model, kind) in cases {
            let d = detect(name);
            assert_eq!(&d.model, model, "nombre «{name}»");
            assert_eq!(d.kind, *kind, "nombre «{name}»");
            assert_ne!(d.confidence, Confidence::Unknown, "nombre «{name}»");
        }
    }

    #[test]
    fn desconocido_pide_asistente() {
        let d = detect("Dispositivo USB 1234");
        assert_eq!(d.confidence, Confidence::Unknown);
        assert_eq!(d.kind, DeviceKind::Unknown);
        assert_eq!(d.assignment.assigned_pads(), 0);
    }

    #[test]
    fn rangos_de_teclas_por_tamano() {
        assert_eq!(detect("Launchkey 25").assignment.key_count(), Some(25));
        assert_eq!(detect("Launchkey 88").assignment.key_count(), Some(88));
        let a = detect("Keystation 61").assignment;
        assert_eq!((a.key_low, a.key_high), (Some(36), Some(96)));
        // El nº de teclas del nombre manda sobre el perfil de marca.
        assert_eq!(detect("Novation Launchkey 37").assignment.key_count(), Some(37));
    }

    #[test]
    fn layouts_de_pads() {
        // MPC/Maschine: nota 36 = pad inferior izquierdo (nuestro 13º, índice 12).
        let mpc = detect("MPC One").assignment;
        assert_eq!(mpc.pad_for_note(36), Some(12));
        assert_eq!(mpc.pad_for_note(51), Some(3));
        assert_eq!(mpc.assigned_pads(), 16);
        // 8 pads: solo filas inferiores.
        let mini = detect("MPK mini").assignment;
        assert_eq!(mini.assigned_pads(), 8);
        assert_eq!(mini.pad_for_note(36), Some(12));
        assert_eq!(mini.pad_for_note(43), Some(11));
        // General MIDI: kick/snare/hat/clap en la primera fila.
        let gm = detect("BeatStep").assignment;
        assert_eq!(gm.pad_for_note(36), Some(0));
        assert_eq!(gm.pad_for_note(38), Some(1));
        assert_eq!(gm.pad_for_note(42), Some(2));
        assert_eq!(gm.pad_for_note(39), Some(3));
        assert_eq!(gm.pad_for_note(46), Some(6));
    }

    #[test]
    fn clasificacion_gm() {
        assert_eq!(pad_for_gm_note(36), Some(0)); // kick
        assert_eq!(pad_for_gm_note(38), Some(1)); // snare
        assert_eq!(pad_for_gm_note(42), Some(2)); // hat cerrado
        assert_eq!(pad_for_gm_note(46), Some(6)); // hat abierto
        assert_eq!(pad_for_gm_note(39), Some(3)); // clap
        assert_eq!(pad_for_gm_note(60), None); // Do central no es percusión
        // Sin duplicados en el mapa GM.
        let mut notes = GM_PAD_NOTES.to_vec();
        notes.sort_unstable();
        notes.dedup();
        assert_eq!(notes.len(), 16);
    }

    #[test]
    fn asistente_deduce_cromatico() {
        let (map, desc) = deduce_pad_map([36, 37, 38, 39]);
        assert!(desc.contains("cromáticos"), "{desc}");
        let a = DeviceAssignment { pad_map: map, ..Default::default() };
        assert_eq!(a.pad_for_note(36), Some(12));
        assert_eq!(a.pad_for_note(51), Some(3));
        assert_eq!(a.assigned_pads(), 16);
        // Base distinta (p. ej. pads desde la nota 48).
        let (map2, _) = deduce_pad_map([48, 49, 50, 51]);
        assert_eq!(map2[12], Some(48));
        assert_eq!(map2[0], Some(60));
    }

    #[test]
    fn asistente_deduce_gm_y_sin_patron() {
        let (map, desc) = deduce_pad_map([36, 38, 42, 39]);
        assert!(desc.contains("General MIDI"), "{desc}");
        assert_eq!(map[12], Some(36));
        assert_eq!(map[13], Some(38));
        let (map2, desc2) = deduce_pad_map([60, 64, 67, 71]);
        assert!(desc2.contains("Sin patrón"), "{desc2}");
        assert_eq!(map2.iter().filter(|p| p.is_some()).count(), 4);
    }

    #[test]
    fn asistente_deduce_teclas_y_transposicion() {
        let (lo, hi, tr, _) = deduce_keys([48, 72, 60, 61]);
        assert_eq!((lo, hi, tr), (Some(48), Some(72), 0));
        // Do central enviando 48: hay que subir una octava.
        let (_, _, tr2, desc) = deduce_keys([36, 60, 48, 49]);
        assert_eq!(tr2, 12);
        assert!(desc.contains("+12"), "{desc}");
    }

    #[test]
    fn learn_sin_duplicados() {
        let mut a = detect("Launchpad").assignment;
        a.learn_pad(0, 36);
        assert_eq!(a.pad_for_note(36), Some(0));
        assert_eq!(a.pad_map[12], None);
    }

    #[test]
    fn normalizacion_de_nombres() {
        assert_eq!(normalize_name("  Launchkey-49  MK3 "), "launchkey 49 mk3");
        assert_eq!(normalize_name("MPK mini mk3"), "mpk mini mk3");
    }
    #[test]
    fn gm_clasificacion_coincide_con_layout() {
        // Cada nota del layout GM cae en su propio pad también sin asignar.
        for (pad, note) in GM_PAD_NOTES.iter().enumerate() {
            assert_eq!(pad_for_gm_note(*note), Some(pad as u8), "nota {note}");
        }
        assert_eq!(pad_for_gm_note(49), Some(11)); // crash
        assert_eq!(pad_for_gm_note(45), Some(12)); // tom grave
        assert_eq!(pad_for_gm_note(54), Some(10)); // pandereta, columna hat
    }

    #[test]
    fn learn_pad_invalido_no_borra() {
        let mut a = detect("Launchpad").assignment;
        let before = a.pad_map;
        a.learn_pad(16, 36);
        a.learn_pad(255, 40);
        assert_eq!(a.pad_map, before);
    }

    #[test]
    fn asistente_pads_repetidos_y_teclas_despiste() {
        let (map, desc) = deduce_pad_map([36, 36, 38, 42]);
        assert!(desc.contains("dos veces"), "{desc}");
        assert_eq!(map.iter().filter(|p| p.is_some()).count(), 3);
        // Tercer toque que no es Do: nada de transponer semitonos sueltos.
        let (_, _, tr, desc) = deduce_keys([48, 72, 62, 61]);
        assert_eq!(tr, 0);
        assert!(desc.contains("no es un Do"), "{desc}");
        // Do fuera del rango tocado.
        let (_, _, tr, desc) = deduce_keys([48, 72, 36, 61]);
        assert_eq!(tr, 0);
        assert!(desc.contains("fuera del rango"), "{desc}");
    }

    #[test]
    fn genericos_sin_falsos_positivos() {
        assert_eq!(detect("Monkey MIDI").confidence, Confidence::Unknown);
        assert_eq!(detect("ThinkPad MIDI").confidence, Confidence::Unknown);
        assert_eq!(detect("DrumPad USB").kind, Pads);
        assert_eq!(detect("padKONTROL").kind, Pads);
    }
}
