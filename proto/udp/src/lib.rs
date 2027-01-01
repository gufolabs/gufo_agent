// ---------------------------------------------------------------------
// UDP utilities
// ---------------------------------------------------------------------
// Copyright (C) 2021-2026, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------

use bytes::BytesMut;
use common::{AgentError, AgentResult};
use frame::{FrameReader, FrameWriter};
use std::net::SocketAddr;
use tokio::net::{ToSocketAddrs, UdpSocket};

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
    pub async fn bind<A: ToSocketAddrs>(addr: A) -> std::io::Result<UdpConnection> {
        let socket = UdpSocket::bind(addr).await?;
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
