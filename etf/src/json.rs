//! Terms as JSON and back, for people (the `beamports` tool) and for
//! storage (tantiport's stored metadata).
//!
//! Integers keep every digit, whatever their size; a float is written so
//! that it reads back as a float. A binary that is UTF-8 is a string; one
//! that isn't is `{"$base64": "..."}`, and such an object reads back as
//! the binary. `nil` is `null`.
use crate::term::{BigInt, Term, integer_text};
use crate::{Error, base64, codec::MAX_DEPTH, invalid};
use std::collections::BTreeMap;
use std::fmt::Write;

/// The key of a binary that isn't UTF-8.
pub const BASE64: &str = "$base64";

/// A term as compact JSON. A map key that isn't UTF-8 can't be written.
pub fn to_json(term: &Term) -> Result<String, Error> {
    let mut out = String::new();
    write_term(term, &mut out)?;
    Ok(out)
}

fn write_term(term: &Term, out: &mut String) -> Result<(), Error> {
    match term {
        Term::Int(_) | Term::Big(_) => out.push_str(&integer_text(term).unwrap()),
        // Debug keeps a point or an exponent, so 1.0 reads back as a float.
        Term::Float(f) if f.is_finite() => write!(out, "{f:?}").unwrap(),
        Term::Float(f) => write_term(&Term::float(*f), out)?,
        Term::Binary(b) => match std::str::from_utf8(b) {
            Ok(s) => write_string(s, out),
            Err(_) => {
                out.push('{');
                write_string(BASE64, out);
                out.push(':');
                write_string(&base64::encode(b), out);
                out.push('}');
            }
        },
        Term::List(v) => {
            out.push('[');
            for (i, item) in v.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_term(item, out)?;
            }
            out.push(']');
        }
        Term::Map(m) => {
            out.push('{');
            for (i, (k, v)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let key = std::str::from_utf8(k)
                    .map_err(|_| invalid("a map key that isn't UTF-8 has no JSON"))?;
                write_string(key, out);
                out.push(':');
                write_term(v, out)?;
            }
            out.push('}');
        }
        Term::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Term::Nil => out.push_str("null"),
    }
    Ok(())
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The term a JSON text stands for.
pub fn from_json(text: &str) -> Result<Term, Error> {
    let mut p = Parser {
        s: text.as_bytes(),
        pos: 0,
    };
    p.space();
    let term = p.value(0)?;
    p.space();
    if p.pos != p.s.len() {
        return Err(p.error("text after the value"));
    }
    Ok(term)
}

struct Parser<'a> {
    s: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn error(&self, what: &str) -> Error {
        invalid(format!("JSON: {what} at byte {}", self.pos))
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), Error> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected {:?}", c as char)))
        }
    }

    fn literal(&mut self, word: &str, term: Term) -> Result<Term, Error> {
        if self.s[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(term)
        } else {
            Err(self.error("an unknown word"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Term, Error> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deep"));
        }
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => Ok(Term::from(self.string()?)),
            Some(b't') => self.literal("true", Term::Bool(true)),
            Some(b'f') => self.literal("false", Term::Bool(false)),
            Some(b'n') => self.literal("null", Term::Nil),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.error("expected a value")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Term, Error> {
        self.expect(b'{')?;
        let mut m = BTreeMap::new();
        self.space();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Term::Map(m));
        }
        loop {
            self.space();
            let key = self.string()?;
            self.space();
            self.expect(b':')?;
            self.space();
            let value = self.value(depth + 1)?;
            if m.insert(key.into_bytes(), value).is_some() {
                return Err(self.error("a key twice"));
            }
            self.space();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.error("expected ',' or '}'")),
            }
        }
        if m.len() == 1
            && let Some(Term::Binary(coded)) = m.get(BASE64.as_bytes())
        {
            let text = std::str::from_utf8(coded).unwrap_or("");
            return base64::decode(text)
                .map(Term::Binary)
                .ok_or_else(|| self.error("$base64 that isn't base64"));
        }
        Ok(Term::Map(m))
    }

    fn array(&mut self, depth: usize) -> Result<Term, Error> {
        self.expect(b'[')?;
        let mut v = Vec::new();
        self.space();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Term::List(v));
        }
        loop {
            self.space();
            v.push(self.value(depth + 1)?);
            self.space();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
        Ok(Term::List(v))
    }

    fn number(&mut self) -> Result<Term, Error> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let digits = |p: &mut Self| {
            let from = p.pos;
            while matches!(p.peek(), Some(b'0'..=b'9')) {
                p.pos += 1;
            }
            p.pos - from
        };
        let int_start = self.pos;
        if digits(self) == 0 {
            return Err(self.error("a number without digits"));
        }
        if self.s[int_start] == b'0' && self.pos - int_start > 1 {
            return Err(self.error("a number with a leading zero"));
        }
        let mut float = false;
        if self.peek() == Some(b'.') {
            self.pos += 1;
            float = true;
            if digits(self) == 0 {
                return Err(self.error("a fraction without digits"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            float = true;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if digits(self) == 0 {
                return Err(self.error("an exponent without digits"));
            }
        }
        let text = std::str::from_utf8(&self.s[start..self.pos]).unwrap();
        if float {
            match text.parse::<f64>() {
                Ok(f) if f.is_finite() => Ok(Term::Float(f)),
                _ => Err(self.error("a float out of range")),
            }
        } else {
            Ok(BigInt::parse_decimal(text).expect("digits"))
        }
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let digits = self
            .s
            .get(self.pos..self.pos + 4)
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .ok_or_else(|| self.error("a \\u escape without four hex digits"))?;
        self.pos += 4;
        Ok(digits)
    }

    fn string(&mut self) -> Result<String, Error> {
        self.expect(b'"')?;
        let mut out = Vec::new();
        loop {
            let c = self
                .peek()
                .ok_or_else(|| self.error("an unterminated string"))?;
            self.pos += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let e = self
                        .peek()
                        .ok_or_else(|| self.error("an unterminated escape"))?;
                    self.pos += 1;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let mut code = self.hex4()?;
                            if (0xD800..0xDC00).contains(&code) {
                                if !self.s[self.pos..].starts_with(b"\\u") {
                                    return Err(self.error("a lone surrogate"));
                                }
                                self.pos += 2;
                                let low = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&low) {
                                    return Err(self.error("a lone surrogate"));
                                }
                                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            }
                            let ch = char::from_u32(code)
                                .ok_or_else(|| self.error("a lone surrogate"))?;
                            let mut buf = [0; 4];
                            out.extend(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return Err(self.error("an unknown escape")),
                    }
                }
                c if c < 0x20 => return Err(self.error("a control character in a string")),
                c => out.push(c),
            }
        }
        // The input is &str, and escapes write UTF-8: the bytes are UTF-8.
        Ok(String::from_utf8(out).expect("UTF-8"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_round_trip_through_json() {
        let term = Term::map([
            ("int", Term::Int(-42)),
            ("huge", BigInt::parse_decimal(&"7".repeat(60)).unwrap()),
            ("float", Term::Float(1.0)),
            ("small", Term::Float(1e-7)),
            ("text", Term::from("é \"quoted\" \\ \n\u{1}")),
            ("bytes", Term::Binary(vec![0xff, 0xfe, 0])),
            ("list", Term::List(vec![Term::Nil, Term::Bool(false)])),
            ("empty", Term::map::<&str>([])),
        ]);
        let json = to_json(&term).unwrap();
        assert_eq!(from_json(&json).unwrap(), term);
        assert!(json.contains(r#""bytes":{"$base64":"//4A"}"#));
        assert!(json.contains(r#""float":1.0"#));
    }

    #[test]
    fn reads_json_others_write() {
        let term = from_json(r#" {"a": [1, 2.5e3, "\u00e9\ud83d\ude00"], "b": null} "#).unwrap();
        assert_eq!(
            term.get("a"),
            Some(&Term::List(vec![
                Term::Int(1),
                Term::Float(2500.0),
                Term::from("é😀")
            ]))
        );
        assert_eq!(term.get("b"), Some(&Term::Nil));
    }

    #[test]
    fn refuses_what_is_not_json() {
        for bad in [
            "",
            "{",
            "[1,]",
            "01",
            "1.",
            "-",
            "\"\\ud800\"",
            "{\"a\":1,\"a\":2}",
            "tru",
            "1 2",
            "\"\u{1}\"",
            "1e999",
        ] {
            assert!(from_json(bad).is_err(), "{bad:?}");
        }
        assert!(to_json(&Term::Map(BTreeMap::from([(vec![0xff], Term::Nil)]))).is_err());
    }
}
