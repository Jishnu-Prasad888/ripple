//! Engineering-unit formatting with SI prefixes.

/// Format `v` with an SI prefix and `sig` significant figures, e.g.
/// `si(0.0125, 3)` → `"12.5 m"`. Append the unit yourself.
pub fn si(v: f64, sig: usize) -> String {
    if !v.is_finite() {
        return format!("{v} ");
    }
    if v == 0.0 {
        return "0 ".to_string();
    }
    const PREFIXES: [(f64, &str); 9] = [
        (1e12, "T"),
        (1e9, "G"),
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
        (1e-12, "p"),
    ];
    let a = v.abs();
    let (scale, prefix) = PREFIXES
        .iter()
        .copied()
        .find(|&(s, _)| a >= s * 0.9995)
        .unwrap_or((1e-12, "p"));
    let x = v / scale;
    let int_digits = (x.abs().log10().floor() as i64 + 1).max(1) as usize;
    let decimals = sig.saturating_sub(int_digits);
    format!("{x:.decimals$} {prefix}")
}

#[cfg(test)]
mod tests {
    use super::si;

    #[test]
    fn formats() {
        assert_eq!(si(0.0125, 3), "12.5 m");
        assert_eq!(si(3300.0, 4), "3.300 k");
        assert_eq!(si(30e6, 3), "30.0 M");
        assert_eq!(si(-0.5, 3), "-500 m");
        assert_eq!(si(0.0, 3), "0 ");
    }
}
