//! A program that speaks the beamports protocol and answers `echo` with
//! its payload: what the tool's tests drive.
use beamports_etf::{
    Term,
    message::Outcome,
    serve::{self, Program},
};

const PROGRAM: Program = Program {
    name: "echo",
    version: env!("CARGO_PKG_VERSION"),
    operations: &["echo", "fail"],
    durable: true,
};

fn main() {
    serve::run(
        &PROGRAM,
        || Ok(()),
        |_, operation, payload| match operation {
            "echo" => Outcome::Ok(payload.clone()),
            _ => Outcome::Fail {
                port: "failed".into(),
                details: Term::map([("asked", Term::Bool(true))]),
            },
        },
    )
}
