//! `beamports jsonl` driving the example program `echo`.
use beamports_etf::{Term, json};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

// The example program, where cargo says it built it: where a build puts
// its examples differs between cargo's versions.
fn echo() -> &'static std::path::Path {
    static ECHO: OnceLock<std::path::PathBuf> = OnceLock::new();
    ECHO.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let out = Command::new(cargo)
            .args([
                "build",
                "--locked",
                "--example",
                "echo",
                "--message-format=json",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stderr(Stdio::inherit())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "cargo couldn't build the example echo"
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| json::from_json(line).ok())
            .find(|m| {
                m.get("reason").and_then(Term::as_str) == Some("compiler-artifact")
                    && m.get("target")
                        .and_then(|t| t.get("name"))
                        .and_then(Term::as_str)
                        == Some("echo")
            })
            .and_then(|m| m.get("executable").and_then(Term::as_str).map(Into::into))
            .expect("cargo named no executable for the example echo")
    })
}

fn run(input: &str) -> (String, String, Option<i32>) {
    let mut tool = Command::new(env!("CARGO_BIN_EXE_beamports"))
        .arg("jsonl")
        .arg("--")
        .arg(echo())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    tool.stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = tool.wait_with_output().unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code(),
    )
}

#[test]
fn json_lines_become_calls_and_messages_lines() {
    let (out, err, status) = run(concat!(
        r#"{"operation":"echo","payload":{"n":123456789012345678901234567890,"f":2.0,"b":{"$base64":"/w=="},"x":null}}"#,
        "\n",
        r#"{"id":7,"operation":"fail"}"#,
        "\n",
        r#"{"operation":"echo"}"#,
        "\n",
    ));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 5, "{out}{err}");
    assert!(lines[0].contains(r#""type":"hello""#));
    assert!(lines[1].contains(r#""state":"running""#));
    assert_eq!(
        lines[2],
        r#"{"id":1,"ok":{"b":{"$base64":"/w=="},"f":2.0,"n":123456789012345678901234567890,"x":null}}"#
    );
    assert_eq!(
        lines[3],
        r#"{"fail":{"details":{"asked":true},"port":"failed"},"id":7}"#
    );
    assert_eq!(lines[4], r#"{"id":8,"ok":{}}"#);
    assert_eq!(status, Some(0));
}

#[test]
fn a_line_that_is_not_a_call_is_reported_and_skipped() {
    let (out, err, status) = run("not json\n{\"payload\":{}}\n{\"operation\":\"echo\"}\n");
    assert!(err.contains("line 1"), "{err}");
    assert!(err.contains("line 2"), "{err}");
    assert!(out.contains(r#"{"id":1,"ok":{}}"#), "{out}");
    assert_eq!(status, Some(1));
}

#[test]
fn usage_without_a_program() {
    let status = Command::new(env!("CARGO_BIN_EXE_beamports"))
        .arg("jsonl")
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}
