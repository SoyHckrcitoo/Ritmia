//! Catálogo de lecciones originales de Ritmia: 12 Keys + 12 Pads.
//!
//! Keys: `target` es la nota MIDI (rango del piano visual C3=48 .. B4=71).
//! Pads: `target` es el índice de pad 0..15 (fila mayor, arriba a la izquierda).
//! Columnas de pads: 0=kick, 1=snare, 2=hat, 3=clap. La fila cambia el tono.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Keys,
    Pads,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Keys => "Keys",
            Mode::Pads => "Pads",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
    /// Tiempo objetivo en pulsos (beats) desde el inicio de la lección.
    pub beat: f32,
    /// Nota MIDI (Keys) o índice de pad 0..15 (Pads).
    pub target: u8,
}

#[derive(Clone, Debug)]
pub struct Lesson {
    pub id: &'static str,
    pub mode: Mode,
    pub title: &'static str,
    pub desc: &'static str,
    pub bpm: f32,
    /// 1..=5
    pub difficulty: u8,
    /// Drill repetible: bucle infinito hasta salir/terminar.
    pub drill: bool,
    pub genre: &'static str,
    pub events: Vec<Event>,
}

impl Lesson {
    pub fn total_beats(&self) -> f32 {
        self.events.iter().map(|e| e.beat).fold(0.0, f32::max) + 2.0
    }
}

pub const KEYS_LOW: u8 = 48; // C3
pub const KEYS_HIGH: u8 = 71; // B4

fn seq(targets: &[u8], start: f32, step: f32, repeats: usize) -> Vec<Event> {
    let mut v = Vec::new();
    let mut beat = start;
    for _ in 0..repeats {
        for &t in targets {
            v.push(Event { beat, target: t });
            beat += step;
        }
    }
    v
}

fn pattern(steps: &[(f32, u8)], bars: usize, beats_per_bar: f32) -> Vec<Event> {
    let mut v = Vec::new();
    for bar in 0..bars {
        let off = bar as f32 * beats_per_bar;
        for &(b, t) in steps {
            v.push(Event { beat: off + b, target: t });
        }
    }
    v
}

fn chords(list: &[(f32, &[u8])], repeats: usize, span: f32) -> Vec<Event> {
    let mut v = Vec::new();
    for r in 0..repeats {
        let off = r as f32 * span;
        for &(b, notes) in list {
            for &n in notes {
                v.push(Event { beat: off + b, target: n });
            }
        }
    }
    v.sort_by(|a, b| a.beat.partial_cmp(&b.beat).unwrap());
    v
}

fn keys(id: &'static str, genre: &'static str, title: &'static str, desc: &'static str, bpm: f32, difficulty: u8, drill: bool, events: Vec<Event>) -> Lesson {
    Lesson { id, mode: Mode::Keys, title, desc, bpm, difficulty, drill, genre, events }
}

fn pads(id: &'static str, genre: &'static str, title: &'static str, desc: &'static str, bpm: f32, difficulty: u8, drill: bool, events: Vec<Event>) -> Lesson {
    Lesson { id, mode: Mode::Pads, title, desc, bpm, difficulty, drill, genre, events }
}

// Pads fila inferior (la más cercana): kick/snare/hat/clap
const K: u8 = 12;
const S: u8 = 13;
const H: u8 = 14;
const C: u8 = 15;

pub fn all_lessons() -> Vec<Lesson> {
    vec![
        // ---------------- KEYS ----------------
        keys("keys-01", "pop", "Primeras teclas", "Do, Re y Mi a pulso tranquilo. Una nota por tiempo.", 60.0, 1, false,
            seq(&[60, 62, 64, 62], 0.0, 1.0, 4)),
        keys("keys-02", "ambient", "Escala de Do mayor", "Sube y baja la escala completa, sin prisa.", 66.0, 1, false,
            seq(&[60, 62, 64, 65, 67, 69, 71, 69, 67, 65, 64, 62], 0.0, 1.0, 2)),
        keys("keys-03", "funk", "Saltos e intervalos", "Terceras y quintas: entrena el ojo y el dedo.", 72.0, 2, false,
            seq(&[60, 64, 62, 65, 64, 67, 65, 69, 67, 64, 65, 62], 0.0, 1.0, 2)),
        keys("keys-04", "electrónica", "Drill de escala a corcheas", "Ejercicio repetible: escala a corcheas en bucle hasta que salgas.", 80.0, 2, true,
            seq(&[60, 62, 64, 65, 67, 65, 64, 62], 0.0, 0.5, 2)),
        keys("keys-05", "R&B", "Primeros acordes", "Tríadas de Do, Fa y Sol. Toca las tres notas a la vez.", 64.0, 2, false,
            chords(&[(0.0, &[60, 64, 67]), (2.0, &[65, 69, 72 - 12 + 12]), (4.0, &[67, 71, 62 + 12]), (6.0, &[60, 64, 67])], 2, 8.0)
                .into_iter().map(|mut e| { if e.target > KEYS_HIGH { e.target -= 12; } e }).collect()),
        keys("keys-06", "pop", "Melodía del faro", "Melodía original sencilla en Do mayor.", 76.0, 2, false,
            pattern(&[(0.0,60),(1.0,64),(2.0,67),(3.0,64),(4.0,65),(5.0,64),(6.0,62),(7.0,60),
                      (8.0,60),(9.0,64),(10.0,67),(11.0,69),(12.0,67),(13.0,64),(14.0,62),(15.0,64)], 2, 16.0)),
        keys("keys-07", "hip-hop", "Mano izquierda: el bajo", "Raíces graves con la izquierda: Do, Sol, Fa, Sol.", 72.0, 2, false,
            seq(&[48, 55, 53, 55], 0.0, 2.0, 4)),
        keys("keys-08", "latin", "Dos manos alternadas", "Bajo con la izquierda, respuesta con la derecha.", 80.0, 3, false,
            pattern(&[(0.0,48),(1.0,64),(2.0,55),(3.0,67),(4.0,53),(5.0,65),(6.0,55),(7.0,62)], 4, 8.0)),
        keys("keys-09", "house", "Drill de arpegios", "Ejercicio repetible: arpegios Do–Fa–Sol en bucle.", 88.0, 3, true,
            seq(&[60, 64, 67, 64, 65, 69, 65, 69, 67, 71, 67, 71], 0.0, 0.5, 2)),
        keys("keys-10", "funk", "Teclas negras", "Pentatónica con sostenidos: suena bien casi siempre.", 84.0, 3, false,
            seq(&[61, 63, 66, 68, 70, 68, 66, 63], 0.0, 0.75, 3)),
        keys("keys-11", "rock", "Melodía a dos manos", "Bajo en los tiempos fuertes y melodía encima.", 92.0, 4, false,
            pattern(&[(0.0,48),(0.0,64),(1.0,67),(2.0,55),(2.0,69),(3.0,67),
                      (4.0,53),(4.0,65),(5.0,69),(6.0,55),(6.0,71),(7.0,67)], 3, 8.0)),
        keys("keys-12", "techno", "Final Keys: velocidad", "Todo junto y más rápido. ¿Tres estrellas?", 104.0, 5, false,
            seq(&[60, 64, 67, 71, 69, 67, 65, 64, 62, 65, 69, 67, 64, 62, 60, 62], 0.0, 0.5, 3)),
        // ---------------- PADS ----------------
        pads("pads-01", "hip-hop", "Kick y snare", "El pulso básico: bombo y caja alternando.", 70.0, 1, false,
            pattern(&[(0.0,K),(1.0,S),(2.0,K),(3.0,S)], 4, 4.0)),
        pads("pads-02", "house", "Añade el hat", "Charleston en cada tiempo sobre kick y snare.", 76.0, 1, false,
            pattern(&[(0.0,K),(0.0,H),(1.0,S),(1.0,H),(2.0,K),(2.0,H),(3.0,S),(3.0,H)], 4, 4.0)),
        pads("pads-03", "techno", "Hat a corcheas", "El hat marca las corcheas; kick y snare aguantan.", 80.0, 2, false,
            pattern(&[(0.0,K),(0.0,H),(0.5,H),(1.0,S),(1.0,H),(1.5,H),(2.0,K),(2.0,H),(2.5,H),(3.0,S),(3.0,H),(3.5,H)], 4, 4.0)),
        pads("pads-04", "electrónica", "Drill de pulso", "Ejercicio repetible: kick–snare en bucle, sube el tempo tú.", 84.0, 2, true,
            pattern(&[(0.0,K),(1.0,S),(2.0,K),(2.5,K),(3.0,S)], 2, 4.0)),
        pads("pads-05", "afrobeats", "Clap en el 2 y el 4", "Sustituye la caja por palmas en los tiempos débiles.", 86.0, 2, false,
            pattern(&[(0.0,K),(1.0,C),(2.0,K),(2.5,H),(3.0,C)], 4, 4.0)),
        pads("pads-06", "breakbeat", "Kick sincopado", "El bombo se adelanta: siente el contratiempo.", 88.0, 3, false,
            pattern(&[(0.0,K),(0.75,K),(1.0,S),(2.0,K),(2.75,K),(3.0,S),(3.5,H)], 4, 4.0)),
        pads("pads-07", "latin", "Dos filas", "Usa también la fila de encima: mismo sonido, otro tono.", 90.0, 3, false,
            pattern(&[(0.0,K),(1.0,S),(2.0,8),(3.0,9),(4.0,K),(5.0,S),(6.0,8),(7.0,C)], 3, 8.0)),
        pads("pads-08", "drum and bass", "Drill de hats", "Ejercicio repetible: hats a semicorcheas con kick y snare.", 92.0, 3, true,
            pattern(&[(0.0,K),(0.0,H),(0.25,H),(0.5,H),(0.75,H),(1.0,S),(1.0,H),(1.25,H),(1.5,H),(1.75,H),
                      (2.0,K),(2.0,H),(2.25,H),(2.5,H),(2.75,H),(3.0,S),(3.0,H),(3.25,H),(3.5,H),(3.75,H)], 2, 4.0)),
        pads("pads-09", "house", "Groove completo", "Kick, snare, hat y clap trabajando juntos.", 96.0, 4, false,
            pattern(&[(0.0,K),(0.0,H),(0.5,H),(1.0,S),(1.5,H),(1.75,K),(2.0,K),(2.0,H),(2.5,H),(3.0,S),(3.0,C),(3.5,H)], 4, 4.0)),
        pads("pads-10", "electrónica", "Toda la rejilla", "Recorre las 16 almohadillas por columnas.", 92.0, 4, false,
            seq(&[12, 8, 4, 0, 13, 9, 5, 1, 14, 10, 6, 2, 15, 11, 7, 3], 0.0, 0.5, 2)),
        pads("pads-11", "rock", "Relleno y vuelta", "Un fill de snare al final de cada dos compases.", 100.0, 4, false,
            pattern(&[(0.0,K),(1.0,S),(2.0,K),(3.0,S),(4.0,K),(5.0,S),(6.0,S),(6.25,S),(6.5,9),(6.75,5),(7.0,C)], 3, 8.0)),
        pads("pads-12", "drum and bass", "Final Pads: finger drumming", "Patrón denso a tempo alto. Manos rápidas.", 112.0, 5, false,
            pattern(&[(0.0,K),(0.0,H),(0.25,H),(0.5,K),(0.75,H),(1.0,S),(1.25,H),(1.5,H),(1.75,K),
                      (2.0,K),(2.0,H),(2.25,H),(2.5,C),(2.75,H),(3.0,S),(3.25,H),(3.5,K),(3.75,H)], 4, 4.0)),
    ]
}

pub const GENRES: &[&str] = &[
    "electrónica", "techno", "house", "hip-hop", "drum and bass", "funk", "rock", "pop",
    "ambient", "breakbeat", "R&B", "afrobeats", "latin",
];

pub fn lessons_for(mode: Mode) -> Vec<Lesson> {
    all_lessons().into_iter().filter(|l| l.mode == mode).collect()
}

const NOTE_NAMES: [&str; 12] = ["Do", "Do#", "Re", "Re#", "Mi", "Fa", "Fa#", "Sol", "Sol#", "La", "La#", "Si"];

pub fn note_name(midi: u8) -> String {
    format!("{}{}", NOTE_NAMES[(midi % 12) as usize], midi / 12 - 1)
}

pub fn is_black(midi: u8) -> bool {
    matches!(midi % 12, 1 | 3 | 6 | 8 | 10)
}

/// Tipo de sonido de un pad: 0 kick, 1 snare, 2 hat, 3 clap.
pub fn pad_sound(pad: u8) -> u8 {
    pad % 4
}

pub fn pad_sound_name(pad: u8) -> &'static str {
    ["Kick", "Snare", "Hat", "Clap"][(pad % 4) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doce_y_doce() {
        assert_eq!(lessons_for(Mode::Keys).len(), 12);
        assert_eq!(lessons_for(Mode::Pads).len(), 12);
    }

    #[test]
    fn lecciones_validas() {
        for l in all_lessons() {
            assert!(!l.events.is_empty(), "{} sin eventos", l.id);
            assert!((40.0..=160.0).contains(&l.bpm), "{} bpm", l.id);
            assert!((1..=5).contains(&l.difficulty), "{} dificultad", l.id);
            let mut prev = -1.0f32;
            for e in &l.events {
                assert!(e.beat >= prev, "{} eventos desordenados", l.id);
                assert!(e.beat >= 0.0);
                prev = e.beat;
                match l.mode {
                    Mode::Keys => assert!(
                        (KEYS_LOW..=KEYS_HIGH).contains(&e.target),
                        "{} nota {} fuera de rango",
                        l.id,
                        e.target
                    ),
                    Mode::Pads => assert!(e.target < 16, "{} pad {}", l.id, e.target),
                }
            }
        }
    }

    #[test]
    fn hay_drills_en_ambos_modos() {
        assert!(lessons_for(Mode::Keys).iter().any(|l| l.drill));
        assert!(lessons_for(Mode::Pads).iter().any(|l| l.drill));
    }

    #[test]
    fn todos_los_generos_tienen_leccion() {
        let all = all_lessons();
        for g in GENRES {
            assert!(all.iter().any(|l| l.genre == *g), "género {g} sin lección");
        }
    }

    #[test]
    fn bpm_y_dificultad_crecen() {
        for mode in [Mode::Keys, Mode::Pads] {
            let ls = lessons_for(mode);
            assert!(ls.last().unwrap().bpm > ls.first().unwrap().bpm);
            assert!(ls.last().unwrap().difficulty > ls.first().unwrap().difficulty);
        }
    }
}
