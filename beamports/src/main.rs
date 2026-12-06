//! `beamports`: the beamports programs from a shell.
//!
//! `beamports jsonl -- <program> [args]` starts the program, which speaks
//! the beamports protocol (ETF over `{packet, 4}`), and turns JSON lines
//! into calls and its messages into JSON lines:
//!
//! - each input line is a call, `{"operation": "...", "payload": {...}}`,
//!   with an optional integer `"id"` (else the next free number), or a
//!   cancel, `{"cancel": <id>}`;
//! - each reply is written as a line `{"id": ..., "ok": ...}`, `{"id": ...,
//!   "fail": {"port": ..., "details": ...}}` or `{"id": ..., "error": ...}`,
//!   and `hello` and states as lines of their own, with their `"type"`.
//!
//! JSON numbers become integers or floats, strings binaries; a binary that
//! isn't UTF-8 is written `{"$base64": "..."}`, and read so. When the input
//! ends, the program's input is closed; the tool exits once the program
//! has, with its status.
use beamports_etf::{Term, frame, json, message};
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufWriter, Write};
use std::process::{Command, ExitCode, Stdio};
use std::thread;

const USAGE: &str = "usage: beamports jsonl [--] <program> [args...]

Starts <program>, which speaks the beamports protocol, and drives it with
JSON lines: each line read is a call {\"operation\": ..., \"payload\": {...}}
(with an optional \"id\") or {\"cancel\": <id>}; each message the program sends
is written as a line.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("jsonl") => {
            let rest = match args.get(1).map(String::as_str) {
                Some("--") => &args[2..],
                _ => &args[1..],
            };
            match rest.split_first() {
                Some((program, program_args)) => jsonl(program, program_args),
                None => usage(),
            }
        }
        Some("--version" | "-V") => {
            println!("beamports {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("help" | "--help" | "-h") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn jsonl(program: &str, args: &[String]) -> ExitCode {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            eprintln!("beamports: can't start {program}: {e}");
            return ExitCode::from(2);
        }
    };
    let mut to_program = child.stdin.take().expect("piped stdin");
    let mut from_program = child.stdout.take().expect("piped stdout");

    // The program's messages, as lines, as they come.
    let printer = thread::spawn(move || -> Result<(), String> {
        let mut out = BufWriter::new(io::stdout().lock());
        loop {
            match frame::read_term(&mut from_program) {
                Ok(Some(term)) => {
                    let line = json::to_json(&shown(term)).map_err(|e| e.to_string())?;
                    writeln!(out, "{line}")
                        .and_then(|_| out.flush())
                        .map_err(|e| e.to_string())?;
                }
                Ok(None) => return Ok(()),
                Err(e) => return Err(format!("the program's output: {e}")),
            }
        }
    });

    let mut next_id: i64 = 1;
    let mut failed = false;
    for (number, line) in io::stdin().lock().lines().enumerate() {
        let line = match line {
            Ok(line) => line,
            Err(e) => {
                eprintln!("beamports: input: {e}");
                failed = true;
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let message = match request(&line, &mut next_id) {
            Ok(message) => message,
            Err(reason) => {
                eprintln!("beamports: line {}: {reason}", number + 1);
                failed = true;
                continue;
            }
        };
        if let Err(e) = frame::write_term(&mut to_program, &message) {
            eprintln!("beamports: the program's input: {e}");
            failed = true;
            break;
        }
    }
    drop(to_program);

    let printed = printer
        .join()
        .unwrap_or_else(|_| Err("the printer panicked".into()));
    if let Err(reason) = &printed {
        eprintln!("beamports: {reason}");
    }
    let status = child.wait();
    match status {
        Ok(s) if s.success() && printed.is_ok() && !failed => ExitCode::SUCCESS,
        Ok(s) if !s.success() => {
            ExitCode::from(s.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
        }
        Ok(_) => ExitCode::from(1),
        Err(e) => {
            eprintln!("beamports: {e}");
            ExitCode::from(1)
        }
    }
}

// A line read: a call, or a cancel.
fn request(line: &str, next_id: &mut i64) -> Result<Term, String> {
    let term = json::from_json(line).map_err(|e| e.to_string())?;
    if let Some(id) = term.get("cancel") {
        let id = id.as_i64().ok_or("cancel takes a call's id")?;
        return Ok(message::cancel(id));
    }
    let operation = term
        .get("operation")
        .and_then(Term::as_str)
        .ok_or("a call needs \"operation\"")?;
    let payload = match term.get("payload") {
        None | Some(Term::Nil) => Term::map::<&str>([]),
        Some(p @ Term::Map(_)) => p.clone(),
        Some(_) => return Err("\"payload\" must be an object".into()),
    };
    let id = match term.get("id") {
        None | Some(Term::Nil) => *next_id,
        Some(id) => id.as_i64().ok_or("\"id\" must be an integer")?,
    };
    *next_id = (*next_id).max(id.saturating_add(1));
    Ok(message::call(id, operation, payload))
}

// A message as its line: a reply without its type, the rest as they are.
fn shown(term: Term) -> Term {
    match term {
        Term::Map(mut m) if m.get(b"type".as_slice()) == Some(&Term::from("reply")) => {
            m.remove(b"type".as_slice());
            Term::Map(m)
        }
        Term::Map(m) => Term::Map(m),
        other => Term::Map(BTreeMap::from([(b"unexpected".to_vec(), other)])),
    }
}
