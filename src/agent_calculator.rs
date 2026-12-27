//! Bounded, side-effect-free arithmetic for the agent tool loop.
//! This is a small arithmetic grammar, not a script evaluator.
use crate::model::{Error, Result};
use serde_json::{Map, Value, json};

const MAX_BYTES: usize = 512;
const MAX_DEPTH: u8 = 16;

fn invalid() -> Error {
    Error::Invalid("invalid or out-of-range arithmetic expression".into())
}

fn finite(number: f64) -> Result<f64> {
    if number.is_finite() {
        Ok(number)
    } else {
        Err(invalid())
    }
}

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn eat(&mut self, token: char) -> bool {
        self.rest = self
            .rest
            .trim_start_matches(|c: char| c.is_ascii_whitespace());
        if let Some(rest) = self.rest.strip_prefix(token) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn expression(&mut self, depth: u8) -> Result<f64> {
        let mut value = self.product(depth)?;
        loop {
            if self.eat('+') {
                value = finite(value + self.product(depth)?)?;
            } else if self.eat('-') {
                value = finite(value - self.product(depth)?)?;
            } else {
                return Ok(value);
            }
        }
    }

    fn product(&mut self, depth: u8) -> Result<f64> {
        let mut value = self.atom(depth)?;
        loop {
            if self.eat('*') {
                value = finite(value * self.atom(depth)?)?;
            } else if self.eat('/') {
                let divisor = self.atom(depth)?;
                if divisor == 0.0 {
                    return Err(invalid());
                }
                value = finite(value / divisor)?;
            } else if self.eat('%') {
                let divisor = self.atom(depth)?;
                if divisor == 0.0 {
                    return Err(invalid());
                }
                value = finite(value % divisor)?;
            } else {
                return Ok(value);
            }
        }
    }

    fn atom(&mut self, depth: u8) -> Result<f64> {
        if depth > MAX_DEPTH {
            return Err(invalid());
        }
        if self.eat('+') {
            return self.atom(depth + 1);
        }
        if self.eat('-') {
            return finite(-self.atom(depth + 1)?);
        }
        if self.eat('(') {
            let value = self.expression(depth + 1)?;
            return if self.eat(')') {
                Ok(value)
            } else {
                Err(invalid())
            };
        }

        // A decimal literal; exponent notation, names, calls, commas,
        // assignment and all other syntax are deliberately unsupported.
        let len = self
            .rest
            .bytes()
            .take_while(|byte| byte.is_ascii_digit() || *byte == b'.')
            .count();
        if len == 0 {
            return Err(invalid());
        }
        let (number, rest) = self.rest.split_at(len);
        self.rest = rest;
        finite(number.parse::<f64>().map_err(|_| invalid())?)
    }
}

pub fn calculate(arguments: &Map<String, Value>) -> Result<Value> {
    let expression = arguments
        .get("expression")
        .and_then(Value::as_str)
        .filter(|expression| !expression.is_empty() && expression.len() <= MAX_BYTES)
        .ok_or_else(invalid)?;
    if arguments.len() != 1 || !expression.is_ascii() {
        return Err(invalid());
    }
    let mut parser = Parser { rest: expression };
    let number = parser.expression(0)?;
    if !parser.rest.trim().is_empty() {
        return Err(invalid());
    }
    Ok(json!({"value": number, "numeric_type": "binary64"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evaluate(text: &str) -> Result<f64> {
        let arguments = Map::from_iter([("expression".into(), json!(text))]);
        calculate(&arguments).map(|result| result["value"].as_f64().unwrap())
    }

    #[test]
    fn precedence_parentheses_signs_and_decimals() {
        assert_eq!(evaluate("2 + 4 * (3 - 1)").unwrap(), 10.0);
        assert_eq!(evaluate("-(2.5 + .5) / 2").unwrap(), -1.5);
        assert_eq!(evaluate("9 % 4 + 8 / 2 / 2").unwrap(), 3.0);
        assert_eq!(evaluate("1 - -2").unwrap(), 3.0);
        assert_eq!(evaluate("42 ").unwrap(), 42.0);
    }

    #[test]
    fn refuses_code_names_nonfinite_and_excessive_input() {
        for expression in [
            "", "1/0", "0%0", "NaN", "1e4", "1..2", "2(3)", "x=7", "sqrt(4)", "2; id", "5,6",
            "1 +", "(1", "1)", "1 2", "∞",
        ] {
            assert!(evaluate(expression).is_err(), "{expression:?}");
        }
        let huge = "9".repeat(310);
        assert!(evaluate(&huge).is_err());
        assert!(evaluate(&"1".repeat(513)).is_err());
        assert!(evaluate(&format!("{}1{}", "(".repeat(18), ")".repeat(18))).is_err());
        assert!(evaluate(&format!("{}1", "-".repeat(18))).is_err());
        assert!(
            calculate(&Map::from_iter([
                ("expression".into(), json!("2+2")),
                ("extra".into(), json!(true)),
            ]))
            .is_err()
        );
    }
}
