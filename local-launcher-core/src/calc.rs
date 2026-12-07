//! Safe arithmetic evaluation for direct input like `6+6=`.
//!
//! No `eval()`, no external crates: a small recursive-descent parser
//! over f64. Supports + - * / % ^ (power), postfix ! (factorial),
//! parentheses, unary minus, and the same function/constant set as the
//! calc plugin (sqrt/sin/cos/tan/log/ln/log10/abs/round, pi/e).
//! Only used for direct input that ends with `=` (spec §3.3); a bare
//! `6+6` (no `=`) is deliberately NOT treated as arithmetic, so it can
//! still match a local file search.

/// Evaluate an arithmetic expression. Returns Err on any syntax error,
/// division by zero, or out-of-domain function call.
pub fn eval(expr: &str) -> Result<f64, String> {
    let mut p = Parser {
        chars: expr.chars().collect(),
        pos: 0,
    };
    p.skip_ws();
    let v = p.parse_expr()?;
    p.skip_ws();
    if p.pos != p.chars.len() {
        return Err(format!("unexpected character at {}", p.pos));
    }
    if !v.is_finite() {
        return Err("result is not finite".to_string());
    }
    Ok(v)
}

/// Format a result the way the calc plugin does: integers with thousands
/// separators, other values with Rust's default float display.
pub fn format_result(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        let n = v as i64;
        let neg = n < 0;
        let digits: Vec<char> = n.unsigned_abs().to_string().chars().collect();
        let mut out = String::new();
        for (i, c) in digits.iter().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(*c);
        }
        if neg {
            format!("-{out}")
        } else {
            out
        }
    } else {
        format!("{v}")
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

/// Factorial: only non-negative integers up to 170 (171! overflows f64).
fn factorial(v: f64) -> Result<f64, String> {
    if v < 0.0 || v.fract() != 0.0 || v > 170.0 {
        return Err("factorial needs a non-negative integer <= 170".to_string());
    }
    let mut acc = 1.0;
    let mut n = v as u64;
    while n > 1 {
        acc *= n as f64;
        n -= 1;
    }
    Ok(acc)
}

impl Parser {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Result<f64, String> {
        let mut v = self.parse_term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('+') => {
                    self.pos += 1;
                    v += self.parse_term()?;
                }
                Some('-') => {
                    self.pos += 1;
                    v -= self.parse_term()?;
                }
                _ => return Ok(v),
            }
        }
    }

    fn parse_term(&mut self) -> Result<f64, String> {
        let mut v = self.parse_factor()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    v *= self.parse_factor()?;
                }
                Some('/') => {
                    self.pos += 1;
                    let d = self.parse_factor()?;
                    if d == 0.0 {
                        return Err("division by zero".to_string());
                    }
                    v /= d;
                }
                Some('%') => {
                    self.pos += 1;
                    let d = self.parse_factor()?;
                    if d == 0.0 {
                        return Err("modulo by zero".to_string());
                    }
                    v %= d;
                }
                _ => return Ok(v),
            }
        }
    }

    fn parse_factor(&mut self) -> Result<f64, String> {
        let mut base = self.parse_unary()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('!') => {
                    self.pos += 1;
                    base = factorial(base)?;
                }
                Some('^') => {
                    self.pos += 1;
                    let exp = self.parse_factor()?;
                    base = base.powf(exp);
                }
                _ => return Ok(base),
            }
        }
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        self.skip_ws();
        match self.peek() {
            Some('-') => {
                self.pos += 1;
                Ok(-self.parse_unary()?)
            }
            Some('+') => {
                self.pos += 1;
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        self.skip_ws();
        match self.peek() {
            Some('(') => {
                self.pos += 1;
                let v = self.parse_expr()?;
                self.skip_ws();
                if self.peek() != Some(')') {
                    return Err("missing ')'".to_string());
                }
                self.pos += 1;
                Ok(v)
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.parse_number(),
            Some(c) if c.is_ascii_alphabetic() => {
                let start = self.pos;
                // Function/constant names are letters, except log10.
                while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_alphanumeric() {
                    self.pos += 1;
                }
                let name: String = self.chars[start..self.pos].iter().collect();
                match name.as_str() {
                    "pi" => Ok(std::f64::consts::PI),
                    "e" => Ok(std::f64::consts::E),
                    "sqrt" | "sin" | "cos" | "tan" | "log" | "ln" | "log10" | "abs"
                    | "round" => {
                        self.skip_ws();
                        if self.peek() != Some('(') {
                            return Err(format!("expected '(' after {name}"));
                        }
                        self.pos += 1;
                        let arg = self.parse_expr()?;
                        self.skip_ws();
                        if self.peek() != Some(')') {
                            return Err(format!("missing ')' after {name}"));
                        }
                        self.pos += 1;
                        match name.as_str() {
                            "sqrt" => {
                                if arg < 0.0 {
                                    Err("sqrt of negative number".to_string())
                                } else {
                                    Ok(arg.sqrt())
                                }
                            }
                            "sin" => Ok(arg.sin()),
                            "cos" => Ok(arg.cos()),
                            "tan" => Ok(arg.tan()),
                            "log" | "ln" => {
                                if arg <= 0.0 {
                                    Err("log of non-positive number".to_string())
                                } else {
                                    Ok(arg.ln())
                                }
                            }
                            "log10" => {
                                if arg <= 0.0 {
                                    Err("log of non-positive number".to_string())
                                } else {
                                    Ok(arg.log10())
                                }
                            }
                            "abs" => Ok(arg.abs()),
                            "round" => Ok(arg.round()),
                            _ => unreachable!(),
                        }
                    }
                    _ => Err(format!("unknown name '{name}'")),
                }
            }
            _ => Err("expected a number or '('".to_string()),
        }
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        let mut seen_dot = false;
        while self.pos < self.chars.len() {
            let c = self.chars[self.pos];
            if c.is_ascii_digit() {
                self.pos += 1;
            } else if c == '.' && !seen_dot {
                seen_dot = true;
                self.pos += 1;
            } else if (c == 'e' || c == 'E')
                && self.pos + 1 < self.chars.len()
                && (self.chars[self.pos + 1].is_ascii_digit()
                    || ((self.chars[self.pos + 1] == '+' || self.chars[self.pos + 1] == '-')
                        && self.pos + 2 < self.chars.len()
                        && self.chars[self.pos + 2].is_ascii_digit()))
            {
                // Scientific notation, e.g. 1e3.
                self.pos += 1;
                if self.chars[self.pos] == '+' || self.chars[self.pos] == '-' {
                    self.pos += 1;
                }
                while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f64>()
            .map_err(|_| format!("invalid number '{text}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_arithmetic() {
        // W-CALC-01: precedence and parentheses.
        assert_eq!(eval("6+6").unwrap(), 12.0);
        assert_eq!(eval("2*3+4").unwrap(), 10.0);
        assert_eq!(eval("2+3*4").unwrap(), 14.0);
        assert_eq!(eval("(1+2)*3").unwrap(), 9.0);
        // W-CALC-02: division and modulo, including float modulo.
        assert_eq!(eval("10/4").unwrap(), 2.5);
        assert_eq!(eval("10%3").unwrap(), 1.0);
        assert_eq!(eval("10.5%3").unwrap(), 1.5);
        // W-CALC-03: power is right-associative.
        assert_eq!(eval("2^10").unwrap(), 1024.0);
        assert_eq!(eval("2^3^2").unwrap(), 512.0);
        // W-CALC-04: unary minus and nested parentheses.
        assert_eq!(eval("-5+3").unwrap(), -2.0);
        assert_eq!(eval("-(2+3)").unwrap(), -5.0);
        assert_eq!(eval("((1+2))").unwrap(), 3.0);
        // W-CALC-06: scientific notation.
        assert_eq!(eval("1e3+1").unwrap(), 1001.0);
        assert_eq!(eval("1.5e-3").unwrap(), 0.0015);
    }

    #[test]
    fn functions_and_constants() {
        // W-CALC-05: every function and constant.
        assert_eq!(eval("sqrt(16)").unwrap(), 4.0);
        assert_eq!(eval("sin(0)").unwrap(), 0.0);
        assert_eq!(eval("cos(0)").unwrap(), 1.0);
        assert_eq!(eval("tan(0)").unwrap(), 0.0);
        assert_eq!(eval("log(1)").unwrap(), 0.0);
        assert_eq!(eval("ln(1)").unwrap(), 0.0);
        assert_eq!(eval("log10(100)").unwrap(), 2.0);
        assert_eq!(eval("abs(0-7)").unwrap(), 7.0);
        assert_eq!(eval("round(2.5)").unwrap(), 3.0);
        // Factorial: postfix, binds tighter than power.
        assert_eq!(eval("5!").unwrap(), 120.0);
        assert_eq!(eval("0!").unwrap(), 1.0);
        assert_eq!(eval("(2+3)!").unwrap(), 120.0);
        assert_eq!(eval("2^3!").unwrap(), 64.0);
        assert!(eval("(-1)!").is_err());
        assert!(eval("2.5!").is_err());
        // W-CALC-06: pi and e.
        assert!((eval("pi").unwrap() - std::f64::consts::PI).abs() < 1e-12);
        assert!((eval("e").unwrap() - std::f64::consts::E).abs() < 1e-12);
    }

    #[test]
    fn errors_are_errors() {
        // W-CALC-08: division / modulo by zero, including computed zero.
        assert!(eval("1/0").is_err());
        assert!(eval("1%0").is_err());
        assert!(eval("1/(2-2)").is_err());
        assert!(eval("1/0").unwrap_err().contains("division by zero"));
        assert!(eval("1%0").unwrap_err().contains("modulo by zero"));
        // W-CALC-09: out-of-domain function calls.
        assert!(eval("sqrt(0-1)").is_err());
        assert!(eval("log(0)").is_err());
        assert!(eval("log(0-1)").is_err());
        // W-CALC-10: syntax errors never panic.
        assert!(eval("abc").is_err());
        assert!(eval("6+").is_err());
        assert!(eval("(1+2").is_err());
        assert!(eval("").is_err());
        assert!(eval("6++").is_err());
        assert!(eval("1..2").is_err());
        assert!(eval("2^^3").is_err());
    }

    #[test]
    fn non_finite_results_are_errors() {
        // W-CALC-11: overflow to infinity is an error, not a result.
        let e = eval("1e308*10").unwrap_err();
        assert!(e.contains("not finite"), "unexpected error: {e}");
        let e = eval("2^1024").unwrap_err();
        assert!(e.contains("not finite"), "unexpected error: {e}");
    }

    #[test]
    fn unknown_names_are_errors() {
        // W-CALC-12: unknown function / constant names.
        let e = eval("foo(1)").unwrap_err();
        assert!(e.contains("unknown name"), "unexpected error: {e}");
        let e = eval("xyz").unwrap_err();
        assert!(e.contains("unknown name"), "unexpected error: {e}");
    }

    #[test]
    fn format_uses_thousands_separator() {
        assert_eq!(format_result(12.0), "12");
        assert_eq!(format_result(1234567.0), "1,234,567");
        assert_eq!(format_result(-1234.0), "-1,234");
        assert_eq!(format_result(2.5), "2.5");
    }
}
