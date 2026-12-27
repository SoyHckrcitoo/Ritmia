//! Entrada MIDI real con midir: enumerar, elegir, refrescar sin reiniciar.
//!
//! Latencia mínima: el callback usa el timestamp que entrega el driver
//! (microsegundos) para reconstruir el instante real del golpe, en vez del
//! instante en que la UI repinta. Los eventos se encolan con ese instante
//! (`MidiEvent::at`) y el juicio se hace con él.

use midir::{Ignore, MidiInput, MidiInputConnection};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct MidiEvent {
    pub note: u8,
    pub velocity: u8,
    pub on: bool,
    /// Canal MIDI 0..15 (el 9 es percusión General MIDI).
    pub channel: u8,
    /// Timestamp del driver en microsegundos (origen según plataforma).
    #[allow(dead_code)] // diagnóstico: `at` ya lo incorpora
    pub stamp_us: u64,
    /// Instante real estimado del golpe (para juzgar, no el del frame).
    pub at: Instant,
}

/// Parsea un mensaje MIDI de nota. Devuelve (nota, velocidad, on, canal).
pub fn parse_note_message(msg: &[u8]) -> Option<(u8, u8, bool, u8)> {
    if msg.len() < 3 {
        return None;
    }
    let status = msg[0] & 0xF0;
    let channel = msg[0] & 0x0F;
    let (note, velocity) = (msg[1] & 0x7F, msg[2] & 0x7F);
    match status {
        0x90 if velocity > 0 => Some((note, velocity, true, channel)),
        0x90 | 0x80 => Some((note, velocity, false, channel)),
        _ => None,
    }
}

/// Reconstruye el instante del evento a partir del timestamp del driver.
///
/// El primer evento se fecha al recibirlo. Los siguientes se fechan como
/// `anterior + (stamp − stamp_anterior)`: si el callback llegó tarde
/// (hilo ocupado, repintado), el golpe queda fechado cuando ocurrió, no
/// cuando lo procesamos. Si el cálculo diera un instante futuro o
/// absurdamente antiguo (reloj del driver raro), se usa el de recepción.
pub fn event_instant(
    prev: Option<(u64, Instant)>,
    stamp_us: u64,
    received_at: Instant,
) -> Instant {
    if let Some((prev_stamp, prev_at)) = prev {
        if stamp_us > prev_stamp {
            let delta = Duration::from_micros(stamp_us - prev_stamp);
            if delta < Duration::from_secs(10) {
                let predicted = prev_at + delta;
                // Solo aceptamos la corrección si adelanta el evento un
                // máximo razonable (250 ms) respecto a la recepción.
                if predicted <= received_at
                    && received_at.duration_since(predicted) < Duration::from_millis(250)
                {
                    return predicted;
                }
            }
        }
    }
    received_at
}

pub struct MidiEngine {
    pub ports: Vec<String>,
    pub connected: Option<String>,
    pub status: String,
    connection: Option<MidiInputConnection<()>>,
    tx: Sender<MidiEvent>,
    pub rx: Receiver<MidiEvent>,
}

impl MidiEngine {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        let mut e = Self {
            ports: Vec::new(),
            connected: None,
            status: "Sin dispositivo MIDI".into(),
            connection: None,
            tx,
            rx,
        };
        e.refresh();
        e
    }

    /// Vuelve a enumerar entradas sin reiniciar la app.
    pub fn refresh(&mut self) {
        match MidiInput::new("Ritmia") {
            Ok(input) => {
                self.ports = input
                    .ports()
                    .iter()
                    .filter_map(|p| input.port_name(p).ok())
                    .collect();
                if self.connected.is_none() {
                    self.status = if self.ports.is_empty() {
                        "Sin dispositivo MIDI (usa teclado o ratón)".into()
                    } else {
                        format!("{} entrada(s) MIDI disponible(s)", self.ports.len())
                    };
                }
            }
            Err(e) => {
                self.ports.clear();
                self.status = format!("MIDI no disponible: {e}");
            }
        }
    }

    pub fn connect(&mut self, name: &str) -> Result<(), String> {
        self.disconnect();
        let mut input = MidiInput::new("Ritmia").map_err(|e| e.to_string())?;
        input.ignore(Ignore::None);
        let port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).map(|n| n == name).unwrap_or(false))
            .ok_or_else(|| format!("no se encuentra la entrada «{name}»"))?;
        let tx = self.tx.clone();
        // Estado del callback: último (timestamp del driver, instante real).
        let mut last: Option<(u64, Instant)> = None;
        let conn = input
            .connect(
                &port,
                "ritmia-in",
                move |stamp, msg, _| {
                    if let Some((note, velocity, on, channel)) = parse_note_message(msg) {
                        let received = Instant::now();
                        let at = event_instant(last, stamp, received);
                        last = Some((stamp, at));
                        let _ = tx.send(MidiEvent {
                            note,
                            velocity,
                            on,
                            channel,
                            stamp_us: stamp,
                            at,
                        });
                    }
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        self.connection = Some(conn);
        self.connected = Some(name.to_string());
        self.status = format!("MIDI conectado: {name}");
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.connection = None;
        self.connected = None;
    }

    /// Conecta al puerto guardado o, si no hay, al primero disponible.
    pub fn auto_connect(&mut self, preferred: Option<&str>) {
        self.refresh();
        let target = preferred
            .filter(|p| self.ports.iter().any(|x| x == p))
            .map(|s| s.to_string())
            .or_else(|| self.ports.first().cloned());
        if let Some(name) = target {
            if let Err(e) = self.connect(&name) {
                self.status = format!("No se pudo conectar MIDI: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parseo_de_notas() {
        assert_eq!(parse_note_message(&[0x90, 60, 100]), Some((60, 100, true, 0)));
        assert_eq!(parse_note_message(&[0x99, 36, 127]), Some((36, 127, true, 9)));
        assert_eq!(parse_note_message(&[0x90, 60, 0]), Some((60, 0, false, 0)));
        assert_eq!(parse_note_message(&[0x80, 60, 64]), Some((60, 64, false, 0)));
        assert_eq!(parse_note_message(&[0xB0, 7, 100]), None); // CC, no nota
        assert_eq!(parse_note_message(&[0x90, 60]), None);
    }

    #[test]
    fn timestamp_del_driver_fecha_el_golpe() {
        let t0 = Instant::now();
        // Primer evento: se fecha al recibirlo.
        assert_eq!(event_instant(None, 1_000_000, t0), t0);
        // Segundo golpe 500 ms después según el driver, pero el callback
        // lo procesa 40 ms tarde: debe fecharse a los 500 ms, no a 540.
        let received_late = t0 + Duration::from_millis(540);
        let at = event_instant(Some((1_000_000, t0)), 1_500_000, received_late);
        assert_eq!(at, t0 + Duration::from_millis(500));
        // Reloj raro (salto enorme o hacia atrás): se usa la recepción.
        assert_eq!(
            event_instant(Some((1_000_000, t0)), 999_000_000, received_late),
            received_late
        );
        assert_eq!(
            event_instant(Some((1_000_000, t0)), 500_000, received_late),
            received_late
        );
    }
}
