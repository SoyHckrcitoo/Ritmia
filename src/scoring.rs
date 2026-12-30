//! Puntuación por timing: verde a tiempo, naranja adelantado, morado tarde.

pub const PERFECT_MS: f32 = 50.0;
pub const WINDOW_MS: f32 = 140.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Judgement {
    /// Verde: dentro de ±50 ms.
    Perfect,
    /// Naranja: adelantado (antes de tiempo, fuera de la zona verde).
    Early,
    /// Morado: tarde (después de tiempo, fuera de la zona verde).
    Late,
    /// Fallo: fuera de ventana o nota equivocada / nota que pasó.
    Miss,
}

/// `delta_ms` = instante tocado − instante objetivo (negativo = adelantado).
pub fn judge(delta_ms: f32) -> Judgement {
    let a = delta_ms.abs();
    if a <= PERFECT_MS {
        Judgement::Perfect
    } else if a <= WINDOW_MS {
        if delta_ms < 0.0 {
            Judgement::Early
        } else {
            Judgement::Late
        }
    } else {
        Judgement::Miss
    }
}

/// Juicio aplicando el offset de calibración del dispositivo/teclado:
/// el delta crudo se corrige restando la latencia medida de la cadena.
pub fn judge_with_offset(raw_delta_ms: f32, offset_ms: f32) -> Judgement {
    judge(raw_delta_ms - offset_ms.clamp(-200.0, 200.0))
}

pub fn points(j: Judgement) -> u32 {
    match j {
        Judgement::Perfect => 300,
        Judgement::Early | Judgement::Late => 100,
        Judgement::Miss => 0,
    }
}

/// Precisión 0..=100 ponderando verdes a 1 y naranjas/morados a 0.5.
pub fn precision(perfect: u32, early: u32, late: u32, miss: u32, wrong: u32) -> f32 {
    // u64: bucles infinitos de drill no deben desbordar la suma.
    let total = perfect as u64 + early as u64 + late as u64 + miss as u64 + wrong as u64;
    if total == 0 {
        // Sin notas juzgadas no hay precisión que premiar: antes devolvía
        // 100 y terminar en la cuenta atrás daba 3 estrellas.
        return 0.0;
    }
    (perfect as f32 + 0.5 * (early as f32 + late as f32)) / total as f32 * 100.0
}

pub fn stars(precision_pct: f32) -> u8 {
    if precision_pct >= 90.0 {
        3
    } else if precision_pct >= 70.0 {
        2
    } else if precision_pct >= 45.0 {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verde_a_tiempo() {
        assert_eq!(judge(0.0), Judgement::Perfect);
        assert_eq!(judge(50.0), Judgement::Perfect);
        assert_eq!(judge(-50.0), Judgement::Perfect);
        assert_eq!(judge(23.0), Judgement::Perfect);
    }

    #[test]
    fn naranja_adelantado() {
        assert_eq!(judge(-51.0), Judgement::Early);
        assert_eq!(judge(-140.0), Judgement::Early);
    }

    #[test]
    fn morado_tarde() {
        assert_eq!(judge(51.0), Judgement::Late);
        assert_eq!(judge(140.0), Judgement::Late);
    }

    #[test]
    fn fallo_fuera_de_ventana() {
        assert_eq!(judge(141.0), Judgement::Miss);
        assert_eq!(judge(-500.0), Judgement::Miss);
    }

    #[test]
    fn precision_y_estrellas() {
        assert_eq!(precision(10, 0, 0, 0, 0), 100.0);
        assert_eq!(precision(0, 0, 0, 0, 0), 0.0, "sin notas no es 100%");
        assert_eq!(stars(precision(0, 0, 0, 0, 0)), 0);
        assert_eq!(stars(100.0), 3);
        assert_eq!(stars(75.0), 2);
        assert_eq!(stars(50.0), 1);
        assert_eq!(stars(10.0), 0);
        assert!(precision(0, 0, 0, 10, 0) < 1.0);
    }

    #[test]
    fn juicio_con_offset_de_calibracion() {
        // Golpe registrado a +85 ms por latencia de la cadena: sin calibrar
        // sale «tarde», con offset +80 es perfecto.
        assert_eq!(judge_with_offset(85.0, 0.0), Judgement::Late);
        assert_eq!(judge_with_offset(85.0, 80.0), Judgement::Perfect);
        assert_eq!(judge_with_offset(-85.0, -80.0), Judgement::Perfect);
        assert_eq!(judge_with_offset(0.0, 80.0), Judgement::Early);
    }
}
