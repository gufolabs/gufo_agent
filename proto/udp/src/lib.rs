// ---------------------------------------------------------------------
// UDP utilities
// ---------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use bytes::BytesMut;
use common::{AgentError, AgentResult};
use frame::{FrameReader, FrameWriter};
use socket2::{Domain, SockAddr, Socket, Type};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs as _};
use std::os::fd::OwnedFd;
use tokio::net::UdpSocket;

/// Create a bound non-blocking std UDP datagram socket, optionally
/// overriding the `SO_RCVBUF` and `SO_SNDBUF` socket options (in bytes, as
/// passed to the kernel; note that Linux doubles the requested value). The
/// socket domain is matched to the first resolved address, mirroring the
/// previous `UdpSocket::bind` behavior
pub fn new_udp_socket(
    addr: &str,
    rcvbuf: Option<usize>,
    sndbuf: Option<usize>,
) -> std::io::Result<std::net::UdpSocket> {
    let first = addr.to_socket_addrs()?.next().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "no address resolved")
    })?;
    let domain = match first.ip() {
        IpAddr::V4(_) => Domain::IPV4,
        IpAddr::V6(_) => Domain::IPV6,
    };
    let socket = Socket::new(domain, Type::DGRAM, None)?;
    if let Some(size) = rcvbuf {
        socket.set_recv_buffer_size(size)?;
    }
    if let Some(size) = sndbuf {
        socket.set_send_buffer_size(size)?;
    }
    socket.bind(&SockAddr::from(first))?;
    // tokio requires a non-blocking fd, and socket2 creates blocking sockets
    socket.set_nonblocking(true)?;
    // Consume the socket2 handle as an owned fd and wrap it in a std socket
    let fd: OwnedFd = socket.into();
    Ok(std::net::UdpSocket::from(fd))
}

/// Bind a tokio UDP datagram socket with the given buffer options. Must be
/// called from within a tokio runtime (see `UdpSocket::from_std`)
pub fn bind_udp_socket(
    addr: &str,
    rcvbuf: Option<usize>,
    sndbuf: Option<usize>,
) -> std::io::Result<UdpSocket> {
    UdpSocket::from_std(new_udp_socket(addr, rcvbuf, sndbuf)?)
}

#[derive(Debug)]
pub struct UdpConnection {
    socket: UdpSocket,
    buffer: BytesMut,
    // A plain Vec keeps the whole capacity available after each `clear()`:
    // unlike `BytesMut`, it has no consumed-start cursor, so the receive
    // window never shrinks and datagrams are never truncated by the kernel
    in_buffer: Vec<u8>,
}

const UDP_BUFF_CAPACITY: usize = 16384;

impl UdpConnection {
    pub async fn bind(addr: &str) -> std::io::Result<UdpConnection> {
        Self::bind_with_buffers(addr, None, None).await
    }
    pub async fn bind_with_buffers(
        addr: &str,
        rcvbuf: Option<usize>,
        sndbuf: Option<usize>,
    ) -> std::io::Result<UdpConnection> {
        let socket = bind_udp_socket(addr, rcvbuf, sndbuf)?;
        Ok(UdpConnection {
            socket,
            buffer: BytesMut::with_capacity(UDP_BUFF_CAPACITY),
            in_buffer: vec![0u8; UDP_BUFF_CAPACITY],
        })
    }
    pub fn local_port(&self) -> Result<u16, AgentError> {
        Ok(self.socket.local_addr()?.port())
    }
    pub fn set_ttl(&self, ttl: u32) -> Result<(), AgentError> {
        self.socket.set_ttl(ttl)?;
        Ok(())
    }
    // Connect socket to first packet's sender
    pub async fn connect_to_sender(&mut self) -> AgentResult<SocketAddr> {
        let addr = self
            .socket
            .peek_sender()
            .await
            .map_err(|e| AgentError::NetworkError(e.to_string()))?;
        self.socket
            .connect(addr)
            .await
            .map_err(|e| AgentError::NetworkError(e.to_string()))?;
        Ok(addr)
    }
    pub async fn recv<T: FrameReader>(&mut self) -> AgentResult<T> {
        self.in_buffer.clear();
        loop {
            self.socket.readable().await?;
            match self.socket.try_recv_buf(&mut self.in_buffer) {
                Ok(len) => return T::parse(&self.in_buffer[..len]),
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    continue;
                }
                Err(e) => {
                    return Err(AgentError::NetworkError(e.to_string()));
                }
            }
        }
    }
    /// Attempt a non-blocking receive and parse of a single frame.
    /// `Err` with the `WouldBlock` kind means no datagram is available yet;
    /// any other `Err` is a network or parse error.
    pub fn try_recv<T: FrameReader>(&mut self) -> std::io::Result<T> {
        self.in_buffer.clear();
        let len = self.socket.try_recv_buf(&mut self.in_buffer)?;
        T::parse(&self.in_buffer[..len])
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
    }
    pub async fn recv_from<T: FrameReader>(&mut self) -> Result<(T, SocketAddr), AgentError> {
        self.in_buffer.clear();
        loop {
            self.socket.readable().await?;
            match self.socket.try_recv_buf_from(&mut self.in_buffer) {
                Ok((len, addr)) => {
                    let r = T::parse(&self.in_buffer[..len])?;
                    return Ok((r, addr));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    continue;
                }
                Err(e) => {
                    return Err(AgentError::NetworkError(e.to_string()));
                }
            }
        }
    }
    pub async fn send_to<T: FrameWriter>(
        &mut self,
        frame: &T,
        addr: SocketAddr,
    ) -> Result<usize, AgentError> {
        self.buffer.clear();
        frame.write_bytes(&mut self.buffer)?;
        Ok(self.socket.send_to(&self.buffer, addr).await?)
    }
    // Send to the previously connected socket
    pub async fn send<T: FrameWriter>(&mut self, frame: &T) -> AgentResult<usize> {
        self.buffer.clear();
        frame.write_bytes(&mut self.buffer)?;
        Ok(self.socket.send(&self.buffer).await?)
    }
    // Send a pre-built wire-format buffer to the previously connected socket
    pub async fn send_slice(&self, buf: &[u8]) -> AgentResult<usize> {
        Ok(self.socket.send(buf).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::new_udp_socket;

    #[test]
    fn test_new_udp_socket_default_buffers() {
        let socket = new_udp_socket("127.0.0.1:0", None, None).unwrap();
        assert!(socket.local_addr().is_ok());
    }

    #[test]
    fn test_new_udp_socket_with_buffers() {
        // std has no getter for SO_RCVBUF/SO_SNDBUF, so only assert that
        // binding with explicit buffer sizes succeeds
        let socket = new_udp_socket("127.0.0.1:0", Some(1 << 20), Some(1 << 20)).unwrap();
        assert!(socket.local_addr().is_ok());
    }
}
