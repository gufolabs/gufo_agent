// ---------------------------------------------------------------------
// TWAMP Test-Response structure
// ---------------------------------------------------------------------
// Copyright (C) 2021-2026, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use super::NtpTimeStamp;
use bytes::{Buf, BufMut, BytesMut};
use common::AgentError;
use frame::{FrameReader, FrameWriter};

/// ## Test-Response structure
/// RFC-5357: 4.2.1
/// NB: Unauthorized mode only
/// ```text
/// 0                   1                   2                   3
/// 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                        Sequence Number                        |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                          Timestamp                            |
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |         Error Estimate        |           MBZ                 |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                          Receive Timestamp                    |
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                        Sender Sequence Number                 |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                      Sender Timestamp                         |
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |      Sender Error Estimate    |           MBZ                 |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |  Sender TTL   |                                               |
/// +-+-+-+-+-+-+-+-+                                               +
/// |                                                               |
/// .                                                               .
/// .                         Packet Padding                        .
/// .                                                               .
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// ```
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct TestResponse {
    pub seq: u32,
    pub timestamp: NtpTimeStamp,
    pub err_estimate: u16,
    pub recv_timestamp: NtpTimeStamp,
    pub sender_seq: u32,
    pub sender_timestamp: NtpTimeStamp,
    pub sender_err_estimate: u16,
    pub sender_ttl: u8,
    // Padding to size, excluding IP + UDP
    pub pad_to: usize,
}

impl FrameReader for TestResponse {
    fn min_size() -> usize {
        41
    }
    fn parse(s: &[u8]) -> Result<TestResponse, AgentError> {
        // A local cursor over the slice, so the `Buf` read
        // methods below can advance without touching the caller's data
        let mut s = s;
        let pad_to = s.len();
        // Guard against a truncated datagram: the fixed-width fields below are
        // read unconditionally, so a buffer shorter than the frame panics the
        // task via `Buf::get_*` instead of surfacing as a parse error
        if pad_to < TestResponse::min_size() {
            return Err(AgentError::FrameError("truncated frame".into()));
        }
        // Sequence number, 4 octets
        let seq = s.get_u32();
        // Timestamp, 8 octets
        let ts = NtpTimeStamp::from(s.get_u64());
        // Err estimate, 2 octets
        let err_estimate = s.get_u16();
        // MBZ, 2 octets
        s.advance(2);
        // Receive timestamp, 8 octets
        let recv_ts = NtpTimeStamp::from(s.get_u64());
        // Sender sequence number, 4 octets
        let sender_seq = s.get_u32();
        // Sender timestamp
        let sender_ts = NtpTimeStamp::from(s.get_u64());
        // Sender err estimate, 2 octets
        let sender_err_estimate = s.get_u16();
        // MBZ, 2 octets
        s.advance(2);
        // Sender TTL, 1 octet
        let sender_ttl = s.get_u8();
        // Skip padding
        if 41 < pad_to {
            s.advance(pad_to - 41)
        }
        Ok(TestResponse {
            seq,
            timestamp: ts,
            err_estimate,
            recv_timestamp: recv_ts,
            sender_seq,
            sender_timestamp: sender_ts,
            sender_err_estimate,
            sender_ttl,
            pad_to,
        })
    }
}

impl FrameWriter for TestResponse {
    /// Get size of serialized frame
    fn size(&self) -> usize {
        self.pad_to
    }
    /// Serialize frame to buffer
    fn write_bytes(&self, s: &mut BytesMut) -> Result<(), AgentError> {
        // Sequence number, 4 octets
        s.put_u32(self.seq);
        // Timestamp, 8 octets
        let ts: NtpTimeStamp = self.timestamp;
        s.put_u64(ts.into());
        // Err estimate, 2 octets
        s.put_u16(self.err_estimate);
        // MBZ, 2 octets
        s.put_u16(0);
        // Receive timestamp, 8 octets
        s.put_u64(self.recv_timestamp.into());
        // Sender sequence number, 4 octets
        s.put_u32(self.sender_seq);
        // Sender timestamp
        s.put_u64(self.sender_timestamp.into());
        // Sender err estimate, 2 octets
        s.put_u16(self.sender_err_estimate);
        // MBZ, 2 octets
        s.put_u16(0);
        // Sender TTL, 1 octet
        s.put_u8(self.sender_ttl);
        // Add padding
        const MIN_LEN: usize = 41;
        if self.pad_to > MIN_LEN {
            s.resize(self.pad_to, 0);
        }
        Ok(())
    }
}

impl TestResponse {
    /// Build a zero-padded wire-format template of `pad_to` size, once.
    ///
    /// The template is produced via the standard `FrameWriter`, so the wire
    /// format cannot drift. On hot paths the mutable header fields are then
    /// patched in place with `TestResponse::patch`, avoiding any per-packet
    /// serialization and padding re-zeroing.
    pub fn template(pad_to: usize) -> Vec<u8> {
        let mut buf = BytesMut::new();
        TestResponse {
            seq: 0,
            timestamp: NtpTimeStamp::from(0),
            err_estimate: 0,
            recv_timestamp: NtpTimeStamp::from(0),
            sender_seq: 0,
            sender_timestamp: NtpTimeStamp::from(0),
            sender_err_estimate: 0,
            sender_ttl: 0,
            pad_to,
        }
        .write_bytes(&mut buf)
        .expect("template buffer build");
        buf.to_vec()
    }
    /// Patch mutable header fields into a template produced by `TestResponse::template`
    #[inline]
    pub fn patch(
        buf: &mut [u8],
        seq: u32,
        ts: NtpTimeStamp,
        err_estimate: u16,
        recv_ts: NtpTimeStamp,
        sender_seq: u32,
        sender_ts: NtpTimeStamp,
        sender_err_estimate: u16,
        sender_ttl: u8,
    ) {
        buf[0..4].copy_from_slice(&seq.to_be_bytes());
        buf[4..12].copy_from_slice(&(u64::from(ts)).to_be_bytes());
        buf[12..14].copy_from_slice(&err_estimate.to_be_bytes());
        buf[16..24].copy_from_slice(&(u64::from(recv_ts)).to_be_bytes());
        buf[24..28].copy_from_slice(&sender_seq.to_be_bytes());
        buf[28..36].copy_from_slice(&(u64::from(sender_ts)).to_be_bytes());
        buf[36..38].copy_from_slice(&sender_err_estimate.to_be_bytes());
        buf[40] = sender_ttl;
    }
}

#[cfg(test)]
mod tests {
    use super::TestResponse;
    use bytes::{Buf, BytesMut};
    use common::AgentError;
    use frame::{FrameReader, FrameWriter};

    static TEST_RESPONSE: &[u8] = &[
        0x00, 0x00, 0x04, 0x00, // Sequence, 4 octets
        0xe3, 0xd0, 0xd0, 0x22, 0x00, 0x00, 0x00, 0x00, // Timestamp, 8 octets
        0x00, 0x0f, // Err estimate, 2 octets
        0x00, 0x00, // MBZ, 2 octets
        0xe3, 0xd0, 0xd0, 0x21, 0x00, 0x00, 0x00, 0x00, // Receive timestamp, 8 octets
        0x00, 0x00, 0x04, 0x01, // Sender Sequence, 4 octets
        0xe3, 0xd0, 0xd0, 0x20, 0x00, 0x00, 0x00, 0x00, // Sender Timestamp, 8 octets
        0x00, 0x0e, // Sender Err estimate, 2 octets
        0x00, 0x00, // MBZ, 2 octets
        0xfa, // Sender TTL
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // Padding, 9 octets
    ];

    fn get_test_response() -> TestResponse {
        TestResponse {
            seq: 1024,
            timestamp: 0xe3d0d02200000000u64.into(),
            err_estimate: 15,
            recv_timestamp: 0xe3d0d02100000000u64.into(),
            sender_seq: 1025,
            sender_timestamp: 0xe3d0d02000000000u64.into(),
            sender_err_estimate: 14,
            sender_ttl: 250,
            pad_to: 50,
        }
    }

    #[test]
    fn test_test_response_min_size() {
        assert_eq!(TestResponse::min_size(), 41);
    }

    #[test]
    fn test_test_response_parse() {
        let data = Vec::from(TEST_RESPONSE);
        let expected = get_test_response();
        let res = TestResponse::parse(&data[..]);
        assert!(res.is_ok());
        assert_eq!(res.unwrap(), expected);
    }

    #[test]
    fn test_test_response_parse_truncated() {
        // A datagram shorter than the fixed-width header must surface as a
        // parse error, not panic the task via `Buf::get_*`
        for len in 0..TestResponse::min_size() {
            let data = Vec::from(&TEST_RESPONSE[..len]);
            assert!(matches!(
                TestResponse::parse(&data[..]),
                Err(AgentError::FrameError(_))
            ));
        }
    }

    #[test]
    fn test_test_response_size() {
        let sg = get_test_response();
        assert_eq!(sg.size(), 50)
    }

    #[test]
    fn test_test_response_write_bytes() {
        let msg = get_test_response();
        let mut buf = BytesMut::with_capacity(msg.size());
        let res = msg.write_bytes(&mut buf);
        assert!(res.is_ok());
        assert_eq!(buf.split(), BytesMut::from(TEST_RESPONSE));
    }

    #[test]
    fn test_test_response_template_patch() {
        let expected = get_test_response();
        let mut tpl = TestResponse::template(expected.pad_to);
        assert_eq!(tpl.len(), expected.pad_to);
        TestResponse::patch(
            &mut tpl,
            expected.seq,
            expected.timestamp,
            expected.err_estimate,
            expected.recv_timestamp,
            expected.sender_seq,
            expected.sender_timestamp,
            expected.sender_err_estimate,
            expected.sender_ttl,
        );
        assert_eq!(tpl, TEST_RESPONSE);
    }

    #[test]
    fn test_test_response_template_is_zeroed() {
        // The wire-format template is a zero-filled buffer of pad_to bytes
        for pad_to in [41, 50, 64, 1500] {
            assert_eq!(TestResponse::template(pad_to), vec![0u8; pad_to]);
        }
    }

    #[test]
    fn test_test_response_patch_zeroed_equals_write() {
        // The hot-path invariant: patching a zero-filled buffer (the way the
        // template is seeded and grown) must equal the FrameWriter output
        let msg = get_test_response();
        let mut zeroed = vec![0u8; msg.pad_to];
        TestResponse::patch(
            &mut zeroed,
            msg.seq,
            msg.timestamp,
            msg.err_estimate,
            msg.recv_timestamp,
            msg.sender_seq,
            msg.sender_timestamp,
            msg.sender_err_estimate,
            msg.sender_ttl,
        );
        let mut buf = BytesMut::new();
        assert!(msg.write_bytes(&mut buf).is_ok());
        assert_eq!(zeroed, buf);
    }
}
