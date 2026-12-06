//! The protocol's messages, each a map with `"type"`:
//!
//! | Type | From | Fields |
//! |---|---|---|
//! | `hello` | program, first | `protocol` (2), `program`, `version`, `operations`, `concurrency` |
//! | `state` | program, any time | `dimension` (`"life"`, `"condition"`, `"reach"`), `state`, and `reason` where there is one |
//! | `call` | caller | `id` (an integer), `operation`, `payload` (a map) |
//! | `reply` | program | `id`, and one of `ok` (the data), `fail` (`%{"port", "details"}`) or `error` (a message) |
//! | `cancel` | caller | `id` |
//!
//! A program says what it is (`hello`), then that it runs (life
//! `"running"`, once it can take calls). `fail` is a failure the program
//! declares, a port of the operation's; `error` is a defect or a refused
//! message.
use crate::Term;

/// The protocol's version, in `hello`.
pub const PROTOCOL: i64 = 2;

/// What a program says first.
pub fn hello(program: &str, version: &str, operations: &[&str], concurrency: u32) -> Term {
    Term::map([
        ("type", Term::from("hello")),
        ("protocol", Term::from(PROTOCOL)),
        ("program", Term::from(program)),
        ("version", Term::from(version)),
        (
            "operations",
            Term::List(operations.iter().map(|o| Term::from(*o)).collect()),
        ),
        ("concurrency", Term::from(concurrency)),
    ])
}

/// A state of the program's: life `"running"` once it takes calls,
/// `"failed"` before it exits for good.
pub fn state(dimension: &str, state: &str, reason: Option<&str>) -> Term {
    let mut pairs = vec![
        ("type", Term::from("state")),
        ("dimension", Term::from(dimension)),
        ("state", Term::from(state)),
    ];
    if let Some(reason) = reason {
        pairs.push(("reason", Term::from(reason)));
    }
    Term::map(pairs)
}

/// A call, as a caller writes it.
pub fn call(id: i64, operation: &str, payload: Term) -> Term {
    Term::map([
        ("type", Term::from("call")),
        ("id", Term::from(id)),
        ("operation", Term::from(operation)),
        ("payload", payload),
    ])
}

/// A cancel, as a caller writes it.
pub fn cancel(id: i64) -> Term {
    Term::map([("type", Term::from("cancel")), ("id", Term::from(id))])
}

/// How a call ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The call's data.
    Ok(Term),
    /// A failure the program declares: the operation's port, and details.
    Fail { port: String, details: Term },
    /// A defect, or a call the program refused.
    Error(String),
}

impl Outcome {
    /// A declared failure with a message as its details.
    pub fn fail(port: &str, message: impl Into<String>) -> Outcome {
        Outcome::Fail {
            port: port.into(),
            details: Term::map([("message", Term::from(message.into()))]),
        }
    }

    pub fn error(message: impl Into<String>) -> Outcome {
        Outcome::Error(message.into())
    }
}

/// The reply to the call `id`.
pub fn reply(id: &Term, outcome: Outcome) -> Term {
    let (key, value) = match outcome {
        Outcome::Ok(data) => ("ok", data),
        Outcome::Fail { port, details } => (
            "fail",
            Term::map([("port", Term::from(port)), ("details", details)]),
        ),
        Outcome::Error(message) => ("error", Term::from(message)),
    };
    Term::map([
        ("type", Term::from("reply")),
        ("id", id.clone()),
        (key, value),
    ])
}

/// A message a caller sends.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Call {
        id: Term,
        operation: String,
        payload: Term,
    },
    Cancel {
        id: Term,
    },
}

/// The call or cancel a term is; else why not, with the id where the term
/// has one, so that the refusal can be a reply.
pub fn incoming(term: Term) -> Result<Incoming, (Option<Term>, String)> {
    let id = term
        .get("id")
        .filter(|id| matches!(id, Term::Int(_)))
        .cloned();
    let refuse = |reason: &str| (id.clone(), reason.to_string());
    match term.get("type").and_then(Term::as_str) {
        Some("call") => {
            let id = id.clone().ok_or_else(|| refuse("missing_id"))?;
            let operation = term
                .get("operation")
                .and_then(Term::as_str)
                .ok_or_else(|| refuse("missing_operation"))?
                .to_string();
            let payload = match term.get("payload") {
                None => Term::map::<&str>([]),
                Some(p @ Term::Map(_)) => p.clone(),
                Some(_) => return Err(refuse("invalid_payload")),
            };
            Ok(Incoming::Call {
                id,
                operation,
                payload,
            })
        }
        Some("cancel") => Ok(Incoming::Cancel {
            id: id.clone().ok_or_else(|| refuse("missing_id"))?,
        }),
        _ => Err(refuse("invalid_message")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_read_and_a_reply_carries_its_id() {
        let Ok(Incoming::Call {
            id,
            operation,
            payload,
        }) = incoming(call(
            7,
            "query",
            Term::map([("sql", Term::from("SELECT 1"))]),
        ))
        else {
            panic!("not a call");
        };
        assert_eq!(operation, "query");
        assert_eq!(payload.get("sql").and_then(Term::as_str), Some("SELECT 1"));
        let r = reply(&id, Outcome::fail("not_found", "no such row"));
        assert_eq!(r.get("id"), Some(&Term::Int(7)));
        assert_eq!(
            r.get("fail")
                .and_then(|f| f.get("port"))
                .and_then(Term::as_str),
            Some("not_found")
        );
    }

    #[test]
    fn a_refused_message_keeps_its_id_where_it_has_one() {
        let no_operation = Term::map([("type", Term::from("call")), ("id", Term::Int(3))]);
        assert_eq!(
            incoming(no_operation),
            Err((Some(Term::Int(3)), "missing_operation".into()))
        );
        assert_eq!(
            incoming(Term::from("hello")),
            Err((None, "invalid_message".into()))
        );
    }
}
