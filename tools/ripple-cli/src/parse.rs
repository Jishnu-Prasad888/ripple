//! Parsing of command-line values: sample rates like `10M`, gains like `1,5`.

use ripple_core::hw::{ChannelCount, Gain, SampleRate};

/// Parse `10M`, `500k`, `20k`, `1.5M` or a plain number into a supported rate.
pub fn rate(s: &str) -> Result<SampleRate, String> {
    let t = s.trim();
    let (num, mult) = match t.chars().last() {
        Some('k' | 'K') => (&t[..t.len() - 1], 1e3),
        Some('M') => (&t[..t.len() - 1], 1e6),
        _ => (t, 1.0),
    };
    let v: f64 = num
        .parse()
        .map_err(|_| format!("'{s}' is not a sample rate (try 10M, 500k, 20k)"))?;
    let hz = (v * mult).round();
    if !(0.0..=f64::from(u32::MAX)).contains(&hz) {
        return Err(format!("'{s}' is out of range"));
    }
    SampleRate::from_hz(hz as u32).ok_or_else(|| {
        let all: Vec<String> = SampleRate::all().map(short).collect();
        format!(
            "{s} is not a supported rate; choose one of {}",
            all.join(", ")
        )
    })
}

/// Short form of a rate, e.g. `10M`, `640k`, `20k`.
pub fn short(r: SampleRate) -> String {
    let hz = r.hz();
    if hz % 1_000_000 == 0 {
        format!("{}M", hz / 1_000_000)
    } else {
        format!("{}k", hz / 1000)
    }
}

pub fn channels(n: u8) -> Result<ChannelCount, String> {
    match n {
        1 => Ok(ChannelCount::One),
        2 => Ok(ChannelCount::Two),
        _ => Err(format!("--ch must be 1 or 2, not {n}")),
    }
}

/// Parse `1,5` (CH1, CH2) or a single `10` (both channels).
pub fn gains(s: &str) -> Result<[Gain; 2], String> {
    let one = |p: &str| -> Result<Gain, String> {
        p.trim()
            .parse::<u8>()
            .ok()
            .and_then(Gain::from_factor)
            .ok_or_else(|| format!("gain '{p}' must be 1, 2, 5 or 10"))
    };
    let parts: Vec<&str> = s.split(',').collect();
    match parts.as_slice() {
        [g] => {
            let g = one(g)?;
            Ok([g, g])
        }
        [a, b] => Ok([one(a)?, one(b)?]),
        _ => Err(format!("gain '{s}' must look like 1,5")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(rate("10M").unwrap().hz(), 10_000_000);
        assert_eq!(rate("500k").unwrap().hz(), 500_000);
        assert_eq!(rate("20K").unwrap().hz(), 20_000);
        assert_eq!(rate("640k").unwrap().hz(), 640_000);
        assert_eq!(rate("1000000").unwrap().hz(), 1_000_000);
        assert_eq!(rate("0.5M").unwrap().hz(), 500_000);
        assert!(rate("7M").unwrap_err().contains("supported"));
        assert!(rate("fast").is_err());
        assert!(rate("-1M").is_err());
        for r in SampleRate::all() {
            assert_eq!(rate(&short(r)).unwrap(), r);
        }
    }

    #[test]
    fn gain_lists() {
        assert_eq!(gains("1,1").unwrap(), [Gain::X1, Gain::X1]);
        assert_eq!(gains("2, 10").unwrap(), [Gain::X2, Gain::X10]);
        assert_eq!(gains("5").unwrap(), [Gain::X5, Gain::X5]);
        assert!(gains("3,1").is_err());
        assert!(gains("1,1,1").is_err());
    }

    #[test]
    fn channel_counts() {
        assert_eq!(channels(1).unwrap(), ChannelCount::One);
        assert_eq!(channels(2).unwrap(), ChannelCount::Two);
        assert!(channels(3).is_err());
    }
}
