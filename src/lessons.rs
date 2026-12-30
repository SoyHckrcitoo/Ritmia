//! Catálogo de lecciones originales de Ritmia: 24 Keys + 24 Pads y 8 cursos.
//!
//! Compatibilidad v1: el progreso se guarda por ID de lección/curso
//! (estrellas, completadas, pasos), así que las 12+12 lecciones y los
//! 5 cursos de v1 conservan ID, título y eventos; las novedades se
//! intercalan por dificultad sin renumerar nada.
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
        keys("keys-13", "ambient", "Respira: Do y Sol", "Notas largas y espacio entre ellas. Escucha cómo se apaga cada tecla.", 62.0, 1, false,
            seq(&[60, 67, 64, 67], 0.0, 2.0, 3)),
        keys("keys-02", "ambient", "Escala de Do mayor", "Sube y baja la escala completa, sin prisa.", 66.0, 1, false,
            seq(&[60, 62, 64, 65, 67, 69, 71, 69, 67, 65, 64, 62], 0.0, 1.0, 2)),
        keys("keys-14", "pop", "Cinco dedos, cinco notas", "Un dedo por nota: sube hasta Sol y vuelve sin mover la mano.", 68.0, 1, false,
            seq(&[60, 62, 64, 65, 67, 65, 64, 62], 0.0, 1.0, 2)),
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
        keys("keys-15", "hip-hop", "Bajo que camina", "Línea de bajo paso a paso con la mano izquierda.", 74.0, 2, false,
            seq(&[48, 50, 53, 55, 57, 55, 53, 50], 0.0, 1.0, 2)),
        keys("keys-16", "afrobeats", "Brillo en contratiempo", "Melodía alegre que cae entre los tiempos fuertes.", 78.0, 2, false,
            pattern(&[(0.0,64),(0.5,67),(1.5,69),(2.0,67),(2.5,64),(3.5,62)], 4, 4.0)),
        keys("keys-17", "R&B", "Acordes con séptima", "Cuatro notas por acorde: Do, La menor, Fa y Sol con color extra.", 72.0, 3, false,
            chords(&[(0.0, &[60, 64, 67, 71]), (2.0, &[57, 60, 64, 67]), (4.0, &[53, 57, 60, 64]), (6.0, &[55, 59, 62, 65])], 2, 8.0)),
        keys("keys-08", "latin", "Dos manos alternadas", "Bajo con la izquierda, respuesta con la derecha.", 80.0, 3, false,
            pattern(&[(0.0,48),(1.0,64),(2.0,55),(3.0,67),(4.0,53),(5.0,65),(6.0,55),(7.0,62)], 4, 8.0)),
        keys("keys-18", "latin", "Clave melódica", "Un patrón de clave repartido por la melodía: 3+2 que se siente en el cuerpo.", 86.0, 3, false,
            pattern(&[(0.0,64),(0.75,67),(1.5,69),(2.5,67),(3.0,64),(3.5,62)], 4, 4.0)),
        keys("keys-09", "house", "Drill de arpegios", "Ejercicio repetible: arpegios Do–Fa–Sol en bucle.", 88.0, 3, true,
            seq(&[60, 64, 67, 64, 65, 69, 65, 69, 67, 71, 67, 71], 0.0, 0.5, 2)),
        keys("keys-10", "funk", "Teclas negras", "Pentatónica con sostenidos: suena bien casi siempre.", 84.0, 3, false,
            seq(&[61, 63, 66, 68, 70, 68, 66, 63], 0.0, 0.75, 3)),
        keys("keys-19", "breakbeat", "Cortes y silencios", "Golpes cortados y huecos: el silencio también toca.", 90.0, 3, false,
            pattern(&[(0.0,60),(0.75,64),(1.0,67),(1.75,65),(2.0,64),(2.75,69),(3.0,67),(3.5,64)], 4, 4.0)),
        keys("keys-20", "house", "Acordes en el contratiempo", "Bajo en el tiempo y acordes entre tiempos, como un piano de club.", 94.0, 3, false,
            chords(&[(0.0, &[48]), (0.5, &[60, 64, 67]), (1.5, &[60, 64, 67]), (2.0, &[53]), (2.5, &[57, 60, 65]), (3.5, &[57, 60, 65])], 4, 4.0)),
        keys("keys-11", "rock", "Melodía a dos manos", "Bajo en los tiempos fuertes y melodía encima.", 92.0, 4, false,
            pattern(&[(0.0,48),(0.0,64),(1.0,67),(2.0,55),(2.0,69),(3.0,67),
                      (4.0,53),(4.0,65),(5.0,69),(6.0,55),(6.0,71),(7.0,67)], 3, 8.0)),
        keys("keys-21", "drum and bass", "Bajo rodante", "Bajo continuo a corcheas que empuja sin parar.", 96.0, 4, false,
            seq(&[48, 48, 55, 48, 53, 53, 58, 55, 50, 50, 57, 50, 55, 53, 50, 48], 0.0, 0.5, 2)),
        keys("keys-22", "funk", "Teclas con groove", "Pentatónica sincopada a semicorcheas: suelta la muñeca.", 98.0, 4, false,
            pattern(&[(0.0,61),(0.25,63),(0.75,66),(1.0,68),(1.5,66),(1.75,63),(2.0,61),(2.5,68),(3.0,70),(3.5,68),(3.75,66)], 4, 4.0)),
        keys("keys-23", "electrónica", "Drill de cascada", "Ejercicio repetible: arpegios que caen y suben a semicorcheas en bucle.", 100.0, 4, true,
            seq(&[71, 67, 64, 60, 62, 65, 69, 65, 64, 67, 71, 67], 0.0, 0.25, 4)),
        keys("keys-24", "techno", "Pulso de neón", "Octavas alternadas a corcheas, precisas como un reloj.", 102.0, 4, false,
            seq(&[48, 60, 48, 60, 53, 65, 53, 65, 55, 67, 55, 67, 50, 62, 50, 62], 0.0, 0.5, 2)),
        keys("keys-12", "techno", "Final Keys: velocidad", "Todo junto y más rápido. ¿Tres estrellas?", 104.0, 5, false,
            seq(&[60, 64, 67, 71, 69, 67, 65, 64, 62, 65, 69, 67, 64, 62, 60, 62], 0.0, 0.5, 3)),
        // ---------------- PADS ----------------
        pads("pads-01", "hip-hop", "Kick y snare", "El pulso básico: bombo y caja alternando.", 70.0, 1, false,
            pattern(&[(0.0,K),(1.0,S),(2.0,K),(3.0,S)], 4, 4.0)),
        pads("pads-13", "ambient", "Espacio y silencio", "Un golpe, aire, otro golpe. El pulso se sostiene sin llenarlo todo.", 64.0, 1, false,
            pattern(&[(0.0,K),(2.0,10),(4.0,C),(6.0,H)], 3, 8.0)),
        pads("pads-02", "house", "Añade el hat", "Charleston en cada tiempo sobre kick y snare.", 76.0, 1, false,
            pattern(&[(0.0,K),(0.0,H),(1.0,S),(1.0,H),(2.0,K),(2.0,H),(3.0,S),(3.0,H)], 4, 4.0)),
        pads("pads-14", "pop", "Pulso de estadio", "Snare y clap juntos en el 2 y el 4, como palmas de concierto.", 72.0, 1, false,
            pattern(&[(0.0,K),(1.0,S),(1.0,C),(2.0,K),(3.0,S),(3.0,C)], 4, 4.0)),
        pads("pads-15", "R&B", "Caja con aire", "Groove relajado: el segundo kick llega tarde a propósito.", 78.0, 2, false,
            pattern(&[(0.0,K),(0.5,H),(1.0,S),(2.5,K),(3.0,S),(3.5,H)], 4, 4.0)),
        pads("pads-03", "techno", "Hat a corcheas", "El hat marca las corcheas; kick y snare aguantan.", 80.0, 2, false,
            pattern(&[(0.0,K),(0.0,H),(0.5,H),(1.0,S),(1.0,H),(1.5,H),(2.0,K),(2.0,H),(2.5,H),(3.0,S),(3.0,H),(3.5,H)], 4, 4.0)),
        pads("pads-04", "electrónica", "Drill de pulso", "Ejercicio repetible: kick–snare en bucle, sube el tempo tú.", 84.0, 2, true,
            pattern(&[(0.0,K),(1.0,S),(2.0,K),(2.5,K),(3.0,S)], 2, 4.0)),
        pads("pads-05", "afrobeats", "Clap en el 2 y el 4", "Sustituye la caja por palmas en los tiempos débiles.", 86.0, 2, false,
            pattern(&[(0.0,K),(1.0,C),(2.0,K),(2.5,H),(3.0,C)], 4, 4.0)),
        pads("pads-16", "latin", "Palmas cruzadas", "Claps en contratiempo sobre un kick sencillo.", 88.0, 2, false,
            pattern(&[(0.0,K),(0.75,C),(1.5,H),(2.0,K),(2.75,C),(3.5,C)], 4, 4.0)),
        pads("pads-06", "breakbeat", "Kick sincopado", "El bombo se adelanta: siente el contratiempo.", 88.0, 3, false,
            pattern(&[(0.0,K),(0.75,K),(1.0,S),(2.0,K),(2.75,K),(3.0,S),(3.5,H)], 4, 4.0)),
        pads("pads-07", "latin", "Dos filas", "Usa también la fila de encima: mismo sonido, otro tono.", 90.0, 3, false,
            pattern(&[(0.0,K),(1.0,S),(2.0,8),(3.0,9),(4.0,K),(5.0,S),(6.0,8),(7.0,C)], 3, 8.0)),
        pads("pads-17", "funk", "Ghost notes", "Snares fantasma bajitos entre los golpes fuertes (fila de encima).", 90.0, 3, false,
            pattern(&[(0.0,K),(0.5,H),(1.0,S),(1.25,9),(1.5,H),(2.0,K),(2.75,9),(3.0,S),(3.5,H)], 4, 4.0)),
        pads("pads-08", "drum and bass", "Drill de hats", "Ejercicio repetible: hats a semicorcheas con kick y snare.", 92.0, 3, true,
            pattern(&[(0.0,K),(0.0,H),(0.25,H),(0.5,H),(0.75,H),(1.0,S),(1.0,H),(1.25,H),(1.5,H),(1.75,H),
                      (2.0,K),(2.0,H),(2.25,H),(2.5,H),(2.75,H),(3.0,S),(3.0,H),(3.25,H),(3.5,H),(3.75,H)], 2, 4.0)),
        pads("pads-18", "hip-hop", "Boom bap con hats", "Kick que se adelanta y hats constantes: cabeza que asiente sola.", 94.0, 3, false,
            pattern(&[(0.0,K),(0.0,H),(0.5,H),(0.75,K),(1.0,S),(1.5,H),(2.0,K),(2.5,H),(2.75,K),(3.0,S),(3.5,H)], 4, 4.0)),
        pads("pads-19", "afrobeats", "Tres contra cuatro", "Hats cada tres semicorcheas sobre el pulso de cuatro.", 96.0, 3, false,
            pattern(&[(0.0,K),(0.0,10),(0.75,10),(1.0,S),(1.5,10),(2.0,K),(2.25,10),(3.0,S),(3.0,11)], 4, 4.0)),
        pads("pads-09", "house", "Groove completo", "Kick, snare, hat y clap trabajando juntos.", 96.0, 4, false,
            pattern(&[(0.0,K),(0.0,H),(0.5,H),(1.0,S),(1.5,H),(1.75,K),(2.0,K),(2.0,H),(2.5,H),(3.0,S),(3.0,C),(3.5,H)], 4, 4.0)),
        pads("pads-10", "electrónica", "Toda la rejilla", "Recorre las 16 almohadillas por columnas.", 92.0, 4, false,
            seq(&[12, 8, 4, 0, 13, 9, 5, 1, 14, 10, 6, 2, 15, 11, 7, 3], 0.0, 0.5, 2)),
        pads("pads-11", "rock", "Relleno y vuelta", "Un fill de snare al final de cada dos compases.", 100.0, 4, false,
            pattern(&[(0.0,K),(1.0,S),(2.0,K),(3.0,S),(4.0,K),(5.0,S),(6.0,S),(6.25,S),(6.5,9),(6.75,5),(7.0,C)], 3, 8.0)),
        pads("pads-20", "breakbeat", "Break con aire", "Kick sincopado, fantasmas y un clap de cierre por compás.", 100.0, 4, false,
            pattern(&[(0.0,K),(0.5,H),(0.75,K),(1.0,S),(1.75,9),(2.0,K),(2.5,H),(2.75,K),(3.0,S),(3.25,9),(3.5,C)], 4, 4.0)),
        pads("pads-21", "electrónica", "Drill de rodillo", "Ejercicio repetible: recorre la rejilla por filas a semicorcheas en bucle.", 104.0, 4, true,
            seq(&[12, 13, 14, 15, 8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3], 0.0, 0.25, 2)),
        pads("pads-22", "house", "Cuatro por cuatro", "Kick en cada tiempo, hat en el contratiempo y clap de apoyo.", 106.0, 4, false,
            pattern(&[(0.0,K),(0.5,H),(1.0,K),(1.0,S),(1.5,H),(2.0,K),(2.5,H),(3.0,K),(3.0,C),(3.5,H)], 4, 4.0)),
        pads("pads-23", "rock", "Doble bombo de manos", "Dos kicks seguidos usando dos filas, como un doble pedal.", 108.0, 4, false,
            pattern(&[(0.0,K),(0.25,8),(0.5,K),(1.0,S),(2.0,K),(2.25,8),(2.5,K),(3.0,S),(3.5,H)], 4, 4.0)),
        pads("pads-24", "drum and bass", "Rodante drum and bass", "Hats a semicorcheas y kick que rueda por debajo.", 110.0, 4, false,
            pattern(&[(0.0,K),(0.0,H),(0.25,H),(0.5,H),(0.75,K),(1.0,S),(1.25,H),(1.5,H),(1.75,H),(2.0,K),(2.25,H),(2.5,K),(2.75,H),(3.0,S),(3.25,H),(3.5,H),(3.75,C)], 4, 4.0)),
        pads("pads-12", "drum and bass", "Final Pads: finger drumming", "Patrón denso a tempo alto. Manos rápidas.", 112.0, 5, false,
            pattern(&[(0.0,K),(0.0,H),(0.25,H),(0.5,K),(0.75,H),(1.0,S),(1.25,H),(1.5,H),(1.75,K),
                      (2.0,K),(2.0,H),(2.25,H),(2.5,C),(2.75,H),(3.0,S),(3.25,H),(3.5,K),(3.75,H)], 4, 4.0)),
    ]
}

pub const GENRES: &[&str] = &[
    "electrónica", "techno", "house", "hip-hop", "drum and bass", "funk", "rock", "pop",
    "ambient", "breakbeat", "R&B", "afrobeats", "latin",
];

/// Curso: secuencia guiada de lecciones con objetivo, nivel y duración
/// estimada (tocar cada lección a su BPM + ~2 min de práctica por lección,
/// el mismo criterio que `logic::course_duration_min`).
///
/// Nota de integración: `logic.rs` aún guarda su propia copia de los 5
/// cursos de v1. Esta es la lista completa (8); al integrar, basta con que
/// `logic` re-exporte `Course`/`COURSES` desde aquí (o copie los 3 nuevos):
/// el progreso se guarda por ID, así que no se pierde nada.
#[derive(Clone, Debug)]
#[allow(dead_code)] // hasta que logic re-exporte COURSES desde aquí (ver nota arriba)
pub struct Course {
    pub id: &'static str,
    pub title: &'static str,
    pub goal: &'static str,
    pub level: &'static str,
    /// Duración estimada en minutos.
    pub duration_min: u32,
    pub lesson_ids: &'static [&'static str],
}

#[allow(dead_code)]
pub const COURSES: &[Course] = &[
    // --- Los 5 de v1, intactos (ID, título, objetivo, nivel y secuencia) ---
    Course {
        id: "curso-finger-drumming",
        title: "Técnica básica de finger drumming",
        goal: "Domina kick, snare, hat y clap con las dos manos sin mirar la rejilla.",
        level: "Principiante",
        duration_min: 12,
        lesson_ids: &["pads-01", "pads-02", "pads-03", "pads-05", "pads-07"],
    },
    Course {
        id: "curso-subdivisiones",
        title: "Subdivisiones rítmicas",
        goal: "Negras, corcheas y semicorcheas con precisión en pads y teclado.",
        level: "Principiante–Intermedio",
        duration_min: 12,
        lesson_ids: &["pads-03", "keys-04", "pads-08", "keys-09", "pads-12"],
    },
    Course {
        id: "curso-dos-manos",
        title: "Coordinación de teclado y dos manos",
        goal: "Bajo con la izquierda y melodía con la derecha, a la vez y a tiempo.",
        level: "Intermedio",
        duration_min: 12,
        lesson_ids: &["keys-07", "keys-08", "keys-05", "keys-11", "keys-12"],
    },
    Course {
        id: "curso-patrones",
        title: "Patrones musicales: escalas y acordes",
        goal: "Escalas, intervalos, arpegios y acordes que usarás en cualquier género.",
        level: "Principiante–Intermedio",
        duration_min: 14,
        lesson_ids: &["keys-01", "keys-02", "keys-03", "keys-05", "keys-09", "keys-10"],
    },
    Course {
        id: "curso-grooves",
        title: "Grooves de batería complejos por géneros",
        goal: "Síncopa, fills y patrones densos de breakbeat, drum and bass y más.",
        level: "Avanzado",
        duration_min: 12,
        lesson_ids: &["pads-06", "pads-09", "pads-10", "pads-11", "pads-12"],
    },
    // --- Nuevos en v2 ---
    Course {
        id: "curso-groove-sincopa",
        title: "Groove y síncopa en pads",
        goal: "Ghost notes, palmas cruzadas y tres contra cuatro: que el patrón respire sin perder el pulso.",
        level: "Intermedio",
        duration_min: 12,
        lesson_ids: &["pads-15", "pads-16", "pads-17", "pads-19", "pads-20"],
    },
    Course {
        id: "curso-armonia-teclado",
        title: "Armonía y acordes al teclado",
        goal: "Tríadas, séptimas y acordes en contratiempo para acompañar cualquier melodía.",
        level: "Intermedio",
        duration_min: 12,
        lesson_ids: &["keys-05", "keys-17", "keys-20", "keys-09", "keys-23"],
    },
    Course {
        id: "curso-escenario-completo",
        title: "De la base al escenario",
        goal: "Mezcla teclado y pads a tempo alto y cierra con las dos lecciones finales.",
        level: "Avanzado",
        duration_min: 15,
        lesson_ids: &["keys-18", "pads-18", "keys-21", "pads-22", "keys-12", "pads-12"],
    },
];

#[allow(dead_code)]
pub fn course_by_id(id: &str) -> Option<&'static Course> {
    COURSES.iter().find(|c| c.id == id)
}

pub fn lessons_for(mode: Mode) -> Vec<Lesson> {
    all_lessons().into_iter().filter(|l| l.mode == mode).collect()
}

const NOTE_NAMES: [&str; 12] = ["Do", "Do#", "Re", "Re#", "Mi", "Fa", "Fa#", "Sol", "Sol#", "La", "La#", "Si"];

pub fn note_name(midi: u8) -> String {
    // midi < 12 (pad grave asignado a mano) no debe restar bajo cero.
    format!("{}{}", NOTE_NAMES[(midi % 12) as usize], midi as i16 / 12 - 1)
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
    use std::collections::HashSet;

    #[test]
    fn veinticuatro_y_veinticuatro() {
        assert_eq!(lessons_for(Mode::Keys).len(), 24);
        assert_eq!(lessons_for(Mode::Pads).len(), 24);
        assert_eq!(all_lessons().len(), 48);
    }

    #[test]
    fn ids_y_titulos_unicos() {
        let all = all_lessons();
        let ids: HashSet<_> = all.iter().map(|l| l.id).collect();
        assert_eq!(ids.len(), all.len(), "IDs de lección duplicados");
        let titles: HashSet<_> = all.iter().map(|l| l.title).collect();
        assert_eq!(titles.len(), all.len(), "títulos duplicados");
        for n in 1..=24 {
            assert!(ids.contains(format!("keys-{n:02}").as_str()), "falta keys-{n:02}");
            assert!(ids.contains(format!("pads-{n:02}").as_str()), "falta pads-{n:02}");
        }
    }

    /// El progreso v1 se guarda por ID: las 12+12 originales conservan
    /// ID y título exactos.
    #[test]
    fn compatibilidad_v1_ids_y_titulos() {
        let all = all_lessons();
        let v1: &[(&str, &str)] = &[
            ("keys-01", "Primeras teclas"), ("keys-02", "Escala de Do mayor"),
            ("keys-03", "Saltos e intervalos"), ("keys-04", "Drill de escala a corcheas"),
            ("keys-05", "Primeros acordes"), ("keys-06", "Melodía del faro"),
            ("keys-07", "Mano izquierda: el bajo"), ("keys-08", "Dos manos alternadas"),
            ("keys-09", "Drill de arpegios"), ("keys-10", "Teclas negras"),
            ("keys-11", "Melodía a dos manos"), ("keys-12", "Final Keys: velocidad"),
            ("pads-01", "Kick y snare"), ("pads-02", "Añade el hat"),
            ("pads-03", "Hat a corcheas"), ("pads-04", "Drill de pulso"),
            ("pads-05", "Clap en el 2 y el 4"), ("pads-06", "Kick sincopado"),
            ("pads-07", "Dos filas"), ("pads-08", "Drill de hats"),
            ("pads-09", "Groove completo"), ("pads-10", "Toda la rejilla"),
            ("pads-11", "Relleno y vuelta"), ("pads-12", "Final Pads: finger drumming"),
        ];
        for (id, title) in v1 {
            let l = all.iter().find(|l| l.id == *id).unwrap_or_else(|| panic!("falta {id}"));
            assert_eq!(l.title, *title, "{id} cambió de título");
        }
    }

    #[test]
    fn lecciones_validas() {
        for l in all_lessons() {
            assert!(!l.events.is_empty(), "{} sin eventos", l.id);
            assert!(!l.title.is_empty() && !l.desc.is_empty(), "{} sin texto", l.id);
            assert!((40.0..=160.0).contains(&l.bpm), "{} bpm", l.id);
            assert!((1..=5).contains(&l.difficulty), "{} dificultad", l.id);
            assert!(GENRES.contains(&l.genre), "{} género desconocido {}", l.id, l.genre);
            let mut prev = -1.0f32;
            for e in &l.events {
                assert!(e.beat >= prev, "{} eventos desordenados", l.id);
                assert!(e.beat >= 0.0 && e.beat.is_finite(), "{} beat", l.id);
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
            assert!(l.total_beats() > l.events.last().unwrap().beat, "{} total_beats", l.id);
        }
    }

    #[test]
    fn hay_drills_en_ambos_modos() {
        assert!(lessons_for(Mode::Keys).iter().filter(|l| l.drill).count() >= 3);
        assert!(lessons_for(Mode::Pads).iter().filter(|l| l.drill).count() >= 3);
    }

    #[test]
    fn todos_los_generos_tienen_leccion_en_ambos_modos() {
        assert_eq!(GENRES.len(), 13);
        for mode in [Mode::Keys, Mode::Pads] {
            let ls = lessons_for(mode);
            for g in GENRES {
                assert!(
                    ls.iter().any(|l| l.genre == *g),
                    "género {g} sin lección en {}",
                    mode.label()
                );
            }
        }
    }

    #[test]
    fn bpm_y_dificultad_crecen() {
        for mode in [Mode::Keys, Mode::Pads] {
            let ls = lessons_for(mode);
            assert!(ls.last().unwrap().bpm > ls.first().unwrap().bpm, "{}", mode.label());
            assert!(ls.last().unwrap().difficulty > ls.first().unwrap().difficulty);
            // El catálogo se presenta en orden de dificultad creciente.
            for w in ls.windows(2) {
                assert!(
                    w[1].difficulty >= w[0].difficulty,
                    "{}: {} (dif {}) va tras {} (dif {})",
                    mode.label(), w[1].id, w[1].difficulty, w[0].id, w[0].difficulty
                );
            }
        }
    }

    /// Pasos progresivos (derivados en logic): 4 pasos anidados, ninguno
    /// vacío, el 1 es subconjunto propio y el 4 es la lección completa.
    #[test]
    fn pasos_progresivos_validos_en_todo_el_catalogo() {
        for l in all_lessons() {
            let steps = crate::logic::lesson_steps(&l.events);
            assert_eq!(steps.len(), 4, "{}", l.id);
            for (i, step) in steps.iter().enumerate() {
                assert!(!step.is_empty(), "{} paso {} vacío", l.id, i + 1);
                if i > 0 {
                    assert!(step.len() >= steps[i - 1].len(), "{} paso {} encoge", l.id, i + 1);
                    for e in &steps[i - 1] {
                        assert!(
                            step.iter().any(|x| x.beat == e.beat && x.target == e.target),
                            "{} paso {} no anida el anterior",
                            l.id,
                            i + 1
                        );
                    }
                }
            }
            assert_eq!(steps[3].len(), l.events.len(), "{} paso 4 != completa", l.id);
            assert!(steps[0].len() < l.events.len(), "{} paso 1 ya es todo", l.id);
        }
    }

    #[test]
    #[test]
    fn nombre_de_nota_grave_no_panica() {
        assert_eq!(note_name(0), "Do-1");
        assert_eq!(note_name(36), "Do2");
        assert_eq!(note_name(60), "Do4");
    }

    #[test]
    fn ocho_cursos_validos_y_referencias_existentes() {
        assert_eq!(COURSES.len(), 8);
        let all = all_lessons();
        let lesson_ids: HashSet<_> = all.iter().map(|l| l.id).collect();
        let course_ids: HashSet<_> = COURSES.iter().map(|c| c.id).collect();
        assert_eq!(course_ids.len(), COURSES.len(), "IDs de curso duplicados");
        for c in COURSES {
            assert!(!c.title.is_empty() && !c.goal.is_empty() && !c.level.is_empty(), "{}", c.id);
            assert!(c.duration_min > 0, "{} sin duración", c.id);
            assert!(c.lesson_ids.len() >= 4, "{} demasiado corto", c.id);
            let uniq: HashSet<_> = c.lesson_ids.iter().collect();
            assert_eq!(uniq.len(), c.lesson_ids.len(), "{} repite lección", c.id);
            for id in c.lesson_ids {
                assert!(lesson_ids.contains(id), "{} referencia {id} inexistente", c.id);
            }
            // La duración declarada encaja con el criterio de logic
            // (tocar a su BPM + 2 min de práctica por lección).
            let computed: f32 = c
                .lesson_ids
                .iter()
                .map(|id| {
                    let l = all.iter().find(|l| l.id == *id).unwrap();
                    l.total_beats() / l.bpm + 2.0
                })
                .sum();
            let declared = c.duration_min as f32;
            assert!(
                declared >= computed * 0.6 && declared <= computed * 1.8,
                "{} duración {declared} vs estimada {computed:.1}",
                c.id
            );
            assert!(course_by_id(c.id).is_some());
        }
        assert!(course_by_id("no-existe").is_none());
    }

    /// Los 5 cursos de v1 conservan ID y secuencia (progreso por ID);
    /// los 3 nuevos usan lecciones nuevas.
    #[test]
    fn cursos_v1_intactos_y_nuevos_con_lecciones_nuevas() {
        let v1: &[(&str, &[&str])] = &[
            ("curso-finger-drumming", &["pads-01", "pads-02", "pads-03", "pads-05", "pads-07"]),
            ("curso-subdivisiones", &["pads-03", "keys-04", "pads-08", "keys-09", "pads-12"]),
            ("curso-dos-manos", &["keys-07", "keys-08", "keys-05", "keys-11", "keys-12"]),
            ("curso-patrones", &["keys-01", "keys-02", "keys-03", "keys-05", "keys-09", "keys-10"]),
            ("curso-grooves", &["pads-06", "pads-09", "pads-10", "pads-11", "pads-12"]),
        ];
        for (i, (id, seq)) in v1.iter().enumerate() {
            assert_eq!(COURSES[i].id, *id);
            assert_eq!(COURSES[i].lesson_ids, *seq, "{id} cambió su secuencia");
        }
        for c in &COURSES[5..] {
            assert!(
                c.lesson_ids.iter().any(|id| {
                    id.rsplit('-').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0) > 12
                }),
                "{} no usa ninguna lección nueva",
                c.id
            );
        }
    }
}
