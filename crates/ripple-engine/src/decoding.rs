//! Protocol decoders configured from `Settings.decoders` (docs/IPC.md v2):
//! shared by the display (annotation lanes) and the decode trigger.

use crate::settings::{DecodeMatch, DecoderKind, DecoderSettings, Parity};
use ripple_core::frame::annotation;
use ripple_dsp::decode::{
    self, Annotation, Decoder, I2cConfig, I2cDecoder, SpiConfig, SpiDecoder, UartConfig,
    UartDecoder,
};

/// A fully resolved decoder configuration (sample-based, raw thresholds).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DecoderSpec {
    Uart(UartConfig),
    I2c(I2cConfig),
    Spi(SpiConfig),
}

impl DecoderSpec {
    /// Resolve `d` for `sample_rate_hz` with per-channel raw thresholds.
    pub fn new(d: &DecoderSettings, sample_rate_hz: f64, threshold: [f32; 2]) -> DecoderSpec {
        let ch = |c: u8| usize::from(c.min(1));
        match d.kind {
            DecoderKind::Uart => {
                let u = &d.uart;
                DecoderSpec::Uart(UartConfig {
                    channel: ch(u.channel),
                    samples_per_bit: sample_rate_hz / u.baud.max(1.0),
                    data_bits: u32::from(u.data_bits.clamp(5, 9)),
                    parity: match u.parity {
                        Parity::None => decode::Parity::None,
                        Parity::Even => decode::Parity::Even,
                        Parity::Odd => decode::Parity::Odd,
                    },
                    stop_bits: u.stop_bits as f32,
                    idle_low: u.idle_low,
                    threshold: threshold[ch(u.channel)],
                })
            }
            DecoderKind::I2c => DecoderSpec::I2c(I2cConfig {
                scl: ch(d.i2c.scl),
                sda: ch(d.i2c.sda),
                threshold,
            }),
            DecoderKind::Spi => {
                let s = &d.spi;
                DecoderSpec::Spi(SpiConfig {
                    clk: ch(s.clk),
                    data: ch(s.data),
                    cpol: s.cpol != 0,
                    cpha: s.cpha != 0,
                    bits: u32::from(s.bits.max(1)),
                    msb_first: s.msb_first,
                    gap_samples: s.gap * sample_rate_hz,
                    threshold,
                })
            }
        }
    }

    pub fn build(&self) -> Box<dyn Decoder> {
        match *self {
            DecoderSpec::Uart(c) => Box::new(UartDecoder::new(c)),
            DecoderSpec::I2c(c) => Box::new(I2cDecoder::new(c)),
            DecoderSpec::Spi(c) => Box::new(SpiDecoder::new(c)),
        }
    }
}

/// Raw threshold for channel `ch`: the configured volts converted with
/// `to_raw`, else the midpoint of `raw` (auto), else mid-scale.
pub fn threshold(setting: Option<f64>, raw: &[u8], to_raw: impl Fn(f32) -> f32) -> f32 {
    match setting {
        Some(v) => to_raw(v as f32),
        None => decode::auto_threshold(raw).unwrap_or(128.0),
    }
}

/// Whether `a` satisfies a decode trigger.
pub fn matches(a: &Annotation, m: DecodeMatch, value: u32) -> bool {
    let code = u32::from(a.code);
    match m {
        DecodeMatch::Any => annotation::is_data(code) || annotation::is_error(code),
        DecodeMatch::Value => annotation::is_data(code) && a.value == value,
        DecodeMatch::Error => annotation::is_error(code),
    }
}

/// A decoder kept across frames, rebuilt only when its spec changes.
#[derive(Default)]
pub struct Lane {
    spec: Option<DecoderSpec>,
    decoder: Option<Box<dyn Decoder>>,
}

impl Lane {
    /// Decode a whole record (`ch[1]` may be empty) into `out`.
    pub fn decode(&mut self, spec: DecoderSpec, ch: [&[u8]; 2], out: &mut Vec<Annotation>) {
        if self.spec != Some(spec) || self.decoder.is_none() {
            self.spec = Some(spec);
            self.decoder = Some(spec.build());
        }
        if let Some(d) = &mut self.decoder {
            d.reset();
            d.feed(ch, 0, out);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ripple_dsp::decode::code;

    #[test]
    fn decode_match_rules() {
        let a = |c: u16, v: u32| Annotation {
            start: 0,
            end: 1,
            code: c,
            value: v,
        };
        assert!(matches(&a(code::UART_DATA, 0x41), DecodeMatch::Value, 0x41));
        assert!(!matches(
            &a(code::UART_DATA, 0x42),
            DecodeMatch::Value,
            0x41
        ));
        assert!(matches(&a(code::UART_PARITY, 0), DecodeMatch::Error, 0));
        assert!(!matches(&a(code::I2C_ACK, 0), DecodeMatch::Any, 0));
        assert!(matches(&a(code::I2C_NACK, 0), DecodeMatch::Any, 0));
    }

    #[test]
    fn uart_spec_from_settings() {
        let mut d = DecoderSettings::default();
        d.uart.baud = 9600.0;
        let DecoderSpec::Uart(c) = DecoderSpec::new(&d, 960_000.0, [100.0, 120.0]) else {
            panic!("uart");
        };
        assert!((c.samples_per_bit - 100.0).abs() < 1e-9);
        assert_eq!(c.threshold, 100.0);
    }
}
