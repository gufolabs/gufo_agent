// ---------------------------------------------------------------------
// TWAMP Test-Request structure
// ---------------------------------------------------------------------
// Copyright (C) 2021-2026, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use super::NtpTimeStamp;
use bytes::{Buf, BufMut, BytesMut};
use common::AgentError;
use frame::{FrameReader, FrameWriter};

/// ## Test-Request structure
/// RFC-4656: 4.1.2
/// NB: Unauthorized mode only
/// ```text
///  0                   1                   2                   3
///  0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                        Sequence Number                        |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |                          Timestamp                            |
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// |        Error Estimate         |                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+                               |
/// |                                                               |
/// .                                                               .
/// .                         Packet Padding                        .
/// .                                                               .
/// |                                                               |
/// +-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
/// ```
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct TestRequest {
    pub seq: u32,
    pub timestamp: NtpTimeStamp,
    pub err_estimate: u16,
    // Padding to size, excluding IP + UDP
    pub pad_to: usize,
}

impl FrameReader for TestRequest {
    fn min_size() -> usize {
        14
    }
    fn parse(s: &[u8]) -> Result<TestRequest, AgentError> {
        // A local cursor over the slice, so the `Buf` read
        // methods below can advance without touching the caller's data
        let mut s = s;
        let pad_to = s.len();
        // Guard against a truncated datagram: the fixed-width fields below are
        // read unconditionally, so a buffer shorter than the frame panics the
        // task via `Buf::get_*` instead of surfacing as a parse error
        if pad_to < TestRequest::min_size() {
            return Err(AgentError::FrameError("truncated frame".into()));
        }
        // Sequence number, 4 octets
        let seq = s.get_u32();
        // Timestamp, 8 octets
        let ts = NtpTimeStamp::from(s.get_u64());
        // Err estimate, 2 octets
        let err_estimate = s.get_u16();
        // Skip padding
        if 14 < pad_to {
            s.advance(pad_to - 14)
        }
        Ok(TestRequest {
            seq,
            timestamp: ts,
            err_estimate,
            pad_to,
        })
    }
}

impl FrameWriter for TestRequest {
    /// Get size of serialized frame
    fn size(&self) -> usize {
        self.pad_to
    }
    /// Serialize frame to buffer
    fn write_bytes(&self, s: &mut BytesMut) -> Result<(), AgentError> {
        // Sequence number, 4 octets
        s.put_u32(self.seq);
        // Timestamp, 8 octets
        s.put_u64(self.timestamp.into());
        // Err estimate, 2 octets
        s.put_u16(self.err_estimate);
        // Add padding
        const MIN_LEN: usize = 14;
        if self.pad_to > MIN_LEN {
            s.resize(self.pad_to, 0);
        }
        Ok(())
    }
}

impl TestRequest {
    /// Build a zero-padded wire-format template of `pad_to` size, once.
    ///
    /// The template is produced via the standard `FrameWriter`, so the wire
    /// format cannot drift. On hot paths the mutable header fields are then
    /// patched in place with `TestRequest::patch`, avoiding any per-packet
    /// serialization and padding re-zeroing.
    pub fn template(pad_to: usize) -> Vec<u8> {
        let mut buf = BytesMut::new();
        TestRequest {
            seq: 0,
            timestamp: NtpTimeStamp::from(0),
            err_estimate: 0,
            pad_to,
        }
        .write_bytes(&mut buf)
        .expect("template buffer build");
        buf.to_vec()
    }
    /// Patch mutable header fields into a template produced by `TestRequest::template`
    #[inline]
    pub fn patch(buf: &mut [u8], seq: u32, ts: NtpTimeStamp, err_estimate: u16) {
        buf[0..4].copy_from_slice(&seq.to_be_bytes());
        buf[4..12].copy_from_slice(&(u64::from(ts)).to_be_bytes());
        buf[12..14].copy_from_slice(&err_estimate.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::TestRequest;
    use bytes::{Buf, BytesMut};
    use common::AgentError;
    use frame::{FrameReader, FrameWriter};

    static TEST_REQUEST: &[u8] = &[
        0x00, 0x00, 0x04, 0x00, // Sequence, 4 octets
        0xe3, 0xd0, 0xd0, 0x20, 0x00, 0x00, 0x00, 0x00, // Timestamp, 8 octets
        0x00, 0x0f, // Err estimate, 2 octets
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // Padding, 6 octets, up to 20 octets
    ];

    fn get_test_request() -> TestRequest {
        TestRequest {
            seq: 1024,
            timestamp: 0xe3d0d02000000000u64.into(),
            err_estimate: 15,
            pad_to: 20,
        }
    }

    #[test]
    fn test_test_request_min_size() {
        assert_eq!(TestRequest::min_size(), 14);
    }

    #[test]
    fn test_test_request_parse() {
        let data = Vec::from(TEST_REQUEST);
        let expected = get_test_request();
        let res = TestRequest::parse(&data[..]);
        assert!(res.is_ok());
        assert_eq!(res.unwrap(), expected);
    }

    #[test]
    fn test_test_request_parse_truncated() {
        // A datagram shorter than the fixed-width header must surface as a
        // parse error, not panic the task via `Buf::get_*`
        for len in 0..TestRequest::min_size() {
            let data = Vec::from(&TEST_REQUEST[..len]);
            assert!(matches!(
                TestRequest::parse(&data[..]),
                Err(AgentError::FrameError(_))
            ));
        }
    }

    #[test]
    fn test_test_request_size() {
        let sg = get_test_request();
        assert_eq!(sg.size(), 20);
    }

    #[test]
    fn test_test_request_write_bytes() {
        let msg = get_test_request();
        let mut buf = BytesMut::with_capacity(msg.size());
        let res = msg.write_bytes(&mut buf);
        assert!(res.is_ok());
        assert_eq!(buf.split(), BytesMut::from(TEST_REQUEST));
    }

    #[test]
    fn test_test_request_template_patch() {
        let expected = get_test_request();
        let mut tpl = TestRequest::template(expected.pad_to);
        assert_eq!(tpl.len(), expected.pad_to);
        // Template has zeroed header fields
        TestRequest::patch(
            &mut tpl,
            expected.seq,
            expected.timestamp,
            expected.err_estimate,
        );
        assert_eq!(tpl, TEST_REQUEST);
    }

    #[test]
    fn test_test_request_template_is_zeroed() {
        // The wire-format template is a zero-filled buffer of pad_to bytes
        for pad_to in [14, 20, 64, 1500] {
            assert_eq!(TestRequest::template(pad_to), vec![0u8; pad_to]);
        }
    }

    #[test]
    fn test_test_request_patch_zeroed_equals_write() {
        // The hot-path invariant: patching a zero-filled buffer (the way the
        // template is seeded and grown) must equal the FrameWriter output
        let msg = get_test_request();
        let mut zeroed = vec![0u8; msg.pad_to];
        TestRequest::patch(&mut zeroed, msg.seq, msg.timestamp, msg.err_estimate);
        let mut buf = BytesMut::new();
        assert!(msg.write_bytes(&mut buf).is_ok());
        assert_eq!(zeroed, buf);
    }
}
