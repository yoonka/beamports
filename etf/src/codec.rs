//! Terms to Erlang's external term format and back: version 131, never
//! compressed, at most [`MAX_DEPTH`] levels deep. Decoding accepts what
//! Erlang's `term_to_binary/1` writes for the subset (lists of small
//! integers as strings, atoms in any of their four forms); encoding writes
//! what `binary_to_term(_, [:safe])` reads.
use crate::term::{BigInt, Term};
use crate::{Error, invalid};
use std::collections::BTreeMap;

/// How deep lists and maps may nest.
pub const MAX_DEPTH: usize = 64;

const VERSION: u8 = 131;
const NEW_FLOAT: u8 = 70;
const SMALL_INTEGER: u8 = 97;
const INTEGER: u8 = 98;
const ATOM: u8 = 100;
const NIL: u8 = 106;
const STRING: u8 = 107;
const LIST: u8 = 108;
const BINARY: u8 = 109;
const SMALL_BIG: u8 = 110;
const LARGE_BIG: u8 = 111;
const SMALL_ATOM: u8 = 115;
const MAP: u8 = 116;
const ATOM_UTF8: u8 = 118;
const SMALL_ATOM_UTF8: u8 = 119;

/// A term's bytes, starting with the version.
pub fn encode(term: &Term) -> Result<Vec<u8>, Error> {
    let mut out = vec![VERSION];
    encode_term(term, &mut out, 0)?;
    Ok(out)
}

fn encode_term(term: &Term, out: &mut Vec<u8>, depth: usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(invalid("nested too deep"));
    }
    match term {
        Term::Int(n) if (0..=255).contains(n) => out.extend([SMALL_INTEGER, *n as u8]),
        Term::Int(n) if i32::try_from(*n).is_ok() => {
            out.push(INTEGER);
            out.extend((*n as i32).to_be_bytes());
        }
        Term::Int(n) => {
            let mut magnitude = n.unsigned_abs().to_le_bytes().to_vec();
            while magnitude.last() == Some(&0) {
                magnitude.pop();
            }
            encode_big(*n < 0, &magnitude, out)?;
        }
        Term::Big(BigInt {
            negative,
            magnitude,
        }) => encode_big(*negative, magnitude, out)?,
        Term::Float(f) => {
            if !f.is_finite() {
                return Err(invalid("a float that isn't finite"));
            }
            out.push(NEW_FLOAT);
            out.extend(f.to_be_bytes());
        }
        Term::Binary(b) => {
            out.push(BINARY);
            out.extend(length(b.len())?.to_be_bytes());
            out.extend(b);
        }
        Term::List(v) if v.is_empty() => out.push(NIL),
        Term::List(v) => {
            out.push(LIST);
            out.extend(length(v.len())?.to_be_bytes());
            for item in v {
                encode_term(item, out, depth + 1)?;
            }
            out.push(NIL);
        }
        Term::Map(m) => {
            out.push(MAP);
            out.extend(length(m.len())?.to_be_bytes());
            for (k, v) in m {
                out.push(BINARY);
                out.extend(length(k.len())?.to_be_bytes());
                out.extend(k);
                encode_term(v, out, depth + 1)?;
            }
        }
        Term::Bool(true) => atom("true", out),
        Term::Bool(false) => atom("false", out),
        Term::Nil => atom("nil", out),
    }
    Ok(())
}

fn encode_big(negative: bool, magnitude: &[u8], out: &mut Vec<u8>) -> Result<(), Error> {
    if magnitude.len() <= 255 {
        out.extend([SMALL_BIG, magnitude.len() as u8]);
    } else {
        out.push(LARGE_BIG);
        out.extend(length(magnitude.len())?.to_be_bytes());
    }
    out.push(u8::from(negative));
    out.extend(magnitude);
    Ok(())
}

fn atom(name: &str, out: &mut Vec<u8>) {
    out.extend([SMALL_ATOM_UTF8, name.len() as u8]);
    out.extend(name.as_bytes());
}

fn length(n: usize) -> Result<u32, Error> {
    u32::try_from(n).map_err(|_| Error::Limit("term_limit"))
}

/// The term in `bytes`, which must hold exactly one.
pub fn decode(bytes: &[u8]) -> Result<Term, Error> {
    if bytes.first() != Some(&VERSION) {
        return Err(invalid("no version 131"));
    }
    let mut d = Decoder { bytes, pos: 1 };
    let term = d.term(0)?;
    if d.pos != bytes.len() {
        return Err(invalid("bytes after the term"));
    }
    Ok(term)
}

struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| invalid("the term ends early"))?;
        let b = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(b)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<usize, Error> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()) as usize)
    }

    fn u32(&mut self) -> Result<usize, Error> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()) as usize)
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    // A count of elements, each at least one byte: never more than remain.
    fn count(&mut self, per_item: usize) -> Result<usize, Error> {
        let n = self.u32()?;
        if n.saturating_mul(per_item) > self.remaining() {
            return Err(invalid("more elements than bytes"));
        }
        Ok(n)
    }

    fn term(&mut self, depth: usize) -> Result<Term, Error> {
        if depth > MAX_DEPTH {
            return Err(invalid("nested too deep"));
        }
        Ok(match self.byte()? {
            SMALL_INTEGER => Term::Int(i128::from(self.byte()?)),
            INTEGER => Term::Int(i128::from(i32::from_be_bytes(
                self.take(4)?.try_into().unwrap(),
            ))),
            SMALL_BIG => {
                let n = self.byte()? as usize;
                self.big(n)?
            }
            LARGE_BIG => {
                let n = self.u32()?;
                self.big(n)?
            }
            NEW_FLOAT => {
                let f = f64::from_be_bytes(self.take(8)?.try_into().unwrap());
                if !f.is_finite() {
                    return Err(invalid("a float that isn't finite"));
                }
                Term::Float(f)
            }
            BINARY => {
                let n = self.u32()?;
                Term::Binary(self.take(n)?.to_vec())
            }
            NIL => Term::List(vec![]),
            STRING => {
                let n = self.u16()?;
                Term::List(
                    self.take(n)?
                        .iter()
                        .map(|b| Term::Int(i128::from(*b)))
                        .collect(),
                )
            }
            LIST => {
                let n = self.count(1)?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.term(depth + 1)?);
                }
                if self.byte()? != NIL {
                    return Err(invalid("an improper list"));
                }
                Term::List(v)
            }
            MAP => {
                let n = self.count(2)?;
                let mut m = BTreeMap::new();
                for _ in 0..n {
                    let Term::Binary(k) = self.term(depth + 1)? else {
                        return Err(invalid("a map key that isn't a binary"));
                    };
                    let v = self.term(depth + 1)?;
                    if m.insert(k, v).is_some() {
                        return Err(invalid("a map key twice"));
                    }
                }
                Term::Map(m)
            }
            ATOM | ATOM_UTF8 => {
                let n = self.u16()?;
                self.atom(n)?
            }
            SMALL_ATOM | SMALL_ATOM_UTF8 => {
                let n = self.byte()? as usize;
                self.atom(n)?
            }
            tag => return Err(invalid(format!("tag {tag} isn't in the subset"))),
        })
    }

    fn big(&mut self, n: usize) -> Result<Term, Error> {
        let sign = self.byte()?;
        if sign > 1 {
            return Err(invalid("a big integer's sign"));
        }
        Ok(BigInt::term(sign == 1, self.take(n)?.to_vec()))
    }

    fn atom(&mut self, n: usize) -> Result<Term, Error> {
        match self.take(n)? {
            b"true" => Ok(Term::Bool(true)),
            b"false" => Ok(Term::Bool(false)),
            b"nil" => Ok(Term::Nil),
            _ => Err(invalid("an atom other than true, false and nil")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(term: Term) {
        assert_eq!(decode(&encode(&term).unwrap()).unwrap(), term);
    }

    #[test]
    fn every_kind_of_term_round_trips() {
        for n in [
            0i128,
            255,
            256,
            -1,
            i32::MAX as i128,
            i32::MIN as i128 - 1,
            i64::MAX as i128,
            i128::MAX,
            i128::MIN,
        ] {
            round_trip(Term::Int(n));
        }
        round_trip(Term::from(u128::MAX));
        round_trip(BigInt::parse_decimal(&"9".repeat(700)).unwrap());
        round_trip(Term::Float(-0.5));
        round_trip(Term::map([
            ("text", Term::from("héllo")),
            ("bytes", Term::Binary(vec![0xff, 0, 10])),
            (
                "list",
                Term::List(vec![Term::Nil, Term::Bool(true), Term::Bool(false)]),
            ),
            ("empty", Term::List(vec![])),
            ("map", Term::map::<&str>([])),
        ]));
    }

    // Bytes as Erlang/OTP 28 writes them: term_to_binary/1 of each.
    #[test]
    fn reads_what_erlang_writes() {
        // [1, 2, 3], a string.
        assert_eq!(
            decode(&[131, 107, 0, 3, 1, 2, 3]).unwrap(),
            Term::List(vec![Term::Int(1), Term::Int(2), Term::Int(3)])
        );
        // %{"a" => true}
        assert_eq!(
            decode(&[
                131, 116, 0, 0, 0, 1, 109, 0, 0, 0, 1, b'a', 119, 4, b't', b'r', b'u', b'e'
            ])
            .unwrap(),
            Term::map([("a", Term::Bool(true))])
        );
        // nil as an old atom (ATOM_EXT).
        assert_eq!(
            decode(&[131, 100, 0, 3, b'n', b'i', b'l']).unwrap(),
            Term::Nil
        );
        // 1 bsl 64, a small big.
        assert_eq!(
            decode(&[131, 110, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]).unwrap(),
            Term::Int(1 << 64)
        );
        // 1.5
        assert_eq!(
            decode(&[131, 70, 63, 248, 0, 0, 0, 0, 0, 0]).unwrap(),
            Term::Float(1.5)
        );
    }

    #[test]
    fn refuses_what_is_outside_the_subset() {
        // A compressed term, an atom, a tuple, a pid.
        assert!(decode(&[131, 80, 0, 0, 0, 0]).is_err());
        assert!(decode(&[131, 119, 3, b'f', b'o', b'o']).is_err());
        assert!(decode(&[131, 104, 0]).is_err());
        assert!(decode(&[131, 88]).is_err());
        // An improper list [1 | 2], a map with an integer key.
        assert!(decode(&[131, 108, 0, 0, 0, 1, 97, 1, 97, 2]).is_err());
        assert!(decode(&[131, 116, 0, 0, 0, 1, 97, 1, 97, 2]).is_err());
        // No version; a byte after the term; a count larger than the bytes.
        assert!(decode(&[97, 1]).is_err());
        assert!(decode(&[131, 97, 1, 0]).is_err());
        assert!(decode(&[131, 108, 255, 255, 255, 255]).is_err());
        // Too deep.
        let mut deep = vec![131];
        for _ in 0..=MAX_DEPTH {
            deep.extend([108, 0, 0, 0, 1]);
        }
        deep.push(106);
        deep.extend(std::iter::repeat_n(106, MAX_DEPTH + 1));
        assert!(decode(&deep).is_err());
        assert!(encode(&Term::Float(f64::NAN)).is_err());
    }
}
