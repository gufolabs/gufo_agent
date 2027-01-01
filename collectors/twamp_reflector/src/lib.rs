// --------------------------------------------------------------------
// Gufo Agent: twamp_reflector collector implementation
// --------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// --------------------------------------------------------------------

use async_trait::async_trait;
use bytes::Bytes;
use common::{AgentError, Collectable, Measure, counter};
use connection::Connection;
use frame::FrameReader;
use serde::Deserialize;
use std::convert::TryFrom;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{RwLock, mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};
use twamp::{
    AcceptSession, DEFAULT_COUNT, MODE_UNAUTHENTICATED, NtpTimeAnchor, NtpTimeStamp,
    RequestTwSession, ServerGreeting, ServerStart, SetupResponse, StartAck, StartSessions,
    StopSessions, TestRequest, TestResponse,
};
use udp::UdpConnection;

// Collector config
#[derive(Deserialize)]
pub struct Config {
    #[serde(default = "default_all")]
    pub listen: String,
    #[serde(default = "default_862")]
    pub port: u16,
    #[serde(default)]
    pub rcvbuf: Option<usize>,
    #[serde(default)]
    pub sndbuf: Option<usize>,
}

// Collector structure
pub struct Collector {
    listen: String,
    port: u16,
    rcvbuf: Option<usize>,
    sndbuf: Option<usize>,
    listen_handle: Option<JoinHandle<()>>,
    stats: Arc<RwLock<CollectorStats>>,
}

#[derive(Default)]
struct CollectorStats {
    session_attempts: u64,
    session_started: u64,
    reflected_pkt: u64,
    reflected_octets: u64,
}

// Generated metrics
counter!(
    twamp_session_attempts,
    "Total amount of the attempted sessions"
);
counter!(
    twamp_session_started,
    "Total amount of the started sessions"
);
counter!(twamp_reflected_pkt, "Total amount of the reflected packets");
counter!(
    twamp_reflected_octets,
    "Total amount of the reflected octets"
);

// Instantiate collector from given config
impl TryFrom<Config> for Collector {
    type Error = AgentError;

    fn try_from(value: Config) -> Result<Self, Self::Error> {
        Ok(Self {
            listen: value.listen,
            port: value.port,
            rcvbuf: value.rcvbuf,
            sndbuf: value.sndbuf,
            listen_handle: None,
            stats: Arc::new(RwLock::new(CollectorStats::default())),
        })
    }
}

// Collector implementation
#[async_trait]
impl Collectable for Collector {
    const NAME: &'static str = "twamp_reflector";
    const RANDOM_OFFSET: bool = false; // Listen immediately
    type Config = Config;

    async fn collect(&mut self) -> Result<Vec<Measure>, AgentError> {
        Ok(match self.listen_handle {
            Some(_) => {
                // Collect metrics
                let stats = self.stats.read().await;
                stats.get_stats()
            }
            None => {
                // Start metrics reader
                // Start listener
                self.listen_handle = Some(self.listen().await?);
                vec![] // No metrics yet
            }
        })
    }
}

impl Collector {
    async fn listen(&self) -> Result<JoinHandle<()>, AgentError> {
        // Copy the buffer settings so the spawned tasks don't borrow `self`
        let rcvbuf = self.rcvbuf;
        let sndbuf = self.sndbuf;
        // Metrics channel
        let (tx, mut rx) = mpsc::channel::<SessionStats>(100);
        // Start metrics feeder
        let db = Arc::clone(&self.stats);
        tokio::spawn(async move {
            while let Some(s) = rx.recv().await {
                let mut stats = db.write().await;
                stats.session_attempts += 1;
                if s.reflected_pkt > 0 {
                    stats.session_started += 1;
                    stats.reflected_pkt += s.reflected_pkt;
                    stats.reflected_octets += s.reflected_octets;
                }
            }
        });
        // Start listener
        log::info!("Listening {}:{}", self.listen, self.port);
        let listener = match TcpListener::bind(format!("{}:{}", self.listen, self.port)).await {
            Ok(x) => x,
            Err(e) => return Err(AgentError::InternalError(e.to_string())),
        };
        // Serve connections
        let h = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, addr)) => {
                        let session_tx = tx.clone();
                        // Span client session
                        tokio::spawn(async move {
                            let mut session = ClientSession::new_from(stream, addr, rcvbuf, sndbuf);
                            let stats = session.run().await;
                            if let Err(e) = session_tx.send(stats).await {
                                log::error!("Cannot send stats: {}", e);
                            }
                        });
                    }
                    Err(e) => {
                        log::error!("Failed to accept connection: {}", e);
                    }
                }
            }
        });
        Ok(h)
    }
}

#[derive(Debug)]
struct ClientSession {
    connection: Connection,
    addr: SocketAddr,
    dscp: u8,
    rcvbuf: Option<usize>,
    sndbuf: Option<usize>,
    reflector_port: Option<u16>,
    reflector_handle: Option<JoinHandle<SessionStats>>,
}

#[derive(Clone, Copy, Debug, Default)]
struct SessionStats {
    reflected_pkt: u64,
    reflected_octets: u64,
}

impl ClientSession {
    fn new_from(
        stream: TcpStream,
        addr: SocketAddr,
        rcvbuf: Option<usize>,
        sndbuf: Option<usize>,
    ) -> ClientSession {
        ClientSession {
            connection: Connection::new(stream),
            addr,
            dscp: 0,
            rcvbuf,
            sndbuf,
            reflector_port: None,
            reflector_handle: None,
        }
    }

    async fn run(&mut self) -> SessionStats {
        match self.process().await {
            Ok(stats) => stats,
            Err(e) => {
                log::error!("[{}] Failed to process session: {}", self.addr, e);
                SessionStats::default()
            }
        }
    }

    async fn process(&mut self) -> Result<SessionStats, AgentError> {
        log::info!("[{}] Connected", self.addr);
        // Control messages timeout, 3 seconds by default
        let ctl_timeout = Duration::from_nanos(3_000_000_000);
        self.send_server_greeting().await?;
        self.recv_setup_response(ctl_timeout).await?;
        self.send_server_start().await?;
        self.recv_request_tw_session(ctl_timeout).await?;
        self.start_reflector().await?;
        self.send_accept_session().await?;
        self.recv_start_sessions(ctl_timeout).await?;
        self.send_start_ack().await?;
        self.recv_stop_sessions().await?; // No direct timeout
        let stats = if let Some(h) = self.reflector_handle.take() {
            h.await
                .map_err(|e| AgentError::InternalError(e.to_string()))?
        } else {
            SessionStats::default()
        };
        log::info!("[{}] Session complete", self.addr);
        Ok(stats)
    }
    async fn send_server_greeting(&mut self) -> Result<(), AgentError> {
        log::debug!("[{}] Sending Server-Greeting", self.addr);
        // Send Server-Greeting
        let challenge = rand::random::<[u8; 16]>();
        let salt = rand::random::<[u8; 16]>();
        let sg = ServerGreeting {
            modes: MODE_UNAUTHENTICATED,
            challenge: Bytes::copy_from_slice(&challenge),
            salt: Bytes::copy_from_slice(&salt),
            count: DEFAULT_COUNT,
        };
        self.connection.write_frame(&sg).await?;
        Ok(())
    }
    async fn recv_setup_response(&mut self, t: Duration) -> Result<(), AgentError> {
        log::debug!("Waiting for Setup-Response");
        let sr: SetupResponse = timeout(t, self.connection.read_frame()).await??;
        log::debug!("Received Setup-Response");
        match sr.mode {
            MODE_UNAUTHENTICATED => self.auth_unathenticated().await,
            _ => {
                log::error!("Unsupported mode: {}", sr.mode);
                Err(AgentError::FrameError("unsupported mode".into()))
            }
        }
    }
    async fn auth_unathenticated(&mut self) -> Result<(), AgentError> {
        log::debug!("Starting unauthenticated session");
        Ok(())
    }

    async fn send_server_start(&mut self) -> Result<(), AgentError> {
        log::debug!("Sending Server-Start");
        let server_iv = rand::random::<[u8; 16]>();
        let ss = ServerStart {
            accept: 0,
            server_iv: Bytes::copy_from_slice(&server_iv),
            start_time: NtpTimeStamp::now(),
        };
        self.connection.write_frame(&ss).await?;
        Ok(())
    }
    async fn recv_request_tw_session(&mut self, t: Duration) -> Result<(), AgentError> {
        log::debug!("Waiting for Request-TW-Session");
        let req: RequestTwSession = timeout(t, self.connection.read_frame()).await??;
        log::debug!(
            "Received Request-TW-Session. Client timestamp={:?}, Type-P={}",
            req.start_time,
            req.type_p
        );
        self.dscp = (req.type_p & 0xff) as u8;
        Ok(())
    }
    async fn send_accept_session(&mut self) -> Result<(), AgentError> {
        log::debug!("Sending Accept-Session");
        let msg = AcceptSession {
            accept: 0,
            port: self.get_reflector_port()?,
        };
        self.connection.write_frame(&msg).await?;
        Ok(())
    }
    async fn recv_start_sessions(&mut self, t: Duration) -> Result<(), AgentError> {
        log::debug!("Waiting for Start-Sessions");
        let _: StartSessions = timeout(t, self.connection.read_frame()).await??;
        log::debug!("Start-Sessions received");
        Ok(())
    }
    async fn send_start_ack(&mut self) -> Result<(), AgentError> {
        log::debug!("Sending Start-Ack");
        let msg = StartAck { accept: 0 };
        self.connection.write_frame(&msg).await?;
        Ok(())
    }
    async fn recv_stop_sessions(&mut self) -> Result<(), AgentError> {
        log::debug!("Waiting for Stop-Sessions");
        let _: StopSessions = self.connection.read_frame().await?;
        log::debug!("Received Stop-Sessions");
        Ok(())
    }
    fn get_reflector_port(&self) -> Result<u16, AgentError> {
        match self.reflector_port {
            Some(port) => Ok(port),
            None => Err(AgentError::NetworkError("socket not created".into())),
        }
    }
    async fn start_reflector(&mut self) -> Result<(), AgentError> {
        let (tx, rx) = oneshot::channel();
        let rcvbuf = self.rcvbuf;
        let sndbuf = self.sndbuf;
        self.reflector_handle = Some(tokio::spawn(async move {
            let mut stats = SessionStats::default();
            if let Err(e) = ClientSession::reflect(tx, &mut stats, rcvbuf, sndbuf).await {
                log::error!(" Reflector error: {:?}", e);
            }
            stats
        }));
        match rx.await {
            Ok(x) => self.reflector_port = Some(x),
            Err(e) => {
                log::error!("Reflector error: {}", e);
                return Err(AgentError::NetworkError(e.to_string()));
            }
        }
        Ok(())
    }
    async fn reflect(
        port_channel: oneshot::Sender<u16>,
        stats: &mut SessionStats,
        rcvbuf: Option<usize>,
        sndbuf: Option<usize>,
    ) -> Result<(), AgentError> {
        log::debug!("Creating reflector");
        // Timeout
        let recv_timeout = Duration::from_nanos(3_000_000_000);
        // Reflector socket, honoring the optional SO_RCVBUF/SO_SNDBUF overrides
        let mut socket = UdpConnection::bind_with_buffers("0.0.0.0:0", rcvbuf, sndbuf).await?;
        // Reflector TTL must be set to 255
        socket.set_ttl(255)?;
        // Send back allocated port to session
        if let Err(e) = port_channel.send(socket.local_port()?) {
            log::error!("Cannot send reflector port: {}", e);
            return Err(AgentError::NetworkError(
                "cannot send reflector port".into(),
            ));
        }
        // Peek first packet to adjust receiver address
        let addr = timeout(recv_timeout, socket.connect_to_sender()).await??;
        log::debug!("Reflecting packets from {}", addr);
        //
        let mut seq = 0u32;
        let anchor = NtpTimeAnchor::new();
        // Wire-format template: seeded from the standard FrameWriter output
        // (minimum frame, zero-filled), then grown on demand up to the largest
        // request size; smaller responses use a prefix slice
        let mut tpl = TestResponse::template(TestResponse::min_size());
        loop {
            // Take the non-blocking path first: a request is already
            // buffered, so no timer is allocated; only fall back to a
            // bounded wait when the socket is empty
            let req = match socket.try_recv::<TestRequest>() {
                Ok(r) => r,
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    match timeout(recv_timeout, socket.recv::<TestRequest>()).await {
                        Ok(Ok(r)) => r,
                        // recv_from returns an error
                        // We'd expected truncated frames on high load, so count it as a loss
                        Ok(Err(_)) => continue,
                        // Timed out, break the loop
                        Err(_) => break,
                    }
                }
                // A truncated frame on high load: count it as a loss
                Err(_) => continue,
            };
            // Build response: patch the mutable header fields in the template,
            // the padding stays zeroed. Clamp to the minimum frame size,
            // matching the pre-template behavior for undersized requests
            let ts = anchor.now();
            let size = req.pad_to.max(TestResponse::min_size());
            if size > tpl.len() {
                tpl.resize(size, 0);
            }
            TestResponse::patch(
                &mut tpl[..size],
                seq,
                ts,
                0,
                ts,
                req.seq,
                req.timestamp,
                req.err_estimate,
                255, // @todo: Get real TTL
            );
            //
            stats.reflected_octets +=
                socket.send_slice(&tpl[..size]).await? as u64 + IP_OVERHEAD + UDP_OVERHEAD;
            stats.reflected_pkt += 1;
            seq += 1;
        }
        log::debug!("Stopping reflector");
        Ok(())
    }
}

impl CollectorStats {
    pub fn get_stats(&self) -> Vec<Measure> {
        vec![
            twamp_session_attempts(self.session_attempts),
            twamp_session_started(self.session_started),
            twamp_reflected_pkt(self.reflected_pkt),
            twamp_reflected_octets(self.reflected_octets),
        ]
    }
}

fn default_862() -> u16 {
    862
}

fn default_all() -> String {
    "0.0.0.0".into()
}

const IP_OVERHEAD: u64 = 20;
const UDP_OVERHEAD: u64 = 8;
