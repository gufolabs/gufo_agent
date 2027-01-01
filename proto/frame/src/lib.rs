// ---------------------------------------------------------------------
// FrameReader and FrameWriter traits
// ---------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use bytes::{Bytes, BytesMut};
use common::AgentError;

pub trait FrameReader: Sized {
    /// Minimal size of frame
    fn min_size() -> usize;
    /// Check input buffer has complete frame
    fn is_complete(buffer: &[u8]) -> bool {
        buffer.len() >= Self::min_size()
    }
    /// Read and parse full frame from the beginning of the buffer.
    /// Parsing is a pure read: the buffer is not consumed, and it is
    /// the caller's responsibility to advance or clear it after a
    /// successful parse
    fn parse(s: &[u8]) -> Result<Self, AgentError>;
}

pub trait FrameWriter {
    /// Get size of serialized frame
    fn size(&self) -> usize;
    /// Serialize frame to buffer
    fn write_bytes(&self, s: &mut BytesMut) -> Result<(), AgentError>;
    /// Return new buffer containing serialized frame
    fn as_bytes(&self) -> Result<Bytes, AgentError> {
        let mut buf = BytesMut::with_capacity(self.size());
        self.write_bytes(&mut buf)?;
        Ok(buf.freeze())
    }
}
