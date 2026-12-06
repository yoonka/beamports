//! The loop of a program that takes one call at a time: it says what it is
//! (`hello`), opens what it serves, says that it runs (life `"running"`),
//! then answers each call in turn until its input ends.
use crate::message::{self, Incoming, Outcome};
use crate::{Error, Term, codec, frame};
use std::io::{self, BufWriter, Read, Write};

/// What a program is, for `hello` and `health`.
pub struct Program {
    pub name: &'static str,
    pub version: &'static str,
    /// Its operations; `health` is everyone's and isn't listed.
    pub operations: &'static [&'static str],
    /// Whether a reply comes only once a change is durable.
    pub durable: bool,
}

/// Why serving ended before the input did.
#[derive(Debug)]
pub enum Stop {
    /// What the program serves didn't open; life `"failed"` was sent.
    Open(String),
    /// A message that can't be read and carries no id to answer, or the
    /// input or output failed.
    Protocol(Error),
}

/// Serves calls read from `reader`, answering on `writer`. `open` makes
/// what the calls work on; `handle` answers each call to one of the
/// program's operations, `health` being answered here.
pub fn serve<S>(
    reader: &mut impl Read,
    writer: &mut impl Write,
    program: &Program,
    open: impl FnOnce() -> Result<S, String>,
    mut handle: impl FnMut(&mut S, &str, &Term) -> Outcome,
) -> Result<(), Stop> {
    let send = |writer: &mut dyn Write, term: &Term| -> Result<(), Stop> {
        let mut w = writer;
        frame::write_term(&mut w, term).map_err(Stop::Protocol)
    };
    send(
        writer,
        &message::hello(program.name, program.version, program.operations, 1),
    )?;
    let mut served = match open() {
        Ok(served) => served,
        Err(reason) => {
            send(writer, &message::state("life", "failed", Some(&reason)))?;
            return Err(Stop::Open(reason));
        }
    };
    send(writer, &message::state("life", "running", None))?;

    while let Some(bytes) = frame::read_packet(reader).map_err(Stop::Protocol)? {
        let term = codec::decode(&bytes).map_err(Stop::Protocol)?;
        let (id, outcome) = match message::incoming(term) {
            Ok(Incoming::Call {
                id,
                operation,
                payload,
            }) => {
                let outcome = if operation == "health" {
                    Outcome::Ok(health(program))
                } else if program.operations.contains(&operation.as_str()) {
                    handle(&mut served, &operation, &payload)
                } else {
                    Outcome::error("unknown_operation")
                };
                (id, outcome)
            }
            // One call at a time: a cancel arrives once its call is answered.
            Ok(Incoming::Cancel { .. }) => continue,
            Err((Some(id), reason)) => (id, Outcome::Error(reason)),
            Err((None, reason)) => return Err(Stop::Protocol(crate::invalid(reason))),
        };
        let reply = match codec::encode(&message::reply(&id, outcome)) {
            Ok(bytes) if bytes.len() <= frame::MAX_MESSAGE => bytes,
            Ok(_) => codec::encode(&message::reply(&id, Outcome::error("packet_limit")))
                .map_err(Stop::Protocol)?,
            Err(e) => codec::encode(&message::reply(&id, Outcome::error(e.to_string())))
                .map_err(Stop::Protocol)?,
        };
        frame::write_packet(writer, &reply).map_err(Stop::Protocol)?;
    }
    Ok(())
}

/// `health`'s answer: the protocol, the program and its operations.
pub fn health(program: &Program) -> Term {
    Term::map([
        ("protocol", Term::from(message::PROTOCOL)),
        ("program", Term::from(program.name)),
        ("version", Term::from(program.version)),
        (
            "operations",
            Term::List(program.operations.iter().map(|o| Term::from(*o)).collect()),
        ),
        ("durable", Term::from(program.durable)),
    ])
}

/// Serves on standard input and output, then exits: status 0 when the
/// input ends, 1 when what it serves didn't open, 2 for a message it
/// can't read (the reason on standard error).
pub fn run<S>(
    program: &Program,
    open: impl FnOnce() -> Result<S, String>,
    handle: impl FnMut(&mut S, &str, &Term) -> Outcome,
) -> ! {
    let mut input = io::stdin().lock();
    let mut output = BufWriter::new(io::stdout().lock());
    let status = match serve(&mut input, &mut output, program, open, handle) {
        Ok(()) => 0,
        Err(Stop::Open(reason)) => {
            eprintln!("{}: {reason}", program.name);
            1
        }
        Err(Stop::Protocol(e)) => {
            eprintln!("{}: {e}", program.name);
            2
        }
    };
    let _ = output.flush();
    std::process::exit(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ECHO: Program = Program {
        name: "echo",
        version: "2.0.0",
        operations: &["echo"],
        durable: true,
    };

    fn input(terms: &[Term]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for t in terms {
            frame::write_term(&mut bytes, t).unwrap();
        }
        bytes
    }

    fn output(bytes: &[u8]) -> Vec<Term> {
        let mut reader = bytes;
        let mut terms = Vec::new();
        while let Some(t) = frame::read_term(&mut reader).unwrap() {
            terms.push(t);
        }
        terms
    }

    fn run_echo(terms: &[Term]) -> (Result<(), Stop>, Vec<Term>) {
        let bytes = input(terms);
        let mut out = Vec::new();
        let result = serve(
            &mut bytes.as_slice(),
            &mut out,
            &ECHO,
            || Ok(0u32),
            |count, _op, payload| {
                *count += 1;
                Outcome::Ok(Term::map([
                    ("payload", payload.clone()),
                    ("count", Term::from(*count)),
                ]))
            },
        );
        (result, output(&out))
    }

    fn kind(t: &Term) -> &str {
        t.get("type").and_then(Term::as_str).unwrap()
    }

    #[test]
    fn hello_running_then_one_reply_a_call() {
        let (result, out) = run_echo(&[
            message::call(1, "echo", Term::map([("x", Term::Int(1))])),
            message::cancel(1),
            message::call(2, "health", Term::map::<&str>([])),
            message::call(3, "nosuch", Term::map::<&str>([])),
        ]);
        assert!(result.is_ok());
        assert_eq!(
            out.iter().map(kind).collect::<Vec<_>>(),
            ["hello", "state", "reply", "reply", "reply"]
        );
        assert_eq!(out[0].get("protocol"), Some(&Term::Int(2)));
        assert_eq!(out[1].get("state").and_then(Term::as_str), Some("running"));
        let ok = out[2].get("ok").unwrap();
        assert_eq!(
            ok.get("payload").and_then(|p| p.get("x")),
            Some(&Term::Int(1))
        );
        assert_eq!(out[3].get("ok"), Some(&health(&ECHO)));
        assert_eq!(
            out[4].get("error").and_then(Term::as_str),
            Some("unknown_operation")
        );
    }

    #[test]
    fn a_message_with_an_id_is_answered_one_without_stops() {
        let bad = Term::map([("type", Term::from("call")), ("id", Term::Int(9))]);
        let (result, out) = run_echo(&[bad, Term::from("garbage")]);
        assert_eq!(
            out[2].get("error").and_then(Term::as_str),
            Some("missing_operation")
        );
        assert!(matches!(result, Err(Stop::Protocol(_))));
    }

    #[test]
    fn a_store_that_does_not_open_says_failed() {
        let mut out = Vec::new();
        let result = serve(
            &mut [].as_slice(),
            &mut out,
            &ECHO,
            || Err::<(), _>("locked".to_string()),
            |_, _, _| Outcome::Ok(Term::Nil),
        );
        assert!(matches!(result, Err(Stop::Open(_))));
        let out = output(&out);
        assert_eq!(out[1].get("state").and_then(Term::as_str), Some("failed"));
        assert_eq!(out[1].get("reason").and_then(Term::as_str), Some("locked"));
    }

    #[test]
    fn a_reply_too_large_is_an_error_reply() {
        let bytes = input(&[message::call(1, "echo", Term::map::<&str>([]))]);
        let mut out = Vec::new();
        serve(
            &mut bytes.as_slice(),
            &mut out,
            &ECHO,
            || Ok(()),
            |_, _, _| Outcome::Ok(Term::Binary(vec![0; frame::MAX_MESSAGE])),
        )
        .unwrap();
        let out = output(&out);
        assert_eq!(
            out[2].get("error").and_then(Term::as_str),
            Some("packet_limit")
        );
    }
}
