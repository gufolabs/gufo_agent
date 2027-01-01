// ---------------------------------------------------------------------
// TWAMP Accept-Session
// ---------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use crate::MBZ;
use bytes::{Buf, BufMut, BytesMut};
use common::AgentError;
use frame::{FrameReader, FrameWriter};

/// ## Accept-Session structure
/// RFC-4656: 3.5
/// ```text
/// 0                   1                   2                   3
///  0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |    Accept     |  MBZ          |            Port               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-|
/// |                                                               |
/// |                        SID (16 octets)                        |
/// |                                                               |
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                                                               |
/// |                        MBZ (12 octets)                        |
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                                                               |
/// |                       HMAC (16 octets)                        |
/// |                                                               |
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// ```
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct AcceptSession {
    pub accept: u8,
    pub port: u16,
}

impl FrameReader for AcceptSession {
    fn min_size() -> usize {
        48
    }
    fn parse(s: &[u8]) -> Result<AcceptSession, AgentError> {
        // A local cursor over the slice, so the `Buf` read
        // methods below can advance without touching the caller's data
        let mut s = s;
        // Guard against a truncated control frame: the fixed-width fields
        // below are read unconditionally, so a buffer shorter than the
        // frame would panic the task via `Buf::get_*` instead of surfacing
        // as a parse error
        if s.len() < AcceptSession::min_size() {
            return Err(AgentError::FrameError("truncated frame".into()));
        }
        // Accept, 1 octet
        let accept = s.get_u8();
        // MBZ, 1 octet
        s.advance(1);
        // Port, 2 octets
        let port = s.get_u16();
        // SID, 16 octets
        // MBZ, 12 octets
        // HMAC, 16 octets
        // 44 total
        s.advance(44);
        Ok(AcceptSession { accept, port })
    }
}

impl FrameWriter for AcceptSession {
    /// Get size of serialized frame
    fn size(&self) -> usize {
        48
    }
    /// Serialize frame to buffer
    fn write_bytes(&self, s: &mut BytesMut) -> Result<(), AgentError> {
        // Accept, 1 octet
        s.put_u8(self.accept);
        // MBZ, 1 octet
        s.put_u8(0);
        // Port, 2 octets
        s.put_u16(self.port);
        // SID, 16 octets
        // MBZ, 12 octets
        // HMAC, 16 octets
        // 44 total
        s.put(&MBZ[..44]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::AcceptSession;
    use bytes::BytesMut;
    use frame::{FrameReader, FrameWriter};

    static ACCEPT_SESSION: &[u8] = &[
        0x00, // Accept
        0x00, // MBZ
        0xbb, 0x80, // Port
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, // SID, 16 octet
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, // MBZ, 12 octets
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, // HMAC, 16 octets
    ];

    fn get_accept_session() -> AcceptSession {
        AcceptSession {
            accept: 0,
            port: 48000,
        }
    }

    #[test]
    fn test_accept_session_min_size() {
        assert_eq!(AcceptSession::min_size(), 48);
    }

    #[test]
    fn test_accept_session_parse() {
        let data = Vec::from(ACCEPT_SESSION);
        let expected = get_accept_session();
        let res = AcceptSession::parse(&data[..]);
        assert!(res.is_ok());
        assert_eq!(res.unwrap(), expected);
    }

    #[test]
    fn test_accept_session_size() {
        let sg = get_accept_session();
        assert_eq!(sg.size(), 48)
    }

    #[test]
    fn test_accept_session_write_bytes() {
        let msg = get_accept_session();
        let mut buf = BytesMut::with_capacity(msg.size());
        let res = msg.write_bytes(&mut buf);
        assert!(res.is_ok());
        assert_eq!(buf.split(), BytesMut::from(ACCEPT_SESSION));
    }

    #[test]
    fn test_accept_session_parse_truncated() {
        // A buffer shorter than the fixed-width header must surface as a
        // parse error, not panic the task via `Buf::get_*`
        for len in 0..AcceptSession::min_size() {
            assert!(AcceptSession::parse(&ACCEPT_SESSION[..len]).is_err());
        }
    }
}
