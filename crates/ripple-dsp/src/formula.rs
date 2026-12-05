//! Custom math formulas such as `(CH1-CH2)*10` or `abs(CH1)*1k`.
//!
//! Grammar (case-insensitive names, case-sensitive SI suffixes):
//!
//! ```text
//! expr  := term (('+' | '-') term)*
//! term  := unary (('*' | '/') unary)*
//! unary := '-' unary | power
//! power := atom ('^' unary)?             right-associative
//! atom  := number [p n u µ m k M G] | CH1 | CH2 | t | pi
//!        | fn '(' expr (',' expr)* ')' | '(' expr ')'
//! fn    := abs sqrt sin cos exp log (one argument) | min max (two)
//! ```
//!
//! `t` is seconds from the trigger. A formula compiles once to a postfix
//! program that is evaluated a whole column at a time.

use std::fmt;

/// Longest formula accepted, in bytes.
pub const MAX_LEN: usize = 256;
/// Deepest evaluation stack a formula may need.
pub const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct FormulaError {
    /// Byte offset of the problem in the source.
    pub pos: usize,
    pub msg: String,
}

impl fmt::Display for FormulaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}", self.msg, self.pos + 1)
    }
}

impl std::error::Error for FormulaError {}

#[derive(Debug, Clone, Copy, PartialEq)]
enum F1 {
    Abs,
    Sqrt,
    Sin,
    Cos,
    Exp,
    Log,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum F2 {
    Min,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Num(f32),
    Ch(u8),
    T,
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Neg,
    Fn1(F1),
    Fn2(F2),
}

/// A compiled formula.
#[derive(Debug, Clone, PartialEq)]
pub struct Formula {
    ops: Vec<Op>,
    depth: usize,
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    ops: Vec<Op>,
}

fn err<T>(pos: usize, msg: &str) -> Result<T, FormulaError> {
    Err(FormulaError {
        pos,
        msg: msg.to_string(),
    })
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_ws();
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Result<(), FormulaError> {
        self.term()?;
        loop {
            if self.eat('+') {
                self.term()?;
                self.ops.push(Op::Add);
            } else if self.eat('-') {
                self.term()?;
                self.ops.push(Op::Sub);
            } else {
                return Ok(());
            }
        }
    }

    fn term(&mut self) -> Result<(), FormulaError> {
        self.unary()?;
        loop {
            if self.eat('*') {
                self.unary()?;
                self.ops.push(Op::Mul);
            } else if self.eat('/') {
                self.unary()?;
                self.ops.push(Op::Div);
            } else {
                return Ok(());
            }
        }
    }

    fn unary(&mut self) -> Result<(), FormulaError> {
        if self.eat('-') {
            self.unary()?;
            self.ops.push(Op::Neg);
            return Ok(());
        }
        if self.eat('+') {
            return self.unary();
        }
        self.atom()?;
        if self.eat('^') {
            self.unary()?;
            self.ops.push(Op::Pow);
        }
        Ok(())
    }

    fn atom(&mut self) -> Result<(), FormulaError> {
        self.skip_ws();
        let start = self.pos;
        match self.peek() {
            None => err(start, "Expected a value"),
            Some('(') => {
                self.pos += 1;
                self.expr()?;
                if !self.eat(')') {
                    self.skip_ws();
                    return err(self.pos, "Expected )");
                }
                Ok(())
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() => {
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    self.pos += 1;
                }
                let name = self.src[start..self.pos].to_ascii_lowercase();
                let f1 = match name.as_str() {
                    "ch1" => return self.push(Op::Ch(0)),
                    "ch2" => return self.push(Op::Ch(1)),
                    "t" => return self.push(Op::T),
                    "pi" => return self.push(Op::Num(std::f32::consts::PI)),
                    "abs" => Some(F1::Abs),
                    "sqrt" => Some(F1::Sqrt),
                    "sin" => Some(F1::Sin),
                    "cos" => Some(F1::Cos),
                    "exp" => Some(F1::Exp),
                    "log" | "ln" => Some(F1::Log),
                    "min" | "max" => None,
                    _ => {
                        return err(
                            start,
                            &format!("Unknown name '{}'", &self.src[start..self.pos]),
                        );
                    }
                };
                if !self.eat('(') {
                    self.skip_ws();
                    return err(self.pos, "Expected ( after a function name");
                }
                self.expr()?;
                if let Some(f) = f1 {
                    self.ops.push(Op::Fn1(f));
                } else {
                    if !self.eat(',') {
                        self.skip_ws();
                        return err(self.pos, &format!("{name} takes two values: expected ,"));
                    }
                    self.expr()?;
                    self.ops
                        .push(Op::Fn2(if name == "min" { F2::Min } else { F2::Max }));
                }
                if !self.eat(')') {
                    self.skip_ws();
                    return err(self.pos, "Expected )");
                }
                Ok(())
            }
            Some(c) => err(start, &format!("Unexpected '{c}'")),
        }
    }

    fn push(&mut self, op: Op) -> Result<(), FormulaError> {
        self.ops.push(op);
        Ok(())
    }

    fn number(&mut self) -> Result<(), FormulaError> {
        let start = self.pos;
        let b = self.src.as_bytes();
        let digits = |p: &mut usize| {
            while *p < b.len() && b[*p].is_ascii_digit() {
                *p += 1;
            }
        };
        let mut p = self.pos;
        digits(&mut p);
        if p < b.len() && b[p] == b'.' {
            p += 1;
            digits(&mut p);
        }
        // Exponent: 1e-3, but not the start of a name such as "1exp".
        if p < b.len() && (b[p] == b'e' || b[p] == b'E') {
            let mut q = p + 1;
            if q < b.len() && (b[q] == b'+' || b[q] == b'-') {
                q += 1;
            }
            if q < b.len() && b[q].is_ascii_digit() {
                p = q;
                digits(&mut p);
            }
        }
        let Ok(mut v) = self.src[start..p].parse::<f64>() else {
            return err(start, "Bad number");
        };
        self.pos = p;
        let scale = match self.peek() {
            Some('p') => Some(1e-12),
            Some('n') => Some(1e-9),
            Some('u') | Some('µ') => Some(1e-6),
            Some('m') => Some(1e-3),
            Some('k') => Some(1e3),
            Some('M') => Some(1e6),
            Some('G') => Some(1e9),
            _ => None,
        };
        if let Some(s) = scale {
            let c = self.peek().map_or(1, char::len_utf8);
            // A suffix must not run into a name ("2max" is an error, not 2m·ax).
            let next = self.src[self.pos + c..].chars().next();
            if !next.is_some_and(|n| n.is_ascii_alphanumeric()) {
                v *= s;
                self.pos += c;
            }
        }
        if self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '.')
        {
            return err(self.pos, "Expected an operator after a number");
        }
        self.ops.push(Op::Num(v as f32));
        Ok(())
    }
}

impl Formula {
    /// Compile `src`; errors carry the byte offset of the problem.
    pub fn parse(src: &str) -> Result<Formula, FormulaError> {
        if src.len() > MAX_LEN {
            return err(MAX_LEN, "Formula is too long");
        }
        if src.trim().is_empty() {
            return err(0, "Enter a formula, e.g. (CH1-CH2)*10");
        }
        let mut p = Parser {
            src,
            pos: 0,
            ops: Vec::new(),
        };
        p.expr()?;
        p.skip_ws();
        if p.pos < src.len() {
            let c = p.peek().unwrap_or(' ');
            return err(p.pos, &format!("Unexpected '{c}'"));
        }
        let mut depth = 0usize;
        let mut max = 0usize;
        for op in &p.ops {
            match op {
                Op::Num(_) | Op::Ch(_) | Op::T => depth += 1,
                Op::Neg | Op::Fn1(_) => {}
                _ => depth -= 1,
            }
            max = max.max(depth);
        }
        if max > MAX_DEPTH {
            return err(0, "Formula is nested too deeply");
        }
        Ok(Formula {
            ops: p.ops,
            depth: max,
        })
    }

    /// True if the formula reads the time `t` (so it is not a pure
    /// function of the two channel values).
    pub fn uses_time(&self) -> bool {
        self.ops.contains(&Op::T)
    }

    /// True if the formula reads channel `ch` (0 or 1).
    pub fn uses(&self, ch: u8) -> bool {
        self.ops.contains(&Op::Ch(ch))
    }

    /// Evaluate over `out.len()` samples. `chans[c]` is channel c in volts
    /// (shorter slices read as NaN past their end); sample `i` is at
    /// `t0 + i·dt` seconds from the trigger. `stack` is scratch space.
    pub fn eval(
        &self,
        chans: [&[f32]; 2],
        t0: f64,
        dt: f64,
        stack: &mut Vec<Vec<f32>>,
        out: &mut [f32],
    ) {
        let n = out.len();
        while stack.len() < self.depth {
            stack.push(Vec::new());
        }
        for s in stack.iter_mut().take(self.depth) {
            s.clear();
            s.resize(n, 0.0);
        }
        let mut sp = 0usize;
        for op in &self.ops {
            match *op {
                Op::Num(v) => {
                    stack[sp].fill(v);
                    sp += 1;
                }
                Op::Ch(c) => {
                    let src = chans[c as usize];
                    let dst = &mut stack[sp];
                    let k = src.len().min(n);
                    dst[..k].copy_from_slice(&src[..k]);
                    dst[k..].fill(f32::NAN);
                    sp += 1;
                }
                Op::T => {
                    for (i, d) in stack[sp].iter_mut().enumerate() {
                        *d = (t0 + i as f64 * dt) as f32;
                    }
                    sp += 1;
                }
                Op::Neg => stack[sp - 1].iter_mut().for_each(|x| *x = -*x),
                Op::Fn1(f) => {
                    let g: fn(f32) -> f32 = match f {
                        F1::Abs => f32::abs,
                        F1::Sqrt => f32::sqrt,
                        F1::Sin => f32::sin,
                        F1::Cos => f32::cos,
                        F1::Exp => f32::exp,
                        F1::Log => f32::ln,
                    };
                    stack[sp - 1].iter_mut().for_each(|x| *x = g(*x));
                }
                bin => {
                    sp -= 1;
                    let (lo, hi) = stack.split_at_mut(sp);
                    let (a, b) = (&mut lo[sp - 1], &hi[0]);
                    let g: fn(f32, f32) -> f32 = match bin {
                        Op::Add => |x, y| x + y,
                        Op::Sub => |x, y| x - y,
                        Op::Mul => |x, y| x * y,
                        Op::Div => |x, y| {
                            if y.abs() < crate::math::DIV_EPSILON {
                                f32::NAN
                            } else {
                                x / y
                            }
                        },
                        Op::Pow => f32::powf,
                        Op::Fn2(F2::Min) => f32::min,
                        Op::Fn2(F2::Max) => f32::max,
                        _ => unreachable!("unary and leaf ops are handled above"),
                    };
                    for (x, &y) in a.iter_mut().zip(b.iter()) {
                        *x = g(*x, y);
                    }
                }
            }
        }
        if sp == 1 {
            out.copy_from_slice(&stack[0][..n]);
        } else {
            out.fill(f32::NAN);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn eval1(src: &str, a: f32, b: f32) -> f32 {
        let f = Formula::parse(src).unwrap();
        let mut out = [0.0f32];
        f.eval([&[a], &[b]], 0.5, 1.0, &mut Vec::new(), &mut out);
        out[0]
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(eval1("(CH1-CH2)*10", 3.0, 1.0), 20.0);
        assert_eq!(eval1("ch1 - ch2 * 10", 3.0, 1.0), -7.0);
        assert_eq!(eval1("2^3^2", 0.0, 0.0), 512.0);
        assert_eq!(eval1("-2^2", 0.0, 0.0), -4.0);
        assert_eq!(eval1("max(CH1, CH2) + min(1, 2)", 3.0, 5.0), 6.0);
        assert_eq!(eval1("abs(CH1)/1k", -2000.0, 0.0), 2.0);
        assert!((eval1("1.5m + 2u", 0.0, 0.0) - 0.001502).abs() < 1e-9);
        assert_eq!(eval1("1e3 * t", 0.0, 0.0), 500.0);
        assert!(eval1("CH1 / CH2", 1.0, 0.0).is_nan());
        assert!((eval1("sin(pi/2)", 0.0, 0.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn errors_point_at_the_problem() {
        let e = |s: &str| Formula::parse(s).unwrap_err();
        assert_eq!(e("CH1 +").pos, 5);
        assert_eq!(e("CH3*2").pos, 0);
        assert_eq!(e("(CH1").pos, 4);
        assert_eq!(e("CH1 CH2").pos, 4);
        assert_eq!(e("max(CH1)").pos, 7);
        assert_eq!(e("2x").pos, 1);
        assert!(e("   ").msg.starts_with("Enter"));
        assert!(Formula::parse(&"(".repeat(300)).is_err());
    }

    #[test]
    fn columns_and_channels() {
        let f = Formula::parse("CH1*CH2 + t").unwrap();
        assert!(f.uses(0) && f.uses(1));
        let a = [1.0, 2.0, 3.0];
        let b = [2.0, 2.0];
        let mut out = [0.0f32; 3];
        f.eval([&a, &b], -1.0, 0.5, &mut Vec::new(), &mut out);
        assert_eq!(out[0], 1.0);
        assert_eq!(out[1], 3.5);
        assert!(out[2].is_nan()); // CH2 is shorter
    }
}
