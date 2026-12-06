//! A call's payload fields, each missing or mistyped one refused as an
//! `error` named after it (`missing_sql`, `invalid_limit`): a caller's
//! defect, not a failure the program declares.
use crate::Term;
use crate::message::Outcome;

/// A required text field.
pub fn text<'a>(payload: &'a Term, key: &str) -> Result<&'a str, Outcome> {
    match payload.get(key) {
        None | Some(Term::Nil) => Err(Outcome::error(format!("missing_{key}"))),
        Some(t) => t
            .as_str()
            .ok_or_else(|| Outcome::error(format!("invalid_{key}"))),
    }
}

/// An optional text field: `None` when missing or `nil`.
pub fn optional_text<'a>(payload: &'a Term, key: &str) -> Result<Option<&'a str>, Outcome> {
    match payload.get(key) {
        None | Some(Term::Nil) => Ok(None),
        Some(t) => t
            .as_str()
            .map(Some)
            .ok_or_else(|| Outcome::error(format!("invalid_{key}"))),
    }
}

/// An optional non-negative integer: `None` when missing or `nil`.
pub fn optional_uint(payload: &Term, key: &str) -> Result<Option<u64>, Outcome> {
    match payload.get(key) {
        None | Some(Term::Nil) => Ok(None),
        Some(t) => t
            .as_u64()
            .map(Some)
            .ok_or_else(|| Outcome::error(format!("invalid_{key}"))),
    }
}

/// A required list.
pub fn list<'a>(payload: &'a Term, key: &str) -> Result<&'a [Term], Outcome> {
    match payload.get(key) {
        None | Some(Term::Nil) => Err(Outcome::error(format!("missing_{key}"))),
        Some(t) => t
            .as_list()
            .ok_or_else(|| Outcome::error(format!("invalid_{key}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_and_their_refusals() {
        let p = Term::map([
            ("sql", Term::from("SELECT 1")),
            ("limit", Term::Int(5)),
            ("params", Term::List(vec![])),
            ("none", Term::Nil),
        ]);
        assert_eq!(text(&p, "sql"), Ok("SELECT 1"));
        assert_eq!(text(&p, "none"), Err(Outcome::error("missing_none")));
        assert_eq!(text(&p, "limit"), Err(Outcome::error("invalid_limit")));
        assert_eq!(optional_text(&p, "nosuch"), Ok(None));
        assert_eq!(optional_uint(&p, "limit"), Ok(Some(5)));
        assert_eq!(optional_uint(&p, "sql"), Err(Outcome::error("invalid_sql")));
        assert_eq!(list(&p, "params").map(<[Term]>::len), Ok(0));
        assert_eq!(list(&p, "x"), Err(Outcome::error("missing_x")));
    }
}
