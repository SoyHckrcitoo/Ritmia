//! Latencia mínima + calibración: estimación robusta del desfase entre el
//! clic que oyes/ves y el golpe que registramos.
//!
//! No existe el «0 delay» literal: hay latencia de USB/MIDI, del sistema de
//! audio y de la pantalla. Lo que sí hacemos es (1) juzgar con el instante
//! real del evento (timestamp del driver MIDI / instante de la tecla), no
//! con el del repintado, (2) pedir el buffer de audio más pequeño estable y
//! (3) medir el desfase restante con este asistente y corregirlo con un
//! offset por dispositivo. Este módulo es la parte pura y testeable.

use crate::scoring::{self, Judgement};

/// Rango válido del offset de calibración, en ms.
pub const OFFSET_MIN_MS: f32 = -200.0;
pub const OFFSET_MAX_MS: f32 = 200.0;

pub fn clamp_offset(ms: f32) -> f32 {
    if ms.is_finite() {
        ms.clamp(OFFSET_MIN_MS, OFFSET_MAX_MS)
    } else {
        0.0
    }
}

/// Delta corregido: lo que se juzga tras aplicar el offset calibrado.
/// `raw_ms` = instante tocado − instante objetivo (positivo = tarde).
/// Si tu cadena tarda 35 ms en registrar el golpe, todo sale +35 «tarde»
/// aunque toques a tiempo: el offset +35 lo devuelve a 0.
pub fn corrected_delta(raw_ms: f32, offset_ms: f32) -> f32 {
    raw_ms - clamp_offset(offset_ms)
}

pub fn judge_with_offset(raw_ms: f32, offset_ms: f32) -> Judgement {
    scoring::judge_with_offset(raw_ms, clamp_offset(offset_ms))
}

/// Mediana de una lista (no la modifica). `None` si está vacía o no finita.
pub fn median(values: &[f32]) -> Option<f32> {
    let mut xs: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if xs.is_empty() {
        return None;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = xs.len() / 2;
    if xs.len() % 2 == 1 {
        Some(xs[mid])
    } else {
        Some((xs[mid - 1] + xs[mid]) / 2.0)
    }
}

/// Resultado de estimar el offset a partir de los desfases medidos.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationEstimate {
    /// Offset propuesto en ms (mediana de los toques válidos).
    pub offset_ms: f32,
    /// Toques usados tras descartar outliers.
    pub used: usize,
    /// Toques descartados como outliers.
    pub discarded: usize,
    /// Dispersión (MAD escalado, ≈ desviación típica robusta) en ms.
    pub spread_ms: f32,
}

/// Estima el offset con mediana + rechazo de outliers por MAD.
///
/// Un toque despistado (medio pulso tarde, doble golpe) no debe mover la
/// calibración: se descartan los puntos a más de `max(3·1,4826·MAD, 30 ms)`
/// de la mediana, dos pasadas, y el offset final es la mediana de los que
/// quedan. Con menos de 4 toques no hay estimación fiable: `None`.
pub fn estimate_offset(samples_ms: &[f32]) -> Option<CalibrationEstimate> {
    let mut xs: Vec<f32> = samples_ms
        .iter()
        .copied()
        .filter(|v| v.is_finite() && v.abs() <= 400.0)
        .collect();
    if xs.len() < 4 {
        return None;
    }
    for _ in 0..2 {
        let med = median(&xs)?;
        let deviations: Vec<f32> = xs.iter().map(|x| (x - med).abs()).collect();
        let mad = median(&deviations).unwrap_or(0.0);
        // Suelo de 30 ms: tocar «a tiempo» ya varía ±20 ms entre golpes;
        // sin suelo, una serie muy regular descartaría toques buenos.
        let limit = (3.0 * 1.4826 * mad).max(30.0);
        let kept: Vec<f32> = xs.iter().copied().filter(|x| (x - med).abs() <= limit).collect();
        // Con 4 toques y un despiste quedan 3 buenos: su mediana es más
        // fiable que la de los 4 con el outlier dentro. Solo se para si
        // el rechazo dejaría menos de 3 (sin base para estimar).
        if kept.len() == xs.len() || kept.len() < 3 {
            break;
        }
        xs = kept;
    }
    let offset = median(&xs)?;
    // Dispersión de la serie final ya limpia (no de una pasada anterior).
    let deviations: Vec<f32> = xs.iter().map(|x| (x - offset).abs()).collect();
    let spread = 1.4826 * median(&deviations).unwrap_or(0.0);
    Some(CalibrationEstimate {
        offset_ms: clamp_offset(offset),
        used: xs.len(),
        // También cuentan los descartados por imposibles (>400 ms/NaN).
        discarded: samples_ms.len() - xs.len(),
        spread_ms: spread,
    })
}

/// Sesión de toques contra un pulso regular (la usa el asistente de la UI).
///
/// Los tiempos son ms desde el inicio de la sesión. Hay `count_in` pulsos de
/// cuenta atrás que no cuentan; cada toque se asigna al pulso contado más
/// cercano y si dos toques caen en el mismo pulso se queda el más cercano
/// (los dobles golpes no cuentan dos veces).
#[derive(Clone, Debug)]
pub struct TapSession {
    pub interval_ms: f32,
    pub count_in: u32,
    /// Desfase de cada toque aceptado (tocado − pulso), en ms.
    deltas: Vec<(i32, f32)>, // (índice de pulso, delta)
}

impl TapSession {
    pub fn new(interval_ms: f32, count_in: u32) -> Self {
        // NaN/infinito no deben colarse: con NaN todo toque «contaba»
        // con delta NaN y la sesión quedaba inservible en silencio.
        let interval_ms = if interval_ms.is_finite() {
            interval_ms.clamp(250.0, 2000.0)
        } else {
            600.0
        };
        Self { interval_ms, count_in, deltas: Vec::new() }
    }

    /// Instante (ms desde el inicio) del pulso `beat` (0 = primer clic).
    pub fn beat_time_ms(&self, beat: i32) -> f32 {
        beat as f32 * self.interval_ms
    }

    /// Registra un toque en `t_ms`. Devuelve su desfase si cuenta
    /// (pulso ya contado y dentro de medio intervalo), o `None` si cae en la
    /// cuenta atrás / demasiado lejos de cualquier pulso.
    pub fn tap(&mut self, t_ms: f32) -> Option<f32> {
        if !t_ms.is_finite() || t_ms < 0.0 {
            return None;
        }
        let beat = (t_ms / self.interval_ms).round() as i32;
        if beat < self.count_in as i32 {
            return None;
        }
        let delta = t_ms - self.beat_time_ms(beat);
        if delta.abs() > self.interval_ms * 0.5 {
            return None;
        }
        if let Some(slot) = self.deltas.iter_mut().find(|(b, _)| *b == beat) {
            if delta.abs() < slot.1.abs() {
                slot.1 = delta;
                return Some(delta);
            }
            return None; // doble golpe peor que el ya registrado
        }
        self.deltas.push((beat, delta));
        Some(delta)
    }

    pub fn taps(&self) -> usize {
        self.deltas.len()
    }

    pub fn deltas_ms(&self) -> Vec<f32> {
        let mut v = self.deltas.clone();
        v.sort_by_key(|(b, _)| *b);
        v.into_iter().map(|(_, d)| d).collect()
    }

    pub fn estimate(&self) -> Option<CalibrationEstimate> {
        estimate_offset(&self.deltas_ms())
    }
}

/// Juicio de un toque de verificación ya corregido con el offset propuesto,
/// para enseñar «Perfecto / Adelantado / Tarde» antes de guardar.
pub fn verify_judgement(raw_delta_ms: f32, proposed_offset_ms: f32) -> (f32, Judgement) {
    let corrected = corrected_delta(raw_delta_ms, proposed_offset_ms);
    (corrected, judge_with_offset(raw_delta_ms, proposed_offset_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mediana_par_e_impar() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), Some(2.5));
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[f32::NAN]), None);
    }

    #[test]
    fn offset_con_outliers_se_descartan() {
        // Cadena con +35 ms de latencia, toques regulares y dos despistes.
        let samples = [33.0, 36.0, 34.0, 210.0, 37.0, 35.0, -160.0, 34.0, 36.0, 35.0];
        let est = estimate_offset(&samples).expect("estimación");
        assert!((est.offset_ms - 35.0).abs() <= 2.0, "offset {}", est.offset_ms);
        assert_eq!(est.used, 8);
        assert_eq!(est.discarded, 2);
        assert!(est.spread_ms < 10.0);
    }

    #[test]
    fn offset_negativo_y_pocos_toques() {
        let est = estimate_offset(&[-22.0, -18.0, -20.0, -21.0, -19.0]).unwrap();
        assert!((est.offset_ms + 20.0).abs() <= 1.5);
        assert_eq!(estimate_offset(&[10.0, 12.0, 11.0]), None);
        assert_eq!(estimate_offset(&[]), None);
    }

    #[test]
    fn serie_regular_no_descarta_buenos() {
        // MAD casi 0: el suelo de 30 ms evita descartar toques normales.
        let samples = [40.0, 40.0, 40.0, 40.0, 40.0, 58.0, 24.0, 40.0];
        let est = estimate_offset(&samples).unwrap();
        assert_eq!(est.discarded, 0);
        assert!((est.offset_ms - 40.0).abs() <= 1.0);
    }

    #[test]
    fn juicio_con_offset_aplicado() {
        // Sin calibrar, +90 ms registrados salen «tarde»; con offset +80
        // (la latencia real de la cadena) el mismo golpe es perfecto.
        assert_eq!(judge_with_offset(90.0, 0.0), Judgement::Late);
        assert_eq!(judge_with_offset(90.0, 80.0), Judgement::Perfect);
        assert_eq!(judge_with_offset(-90.0, -80.0), Judgement::Perfect);
        assert_eq!(judge_with_offset(10.0, 80.0), Judgement::Early);
        // El offset se limita al rango válido.
        assert_eq!(corrected_delta(0.0, 999.0), -200.0);
    }

    #[test]
    fn sesion_asigna_pulsos_y_evita_dobles() {
        let mut s = TapSession::new(600.0, 4);
        // Cuenta atrás: no cuenta.
        assert_eq!(s.tap(610.0), None);
        // Primer pulso contado: 4·600 = 2400; toque 35 ms tarde.
        assert_eq!(s.tap(2435.0), Some(35.0));
        // Doble golpe en el mismo pulso, peor: se ignora.
        assert_eq!(s.tap(2520.0), None);
        // Doble golpe mejor: sustituye.
        assert_eq!(s.tap(2410.0), Some(10.0));
        assert_eq!(s.taps(), 1);
        for beat in 5..13 {
            s.tap(beat as f32 * 600.0 + 34.0);
        }
        let est = s.estimate().unwrap();
        assert!((est.offset_ms - 34.0).abs() <= 3.0, "offset {}", est.offset_ms);
    }

    #[test]
    fn verificacion_ensenya_juicio_corregido() {
        let (delta, j) = verify_judgement(82.0, 80.0);
        assert_eq!(delta, 2.0);
        assert_eq!(j, Judgement::Perfect);
        assert_eq!(verify_judgement(0.0, 80.0).1, Judgement::Early);
        assert_eq!(verify_judgement(180.0, 80.0).1, Judgement::Late);
    }
    #[test]
    fn pocos_toques_con_un_despiste() {
        // 4 toques, uno despistado: antes el rechazo se anulaba por
        // quedar <4 y se informaba «0 descartados» con el outlier dentro.
        let est = estimate_offset(&[10.0, 11.0, 12.0, 300.0]).unwrap();
        assert_eq!(est.used, 3);
        assert_eq!(est.discarded, 1);
        assert!((est.offset_ms - 11.0).abs() <= 0.5, "offset {}", est.offset_ms);
        // Los imposibles también cuentan como descartados.
        let est = estimate_offset(&[35.0, 36.0, 34.0, 35.0, 900.0, f32::NAN]).unwrap();
        assert_eq!(est.used, 4);
        assert_eq!(est.discarded, 2);
    }

    #[test]
    fn sesion_intervalo_invalido_no_acepta_nan() {
        let mut s = TapSession::new(f32::NAN, 0);
        assert_eq!(s.interval_ms, 600.0);
        assert_eq!(s.tap(610.0), Some(10.0));
        assert!(s.deltas_ms().iter().all(|d| d.is_finite()));
    }
}
