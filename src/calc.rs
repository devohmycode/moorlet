//! A small calculator for the launcher: the value of an arithmetic expression typed in its field
//! (+ − × ÷, parentheses, decimals written with a comma or a point), written the French way.
//!
//! The parser is a plain recursive descent over the characters, without the spaces. A lone number
//! is not a calculation: at least one operation between two numbers is needed.

/// How deeply parentheses and signs may nest, so that a long run of them cannot exhaust the stack.
const DEEPEST: u32 = 32;
/// Results this large or larger are not shown: their digits would no longer be exact.
const LARGEST: f64 = 1e15;

/// The value of `text` when it is an arithmetic expression with at least one operation between
/// two numbers; None otherwise, and for a division by zero.
pub fn evaluate(text: &str) -> Option<f64> {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut parser = Parser { chars, at: 0, depth: 0, operations: 0 };
    let value = parser.sum()?;
    (parser.at == parser.chars.len() && parser.operations > 0 && value.is_finite() && value.abs() < LARGEST).then_some(value)
}

/// `value` as the launcher shows and copies it: a comma before the decimals, at most ten of them,
/// no trailing zeros.
pub fn written(value: f64) -> String {
    let text = if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        let fixed = format!("{value:.10}");
        fixed.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    if text == "-0" { "0".to_string() } else { text.replace('.', ",") }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    depth: u32,
    /// How many operations between two numbers were read.
    operations: u32,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(c @ ('+' | '-' | '−')) = self.peek() {
            self.at += 1;
            let right = self.product()?;
            self.operations += 1;
            value = if c == '+' { value + right } else { value - right };
        }
        Some(value)
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.factor()?;
        while let Some(c @ ('*' | '×' | '/' | '÷')) = self.peek() {
            self.at += 1;
            let right = self.factor()?;
            self.operations += 1;
            value = match c {
                '*' | '×' => value * right,
                _ if right == 0.0 => return None,
                _ => value / right,
            };
        }
        Some(value)
    }

    fn factor(&mut self) -> Option<f64> {
        match self.peek()? {
            '-' | '−' => {
                self.at += 1;
                self.nested(Self::factor).map(|v| -v)
            }
            '+' => {
                self.at += 1;
                self.nested(Self::factor)
            }
            '(' => {
                self.at += 1;
                let value = self.nested(Self::sum)?;
                if self.peek() != Some(')') {
                    return None;
                }
                self.at += 1;
                Some(value)
            }
            _ => self.number(),
        }
    }

    /// `inner`, one level deeper, or None past `DEEPEST`.
    fn nested(&mut self, inner: fn(&mut Self) -> Option<f64>) -> Option<f64> {
        if self.depth == DEEPEST {
            return None;
        }
        self.depth += 1;
        let value = inner(self);
        self.depth -= 1;
        value
    }

    /// Digits with at most one decimal separator, a point or a comma.
    fn number(&mut self) -> Option<f64> {
        let start = self.at;
        let mut separator = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.at += 1;
            } else if (c == '.' || c == ',') && !separator {
                separator = true;
                self.at += 1;
            } else {
                break;
            }
        }
        let digits = &self.chars[start..self.at];
        if !digits.iter().any(char::is_ascii_digit) {
            return None;
        }
        digits.iter().map(|&c| if c == ',' { '.' } else { c }).collect::<String>().parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(text: &str, value: f64) -> bool {
        evaluate(text).is_some_and(|v| (v - value).abs() < 1e-9)
    }

    #[test]
    fn follows_the_usual_priorities() {
        assert!(near("1+2", 3.0));
        assert!(near("2+3*4", 14.0));
        assert!(near("(2+3)*4", 20.0));
        assert!(near("10-4-3", 3.0));
        assert!(near("12/4/3", 1.0));
    }

    #[test]
    fn reads_decimals_and_unicode_signs() {
        assert!(near("1,5+1,5", 3.0));
        assert!(near("1.5×2", 3.0));
        assert!(near("10÷4", 2.5));
        assert!(near("7\u{2212}2", 5.0));
        assert!(near("1,5+1", 2.5));
        assert!(near("1 000 + 1", 1001.0));
    }

    #[test]
    fn reads_signs_and_spaces() {
        assert!(near("-3+5", 2.0));
        assert!(near("2*-3", -6.0));
        assert!(near(" 2 + 2 ", 4.0));
    }

    #[test]
    fn rejects_what_is_not_a_calculation() {
        for text in ["", "42", "-5", "(5)", "1/0", "2+", "2(3)", "1+2)", "(1+2", "abc", "calc", "1,2,3+1", "+", "."] {
            assert_eq!(evaluate(text), None, "{text:?}");
        }
    }

    #[test]
    fn limits_nesting_and_size() {
        let deep = "(".repeat(40) + "1+1" + &")".repeat(40);
        assert_eq!(evaluate(&deep), None);
        assert_eq!(evaluate("99999999*99999999"), None);
    }

    #[test]
    fn writes_the_french_way() {
        assert_eq!(written(3.0), "3");
        assert_eq!(written(2.5), "2,5");
        assert_eq!(written(0.1 + 0.2), "0,3");
        assert_eq!(written(1.0 / 3.0), "0,3333333333");
        assert_eq!(written(-0.0), "0");
        assert_eq!(written(-6.0), "-6");
    }
}
