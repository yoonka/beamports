//! The program as a caller runs it: started with --etf, it says what it
//! is, that it runs, and answers calls on standard input and output.
use beamports_etf::{Term, frame, message};
use std::process::{Command, Stdio};

// A folder of its own under the system's temporary folder.
fn scratch() -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("duckport-test-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn start(dir: &std::path::Path) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_duckport"))
        .args(["--etf", "--database"])
        .arg(dir.join("db.duckdb"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn hello_running_and_health() {
    let dir = scratch();
    let mut program = start(&dir);
    let mut input = program.stdin.take().unwrap();
    let mut output = program.stdout.take().unwrap();
    let hello = frame::read_term(&mut output).unwrap().unwrap();
    assert_eq!(hello.get("type").and_then(Term::as_str), Some("hello"));
    assert_eq!(
        hello.get("program").and_then(Term::as_str),
        Some("duckport")
    );
    assert_eq!(hello.get("protocol"), Some(&Term::Int(2)));
    let state = frame::read_term(&mut output).unwrap().unwrap();
    assert_eq!(state.get("state").and_then(Term::as_str), Some("running"));

    frame::write_term(
        &mut input,
        &message::call(1, "health", Term::map::<&str>([])),
    )
    .unwrap();
    let reply = frame::read_term(&mut output).unwrap().unwrap();
    assert_eq!(reply.get("id"), Some(&Term::Int(1)));
    assert_eq!(
        reply.get("ok").and_then(|ok| ok.get("durable")),
        Some(&Term::Bool(true))
    );

    frame::write_term(
        &mut input,
        &message::call(2, "nosuch", Term::map::<&str>([])),
    )
    .unwrap();
    let reply = frame::read_term(&mut output).unwrap().unwrap();
    assert_eq!(
        reply.get("error").and_then(Term::as_str),
        Some("unknown_operation")
    );

    drop(input);
    assert!(program.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jsonl_is_refused() {
    let status = Command::new(env!("CARGO_BIN_EXE_duckport"))
        .args(["--jsonl", "--database", "unused"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}
