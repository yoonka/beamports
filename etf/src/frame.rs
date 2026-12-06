//! One term per message, after its length in 4 bytes, big-endian: Erlang's
//! `{packet, 4}`.
use crate::{Error, Term, codec};
use std::io::{ErrorKind, Read, Write};

/// The largest message, in bytes, either way.
pub const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// The next message's bytes; `None` at the end of the input, between
/// messages.
pub fn read_packet(reader: &mut impl Read) -> Result<Option<Vec<u8>>, Error> {
    let mut header = [0u8; 4];
    let mut filled = 0;
    while filled < 4 {
        match reader.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(crate::invalid("the input ended inside a length")),
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    let n = u32::from_be_bytes(header) as usize;
    if n > MAX_MESSAGE {
        return Err(Error::Limit("packet_limit"));
    }
    let mut bytes = vec![0; n];
    reader.read_exact(&mut bytes).map_err(|e| {
        if e.kind() == ErrorKind::UnexpectedEof {
            crate::invalid("the input ended inside a message")
        } else {
            e.into()
        }
    })?;
    Ok(Some(bytes))
}

/// Writes one message's bytes and flushes.
pub fn write_packet(writer: &mut impl Write, bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() > MAX_MESSAGE {
        return Err(Error::Limit("packet_limit"));
    }
    writer.write_all(&(bytes.len() as u32).to_be_bytes())?;
    writer.write_all(bytes)?;
    writer.flush()?;
    Ok(())
}

/// The next message's term; `None` at the end of the input.
pub fn read_term(reader: &mut impl Read) -> Result<Option<Term>, Error> {
    match read_packet(reader)? {
        Some(bytes) => codec::decode(&bytes).map(Some),
        None => Ok(None),
    }
}

/// Writes one term as a message.
pub fn write_term(writer: &mut impl Write, term: &Term) -> Result<(), Error> {
    write_packet(writer, &codec::encode(term)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_follow_each_other() {
        let mut buffer = Vec::new();
        write_term(&mut buffer, &Term::from("one")).unwrap();
        write_term(&mut buffer, &Term::Int(2)).unwrap();
        let mut reader = buffer.as_slice();
        assert_eq!(read_term(&mut reader).unwrap(), Some(Term::from("one")));
        assert_eq!(read_term(&mut reader).unwrap(), Some(Term::Int(2)));
        assert_eq!(read_term(&mut reader).unwrap(), None);
    }

    #[test]
    fn refuses_a_message_too_long_or_cut_short() {
        let too_long = ((MAX_MESSAGE + 1) as u32).to_be_bytes();
        assert!(matches!(
            read_packet(&mut too_long.as_slice()),
            Err(Error::Limit(_))
        ));
        assert!(read_packet(&mut [0u8, 0, 0, 5, 131].as_slice()).is_err());
        assert!(read_packet(&mut [0u8, 0].as_slice()).is_err());
    }
}
