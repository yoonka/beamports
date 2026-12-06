//! The beamports protocol: what duckport, oxiport and tantiport speak on
//! standard input and output, and what the `beamports` tool and the Elixir
//! client `etf_port` speak to them.
//!
//! - [`term`]: the terms that travel, a bounded subset of Erlang's external
//!   term format (integers of any size, floats, binaries, lists, maps with
//!   binary keys, `true`, `false` and `nil`).
//! - [`codec`]: those terms to bytes and back (version 131, never
//!   compressed, at most 64 levels deep).
//! - [`frame`]: one term per message, after a 4-byte big-endian length
//!   (Erlang's `{packet, 4}`), at most 16 MiB.
//! - [`message`]: the messages (`hello`, `state`, `call`, `reply`,
//!   `cancel`).
//! - [`serve`]: the loop of a program that takes one call at a time.
//! - [`payload`]: a call's fields, a missing or mistyped one refused.
//! - [`json`]: terms to JSON and back, for people and for storage.

pub mod codec;
pub mod frame;
pub mod json;
pub mod message;
pub mod payload;
pub mod serve;
pub mod term;

mod base64;

pub use codec::{decode, encode};
pub use term::{BigInt, Term};

use std::fmt;

/// Why a term, a message or a frame was refused.
#[derive(Debug)]
pub enum Error {
    /// Reading or writing failed.
    Io(std::io::Error),
    /// The bytes aren't a term of the subset, or the term isn't a message.
    Invalid(String),
    /// A message, or a term in it, is larger than the protocol allows.
    Limit(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Invalid(reason) => write!(f, "invalid term: {reason}"),
            Error::Limit(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub(crate) fn invalid(reason: impl Into<String>) -> Error {
    Error::Invalid(reason.into())
}
