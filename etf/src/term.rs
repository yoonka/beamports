//! The terms that travel: what Erlang's external term format can say that
//! the protocol accepts, and nothing else.
use std::collections::BTreeMap;

/// A term of the protocol's subset.
///
/// Text and bytes are both binaries, as in Erlang. A value the subset has
/// no type for travels as text that the receiver's contract names: a date
/// or a timestamp in ISO 8601, a decimal in its decimal notation.
#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    /// An integer that fits 128 bits.
    Int(i128),
    /// An integer that doesn't fit 128 bits.
    Big(BigInt),
    /// A finite float. NaN and the infinities aren't Erlang floats:
    /// [`Term::float`] makes them text.
    Float(f64),
    Binary(Vec<u8>),
    List(Vec<Term>),
    /// A map, its keys binaries.
    Map(BTreeMap<Vec<u8>, Term>),
    Bool(bool),
    /// The atom `nil`, Elixir's absent value.
    Nil,
}

/// An integer beyond 128 bits: its sign and magnitude, the magnitude's
/// bytes least significant first, without trailing zeros.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigInt {
    pub negative: bool,
    pub magnitude: Vec<u8>,
}

impl Term {
    /// A map from pairs of a key and a term.
    pub fn map<K: AsRef<[u8]>>(pairs: impl IntoIterator<Item = (K, Term)>) -> Term {
        Term::Map(
            pairs
                .into_iter()
                .map(|(k, v)| (k.as_ref().to_vec(), v))
                .collect(),
        )
    }

    /// A float, or the text `NaN`, `Infinity` or `-Infinity` for one that
    /// Erlang can't hold.
    pub fn float(f: f64) -> Term {
        if f.is_finite() {
            Term::Float(f)
        } else if f.is_nan() {
            Term::from("NaN")
        } else if f > 0.0 {
            Term::from("Infinity")
        } else {
            Term::from("-Infinity")
        }
    }

    /// The term under `key` in a map; `None` for a missing key or another
    /// term than a map.
    pub fn get(&self, key: &str) -> Option<&Term> {
        match self {
            Term::Map(m) => m.get(key.as_bytes()),
            _ => None,
        }
    }

    /// A binary that is UTF-8, as text.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Term::Binary(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Term::Binary(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Term::Int(n) => i64::try_from(*n).ok(),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Term::Int(n) => u64::try_from(*n).ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Term::Float(f) => Some(*f),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Term::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Term]> {
        match self {
            Term::List(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&BTreeMap<Vec<u8>, Term>> {
        match self {
            Term::Map(m) => Some(m),
            _ => None,
        }
    }

    pub fn is_nil(&self) -> bool {
        matches!(self, Term::Nil)
    }
}

impl From<&str> for Term {
    fn from(s: &str) -> Self {
        Term::Binary(s.as_bytes().to_vec())
    }
}

impl From<String> for Term {
    fn from(s: String) -> Self {
        Term::Binary(s.into_bytes())
    }
}

impl From<&[u8]> for Term {
    fn from(b: &[u8]) -> Self {
        Term::Binary(b.to_vec())
    }
}

impl From<Vec<u8>> for Term {
    fn from(b: Vec<u8>) -> Self {
        Term::Binary(b)
    }
}

impl From<bool> for Term {
    fn from(b: bool) -> Self {
        Term::Bool(b)
    }
}

impl From<f64> for Term {
    fn from(f: f64) -> Self {
        Term::float(f)
    }
}

impl From<Vec<Term>> for Term {
    fn from(v: Vec<Term>) -> Self {
        Term::List(v)
    }
}

impl<T: Into<Term>> From<Option<T>> for Term {
    fn from(v: Option<T>) -> Self {
        v.map_or(Term::Nil, Into::into)
    }
}

macro_rules! from_integer {
    ($($t:ty),*) => {$(
        impl From<$t> for Term {
            fn from(n: $t) -> Self {
                Term::Int(n as i128)
            }
        }
    )*};
}
from_integer!(i8, i16, i32, i64, i128, u8, u16, u32, u64, usize);

impl From<u128> for Term {
    fn from(n: u128) -> Self {
        match i128::try_from(n) {
            Ok(n) => Term::Int(n),
            Err(_) => Term::Big(BigInt::from_magnitude(false, n.to_le_bytes().to_vec())),
        }
    }
}

impl BigInt {
    /// An integer from its sign and magnitude (least significant byte
    /// first): [`Term::Int`] when it fits 128 bits.
    pub fn term(negative: bool, magnitude: Vec<u8>) -> Term {
        let big = BigInt::from_magnitude(negative, magnitude);
        if big.magnitude.len() <= 16 {
            let mut b = [0u8; 16];
            b[..big.magnitude.len()].copy_from_slice(&big.magnitude);
            let m = u128::from_le_bytes(b);
            if !negative {
                if let Ok(n) = i128::try_from(m) {
                    return Term::Int(n);
                }
            } else if m <= i128::MAX as u128 + 1 {
                return Term::Int((m as i128).wrapping_neg());
            }
        }
        Term::Big(big)
    }

    fn from_magnitude(negative: bool, mut magnitude: Vec<u8>) -> BigInt {
        while magnitude.last() == Some(&0) {
            magnitude.pop();
        }
        BigInt {
            negative: negative && !magnitude.is_empty(),
            magnitude,
        }
    }

    /// The integer in decimal notation.
    pub fn to_decimal(&self) -> String {
        let mut digits = Vec::new();
        let mut m = self.magnitude.clone();
        while !m.is_empty() {
            // Divide the little-endian magnitude by 10, keeping the remainder.
            let mut rem = 0u32;
            for byte in m.iter_mut().rev() {
                let cur = (rem << 8) | u32::from(*byte);
                *byte = (cur / 10) as u8;
                rem = cur % 10;
            }
            digits.push(b'0' + rem as u8);
            while m.last() == Some(&0) {
                m.pop();
            }
        }
        if digits.is_empty() {
            digits.push(b'0');
        }
        if self.negative {
            digits.push(b'-');
        }
        digits.reverse();
        String::from_utf8(digits).expect("ASCII digits")
    }

    /// An integer from decimal digits, with an optional leading `-`.
    pub fn parse_decimal(text: &str) -> Option<Term> {
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let mut m: Vec<u8> = Vec::new();
        for c in digits.bytes() {
            // m = m * 10 + digit, little-endian.
            let mut carry = u32::from(c - b'0');
            for byte in m.iter_mut() {
                let cur = u32::from(*byte) * 10 + carry;
                *byte = cur as u8;
                carry = cur >> 8;
            }
            while carry > 0 {
                m.push(carry as u8);
                carry >>= 8;
            }
        }
        Some(BigInt::term(negative, m))
    }
}

/// An integer term in decimal notation.
pub fn integer_text(term: &Term) -> Option<String> {
    match term {
        Term::Int(n) => Some(n.to_string()),
        Term::Big(b) => Some(b.to_decimal()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_integers_fold_into_int_when_they_fit() {
        assert_eq!(BigInt::term(false, vec![1, 0, 0]), Term::Int(1));
        assert_eq!(BigInt::term(true, vec![]), Term::Int(0));
        let min = (i128::MIN).unsigned_abs().to_le_bytes().to_vec();
        assert_eq!(BigInt::term(true, min), Term::Int(i128::MIN));
        assert!(matches!(Term::from(u128::MAX), Term::Big(_)));
    }

    #[test]
    fn decimal_round_trip() {
        for text in [
            "0",
            "-1",
            "170141183460469231731687303715884105727",
            "-170141183460469231731687303715884105728",
            "340282366920938463463374607431768211455",
            "-123456789012345678901234567890123456789012345678901234567890",
        ] {
            let term = BigInt::parse_decimal(text).unwrap();
            assert_eq!(integer_text(&term).unwrap(), text);
        }
        assert!(BigInt::parse_decimal("1.5").is_none());
        assert!(BigInt::parse_decimal("-").is_none());
    }

    #[test]
    fn floats_erlang_cannot_hold_are_text() {
        assert_eq!(Term::float(f64::NAN), Term::from("NaN"));
        assert_eq!(Term::float(f64::NEG_INFINITY), Term::from("-Infinity"));
        assert_eq!(Term::float(1.5), Term::Float(1.5));
    }
}
