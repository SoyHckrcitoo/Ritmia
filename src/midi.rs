//! Entrada MIDI real con midir: enumerar, elegir, refrescar sin reiniciar.

use midir::{Ignore, MidiInput, MidiInputConnection};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub struct MidiEvent {
    pub note: u8,
    pub velocity: u8,
    pub on: bool,
    pub at: Instant,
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
        let conn = input
            .connect(
                &port,
                "ritmia-in",
                move |_stamp, msg, _| {
                    if msg.len() >= 3 {
                        let status = msg[0] & 0xF0;
                        let (note, velocity) = (msg[1], msg[2]);
                        let on = status == 0x90 && velocity > 0;
                        let off = status == 0x80 || (status == 0x90 && velocity == 0);
                        if on || off {
                            let _ = tx.send(MidiEvent { note, velocity, on, at: Instant::now() });
                        }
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
