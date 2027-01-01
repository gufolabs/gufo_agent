// --------------------------------------------------------------------
// Gufo Agent: twamp_sender collector implementation
// --------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// --------------------------------------------------------------------

mod pkt;

use crate::pkt::{PacketModel, TrafficModel};
use async_trait::async_trait;
use bytes::Bytes;
use common::{AgentError, Collectable, Measure, Timing, counter, gauge, gauge_f, gauge_i};
use connection::Connection;
use frame::FrameReader;
use serde::Deserialize;
use std::hint::cold_path;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::{
    net::{TcpStream, UdpSocket},
    time::timeout,
};
use tos::dscp_to_tos;
use twamp::{
    ACCEPT_OK, AcceptSession, IpVn, MODE_REFUSED, MODE_UNAUTHENTICATED, NtpTimeAnchor,
    NtpTimeStamp, PAD_UNAUTHENTICATED, RequestTwSession, ServerGreeting, ServerStart,
    SetupResponse, StartAck, StartSessions, StopSessions, TestRequest, TestResponse,
};

// Collector config
#[derive(Deserialize)]
pub struct Config {
    pub reflector: String,
    #[serde(default = "default_862")]
    pub port: u16,
    #[serde(default = "default_0")]
    pub reflector_port: u16,
    #[serde(default = "default_be")]
    pub dscp: String,
    pub n_packets: u64,
    pub model: String,
    #[serde(default)]
    pub rcvbuf: Option<usize>,
    #[serde(default)]
    pub sndbuf: Option<usize>,
    #[serde(flatten)]
    pub model_config: serde_yaml::Value,
}

// Collector structure
pub struct Collector {
    server: String,
    port: u16,
    reflector_port: u16,
    tos: u8,
    n_packets: u64,
    model: PacketModel,
    rcvbuf: Option<usize>,
    sndbuf: Option<usize>,
}

// Generated metrics
counter!(twamp_tx_packets, "Transmitted packets");
counter!(twamp_rx_packets, "Received packets");
counter!(twamp_tx_bytes, "Transmitted octets");
gauge!(twamp_rx_bytes, "Received octets");
gauge!(twamp_duration_ns, "Session duration in nanoseconds ");
gauge!(twamp_tx_pps, "Transmitted packets-per-second rate");
gauge!(twamp_rx_pps, "Received packet-per-second rate");
gauge!(twamp_tx_bitrate, "Transmitted bitrate");
gauge!(twamp_rx_bitrate, "Received bitrate");
// Inbound
gauge!(twamp_in_min_delay, "Minimum inbound delay in nanoseconds");
gauge!(twamp_in_max_delay, "Maximum inbound delay in nanoseconds");
gauge!(twamp_in_avg_delay, "Average inbound delay in nanoseconds");
gauge!(twamp_in_jitter, "itter of the inbound delay in nanoseconds");
gauge!(twamp_in_loss, "Packet loss in inbound direction");
gauge_f!(twamp_in_mos, "eMOS for local end");
// Outbound
gauge!(twamp_out_min_delay, "Minimum outbound delay in nanoseconds");
gauge!(twamp_out_max_delay, "Maximum outbound delay in nanoseconds");
gauge!(twamp_out_avg_delay, "Average outbound delay in nanoseconds");
gauge!(
    twamp_out_jitter,
    "Jitter of the outbound delay in nanoseconds"
);
gauge!(twamp_out_loss, "Packet loss in outbound direction");
gauge_f!(twamp_out_mos, "eMOS for remote end");
// Round-trip
gauge!(
    twamp_rt_min_delay,
    "Minimum round-trip delay in nanoseconds"
);
gauge!(
    twamp_rt_max_delay,
    "Maximum round-trip delay in nanoseconds"
);
gauge!(
    twamp_rt_avg_delay,
    "Average round-trip delay in nanoseconds"
);
gauge!(
    twamp_rt_jitter,
    "Jitter of the round-trip delay in nanoseconds"
);
gauge!(twamp_rt_loss, "Packet loss in both directions");
// Clock sync (reflector host relative to the sender host)
gauge_i!(
    twamp_clock_offset,
    "Estimated clock offset of the reflector relative to the sender host in nanoseconds (positive: reflector ahead)"
);
gauge!(
    twamp_clock_error,
    "Bound on the clock offset estimation error in nanoseconds (half of the round-trip spread over the session)"
);

// Instantiate collector from given config
impl TryFrom<Config> for Collector {
    type Error = AgentError;

    fn try_from(value: Config) -> Result<Self, Self::Error> {
        let rcvbuf = value.rcvbuf;
        let sndbuf = value.sndbuf;
        Ok(Self {
            server: value.reflector.clone(),
            port: value.port,
            reflector_port: value.reflector_port,
            n_packets: value.n_packets,
            //model: PacketModels::try_from(config.model.clone())?,
            tos: dscp_to_tos(value.dscp.to_lowercase())
                .ok_or_else(|| AgentError::ConfigurationError("invalid dscp".into()))?,
            model: PacketModel::try_from(value)?,
            rcvbuf,
            sndbuf,
        })
    }
}

// Collector implementation
#[async_trait]
impl Collectable for Collector {
    const NAME: &'static str = "twamp_sender";
    type Config = Config;

    async fn collect(&mut self) -> Result<Vec<Measure>, AgentError> {
        // Collect data
        log::debug!("Connecting {}:{}", self.server, self.port);
        let stream = TcpStream::connect(format!("{}:{}", self.server, self.port)).await?;
        TestSession::new(stream, self.model.clone())
            .with_tos(self.tos)
            .with_reflector_addr(self.server.clone())
            .with_req_reflector_port(self.reflector_port)
            .with_n_packets(self.n_packets)
            .with_buffers(self.rcvbuf, self.sndbuf)
            .run()
            .await
    }
}

pub(crate) struct TestSession {
    id: String,
    connection: Connection,
    tos: u8,
    reflector_addr: String,
    reflector_port: u16,
    req_reflector_port: u16,
    n_packets: u64,
    model: PacketModel,
    rcvbuf: Option<usize>,
    sndbuf: Option<usize>,
    socket: Option<Arc<UdpSocket>>,
}

impl TestSession {
    pub fn new(stream: TcpStream, model: PacketModel) -> Self {
        TestSession {
            id: "???".to_string(),
            connection: Connection::new(stream),
            tos: 0,
            reflector_addr: String::new(),
            reflector_port: 0,
            req_reflector_port: 0,
            n_packets: 0,
            model,
            rcvbuf: None,
            sndbuf: None,
            socket: None,
        }
    }
    pub fn with_tos(&mut self, tos: u8) -> &mut Self {
        self.tos = tos;
        self
    }
    pub fn with_reflector_addr(&mut self, addr: String) -> &mut Self {
        self.reflector_addr = addr;
        self
    }
    pub fn with_req_reflector_port(&mut self, port: u16) -> &mut Self {
        self.req_reflector_port = port;
        self
    }
    pub fn with_n_packets(&mut self, n_packets: u64) -> &mut Self {
        self.n_packets = n_packets;
        self
    }
    pub fn with_buffers(&mut self, rcvbuf: Option<usize>, sndbuf: Option<usize>) -> &mut Self {
        self.rcvbuf = rcvbuf;
        self.sndbuf = sndbuf;
        self
    }
    pub fn set_reflector_port(&mut self, port: u16) {
        log::debug!("[{}] Setting reflector port to {}", self.id, port);
        self.reflector_port = port;
    }
    pub async fn run(&mut self) -> Result<Vec<Measure>, AgentError> {
        log::debug!("[{}] Connected", self.id);
        // Control messages timeout, 3 seconds by default
        let ctl_timeout = Duration::from_nanos(3_000_000_000);
        self.recv_server_greeting(ctl_timeout).await?;
        self.send_setup_reponse().await?;
        self.recv_server_start(ctl_timeout).await?;
        self.open_test_socket().await?;
        self.send_request_tw_session().await?;
        self.recv_accept_session(ctl_timeout).await?;
        self.connect_test_socket().await?;
        self.send_start_sessions().await?;
        self.recv_start_ack(ctl_timeout).await?;
        let out = self.run_test().await?;
        self.send_stop_sessions().await?;
        Ok(out)
    }
    async fn recv_server_greeting(&mut self, t: Duration) -> Result<(), AgentError> {
        log::debug!("[{}] Waiting for Server-Greeting", self.id);
        let sg: ServerGreeting = timeout(t, self.connection.read_frame()).await??;
        log::debug!(
            "[{}] Server-Greeting received. Suggested modes: {}",
            self.id,
            sg.modes
        );
        if sg.modes == MODE_REFUSED {
            log::info!("[{}] Server refused connection. Stopping", self.id);
            return Err(AgentError::NetworkError("session refused".into()));
        }
        if sg.modes & MODE_UNAUTHENTICATED == 0 {
            log::info!("[{}] Unsupported mode. Stopping", self.id);
            return Err(AgentError::FrameError("unsupported mode".into()));
        }
        Ok(())
    }
    async fn send_setup_reponse(&mut self) -> Result<(), AgentError> {
        log::debug!("[{}] Sending Setup-Response", self.id);
        let sr = SetupResponse {
            mode: MODE_UNAUTHENTICATED,
            key_id: Bytes::copy_from_slice(DEFAULT_KEY_ID),
            token: Bytes::copy_from_slice(DEFAULT_TOKEN),
            client_iv: Bytes::copy_from_slice(DEFAULT_CLIENT_IV),
        };
        self.connection.write_frame(&sr).await?;
        Ok(())
    }
    async fn recv_server_start(&mut self, t: Duration) -> Result<(), AgentError> {
        log::debug!("[{}] Waiting fot Server-Start", self.id);
        let ss: ServerStart = timeout(t, self.connection.read_frame()).await??;
        log::debug!(
            "[{}] Server-Start received. Server timestamp: {}",
            self.id,
            ss.start_time,
        );
        Ok(())
    }
    async fn open_test_socket(&mut self) -> Result<(), AgentError> {
        log::debug!("[{}] Opening test socket", self.id);
        // Create Socket, honoring the optional SO_RCVBUF/SO_SNDBUF overrides
        let socket = udp::bind_udp_socket("0.0.0.0:0", self.rcvbuf, self.sndbuf)?;
        // Test request TTL must be set to 255
        socket.set_ttl(255)?;
        // @todo: Set IP_TOS. No public tokio/mio API yet :(
        self.socket = Some(Arc::new(socket));
        Ok(())
    }
    async fn connect_test_socket(&mut self) -> Result<(), AgentError> {
        // Parse address
        let addr: SocketAddr = format!("{}:{}", self.reflector_addr, self.reflector_port)
            .parse()
            .map_err(|_| AgentError::ConfigurationError("Address parse error".into()))?;
        // Connect to bind the route
        self.socket
            .as_ref()
            .unwrap()
            .connect(addr)
            .await
            .map_err(|e| AgentError::InternalError(e.to_string()))?;
        Ok(())
    }
    async fn send_request_tw_session(&mut self) -> Result<(), AgentError> {
        log::debug!("[{}] Sending Request-TW-Session", self.id);
        let local_addr = self.connection.local_addr()?;
        let local_port = self.socket.as_ref().unwrap().local_addr()?.port();
        let remote_addr = self.connection.peer_addr()?;
        // Padding length must be not less than difference of sizes
        // between Test-Response and Test-Request packets.
        // So:
        // * 27 for unauthenticated mode
        // * 56 for authenticated
        let padding_length = PAD_UNAUTHENTICATED;
        let srq = RequestTwSession {
            ipvn: IpVn::V4,
            sender_port: local_port,
            receiver_port: self.req_reflector_port,
            sender_address: local_addr.ip(),
            receiver_address: remote_addr.ip(),
            padding_length,
            start_time: NtpTimeStamp::now(),
            timeout: 255, // @todo: Make configurable
            type_p: self.tos as u32,
            octets_reflected: 0,
            reflect_padding: 0,
        };
        self.connection.write_frame(&srq).await?;
        Ok(())
    }
    async fn recv_accept_session(&mut self, t: Duration) -> Result<(), AgentError> {
        log::debug!("[{}] Waiting for Accept-Session", self.id);
        let acc_s: AcceptSession = timeout(t, self.connection.read_frame()).await??;
        log::debug!(
            "[{}] Accept-Session Received. Reflector port: {}",
            self.id,
            acc_s.port
        );
        self.set_reflector_port(acc_s.port);
        Ok(())
    }
    async fn send_start_sessions(&mut self) -> Result<(), AgentError> {
        log::debug!("[{}] Sending Start-Sessions", self.id);
        let req = StartSessions {};
        self.connection.write_frame(&req).await?;
        Ok(())
    }
    async fn recv_start_ack(&mut self, t: Duration) -> Result<(), AgentError> {
        log::debug!("[{}] Waiting for Start-Ack", self.id);
        let resp: StartAck = timeout(t, self.connection.read_frame()).await??;
        if resp.accept != ACCEPT_OK {
            log::error!(
                "[{}] Failed to start session. Accept code: {}",
                self.id,
                resp.accept
            );
            return Err(AgentError::NetworkError("failed to start session".into()));
        }
        log::debug!("[{}] Start-Ack Received. Accept: {}", self.id, resp.accept);
        Ok(())
    }
    async fn send_stop_sessions(&mut self) -> Result<(), AgentError> {
        log::debug!("[{}] Sending Stop-Sessions", self.id);
        let req = StopSessions {
            accept: 0,
            num_sessions: 1,
        };
        self.connection.write_frame(&req).await?;
        Ok(())
    }
    async fn run_test(&mut self) -> Result<Vec<Measure>, AgentError> {
        log::debug!("[{}] Running test", self.id);
        let shared_socket = self.socket.as_ref().unwrap();
        let addr: SocketAddr = format!("{}:{}", self.reflector_addr, self.reflector_port)
            .parse()
            .map_err(|_| AgentError::ConfigurationError("Address parse error".into()))?;
        //
        let udp_overhead: usize = if addr.is_ipv4() { 20 + 8 } else { 40 + 8 };
        // The largest response the reflector can send back: the request is
        // padded to the model's largest frame, the response to at least the
        // minimum frame size
        let max_response_size = self
            .model
            .max_size()
            .saturating_sub(udp_overhead)
            .max(TestResponse::min_size());
        let (recv_result, sender_result) = tokio::join!(
            TestSession::run_test_receiver(
                &self.id,
                shared_socket.clone(),
                self.n_packets,
                udp_overhead,
                max_response_size
            ),
            TestSession::run_test_sender(
                &self.id,
                shared_socket.clone(),
                &self.model,
                self.n_packets,
                udp_overhead
            )
        );
        if let (Ok(r_stats), Ok(s_stats)) = (recv_result, sender_result) {
            Ok(self.process_stats(s_stats, r_stats))
        } else {
            Err(AgentError::InternalError("result is not ready".to_string()))
        }
    }
    async fn run_test_sender(
        id: &str,
        socket: Arc<UdpSocket>,
        model: &PacketModel,
        n_packets: u64,
        udp_overhead: usize,
    ) -> Result<SenderStats, &'static str> {
        match TestSession::test_sender(socket, model, n_packets, udp_overhead).await {
            Ok(r) => Ok(r),
            Err(e) => {
                log::error!("[{}] Sender error: {}", id, e);
                Err("sender error")
            }
        }
    }
    async fn run_test_receiver(
        id: &str,
        socket: Arc<UdpSocket>,
        n_packets: u64,
        udp_overhead: usize,
        max_response_size: usize,
    ) -> Result<ReceiverStats, &'static str> {
        match TestSession::test_receiver(id, socket, n_packets, udp_overhead, max_response_size)
            .await
        {
            Ok(r) => Ok(r),
            Err(e) => {
                log::error!("[{}] Receiver error: {}", id, e);
                Err("receiver error")
            }
        }
    }
    #[optimize(speed)]
    async fn test_sender(
        socket: Arc<UdpSocket>,
        model: &PacketModel,
        n_packets: u64,
        udp_overhead: usize,
    ) -> Result<SenderStats, AgentError> {
        let mut out_octets = 0u64;
        let t0 = Instant::now();
        let anchor = NtpTimeAnchor::new();
        let mut pkt_sent = 0u64;
        let mut seq = 0u64;
        // Absolute send deadline: each interval is added to the previous
        // deadline, so coarse timer-wakeup error does not accumulate as
        // pacing drift (the old err_ns correction only compensated late
        // wakeups and let the residual drift through).
        let mut deadline = tokio::time::Instant::now();
        // Wire-format template: seeded from the standard FrameWriter output
        // (minimum frame, zero-filled), then grown on demand up to the largest
        // packet of the model; smaller packets use a prefix slice
        let mut tpl = TestRequest::template(TestRequest::min_size());
        // Precomputed size/pacing schedule: one dispatch per session instead
        // of one `get_packet` virtual call and `Packet` construction per packet
        let sched = model.schedule();
        loop {
            let raw_size = sched.size(seq);
            // Clamp to the minimum frame size, matching the pre-template
            // behavior for oversized network overhead (e.g. G.729 over IPv6)
            let size = raw_size
                .saturating_sub(udp_overhead)
                .max(TestRequest::min_size());
            if size > tpl.len() {
                tpl.resize(size, 0);
            }
            // Patch the mutable header fields, the padding stays zeroed
            TestRequest::patch(&mut tpl[..size], seq as u32, anchor.now(), 0);
            //
            if let Err(e) = socket.send(&tpl[..size]).await {
                cold_path();
                return Err(AgentError::IoError(e));
            }
            out_octets += size as u64 + udp_overhead as u64;
            pkt_sent += 1;
            //
            seq += 1;
            if seq == n_packets {
                break;
            }
            //
            let next_ns = sched.next_ns();
            if next_ns == 0 {
                continue; // Flood mode
            }
            // Advance the absolute deadline and wait for the next packet time.
            // The deadline is absolute, so coarse timer-wakeup error does not
            // accumulate into pacing drift; sleeping (rather than busy-waiting)
            // keeps the runtime worker free for the rest of the agent.
            deadline += Duration::from_nanos(next_ns);
            tokio::time::sleep_until(deadline).await;
        }
        Ok(SenderStats {
            pkt_sent,
            time_ns: t0.elapsed().as_nanos() as u64,
            out_octets,
        })
    }
    #[optimize(speed)]
    async fn test_receiver(
        id: &str,
        socket: Arc<UdpSocket>,
        n_packets: u64,
        udp_overhead: usize,
        max_response_size: usize,
    ) -> Result<ReceiverStats, AgentError> {
        // Timeout
        let r_timeout = Duration::from_nanos(3_000_000_000);
        // Stats
        let mut pkt_received = 0u64;
        // Roundtrip/Input/Output timings
        let mut rt_timing = Timing::default();
        let mut in_timing = Timing::default();
        let mut out_timing = Timing::default();
        // Roundtrip/Input/Output loss
        let mut in_loss = 0u64;
        let mut out_loss = 0u64;
        // Roundtrip/Input/Output hops
        // let mut rt_min_hops = 0xffu16;
        // let mut rt_max_hops = 0u16;
        // let mut in_min_hops = 0xffu8;
        // let mut in_max_hops = 0u8;
        // let mut out_min_hops = 0xffu8;
        // let mut out_max_hops = 0u8;
        // Octets
        let mut in_octets = 0u64;
        // Clock offset tracking: the best estimate is taken at the minimum
        // observed round-trip (path asymmetry is smallest there). Raw NTP
        // 32.32 fixed-point values; i128, because the 64-bit timestamps do
        // not fit i64 and a broken remote clock must not wrap the math
        let mut min_rt_raw = i128::MAX;
        let mut max_rt_raw = 0i128;
        let mut offset_raw = 0i128;
        //
        // A plain Vec keeps the whole capacity available after each
        // `clear()`: unlike `BytesMut`, it has no consumed-start cursor, so
        // the receive window never shrinks and datagrams are never
        // truncated by the kernel. Sized exactly for the largest response
        // the reflector can send back
        let mut buf: Vec<u8> = Vec::with_capacity(max_response_size);
        let t0 = Instant::now();
        let anchor = NtpTimeAnchor::new();
        'main: for count in 0..n_packets {
            let mut ts: NtpTimeStamp;
            let n: u64;
            // Read the response: take the non-blocking path first (a
            // datagram is already buffered, no timer is allocated) and fall
            // back to a bounded wait only when the socket is empty
            loop {
                ts = anchor.now();
                match socket.try_recv_buf(&mut buf) {
                    Ok(len) => {
                        n = len as u64;
                        break;
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        match timeout(r_timeout, socket.readable()).await {
                            Ok(r) => {
                                if let Err(e) = r {
                                    cold_path();
                                    return Err(AgentError::IoError(e));
                                }
                            }
                            Err(_) => {
                                log::info!("[{}] Receiver timed out", id);
                                break 'main;
                            }
                        }
                    }
                    Err(e) => {
                        cold_path();
                        return Err(AgentError::NetworkError(e.to_string()));
                    }
                }
            }
            // Parse request
            let resp = match TestResponse::parse(&buf[..n as usize]) {
                Ok(r) => r,
                // Flood models may lead to broken frames
                Err(_) => {
                    // Clear the stale datagram: `try_recv_buf` appends behind
                    // the current length, so the next read would keep parsing
                    // a prefix of the corrupt frame
                    buf.clear();
                    cold_path();
                    continue;
                }
            };
            // Reset buffer pointer
            buf.clear();
            in_octets += n + udp_overhead as u64;
            pkt_received += 1;
            // Amount of time spent inside reflector from receiving request to building response
            let reflector_delay = resp.timestamp - resp.recv_timestamp;
            // Amount of time spend on-fly in both directions
            // Measured as delta between received response and sending request,
            // except for reflector internal delay.
            let rt_delay = ts - resp.sender_timestamp - reflector_delay;
            rt_timing.apply_ns(rt_delay.num_nanoseconds());
            // Estimate of inbound time,
            // Delta between sender timestamp and local time
            // @todo: Apply error estimate
            let in_delay = if ts >= resp.timestamp {
                ts - resp.timestamp
            } else {
                resp.timestamp - ts
            };
            in_timing.apply_ns(in_delay.num_nanoseconds());
            // Estimate of outbound time,
            // Delta between sender timestamp and receiver timestamp
            // @todo: Apply error estimate
            let out_delay = if resp.recv_timestamp >= resp.sender_timestamp {
                resp.recv_timestamp - resp.sender_timestamp
            } else {
                resp.sender_timestamp - resp.recv_timestamp
            };
            out_timing.apply_ns(out_delay.num_nanoseconds());
            // Detect loss: keep the worst gap observed over the session
            // (values are cumulative under in-order delivery, but reordering
            // can make the last value under-report)
            in_loss = in_loss.max(resp.seq.saturating_sub(count as u32) as u64);
            out_loss = out_loss.max(resp.sender_seq.saturating_sub(resp.seq) as u64);
            // Clock offset of the reflector relative to this host, from the
            // four session timestamps: t1 = sender transmit, t2 = reflector
            // receive, t3 = reflector transmit, t4 = local receive
            let (rt_raw, off_raw) = clock_offset_raw(
                u64::from(resp.sender_timestamp),
                u64::from(resp.recv_timestamp),
                u64::from(resp.timestamp),
                u64::from(ts),
            );
            if rt_raw > 0 {
                if rt_raw < min_rt_raw {
                    min_rt_raw = rt_raw;
                    offset_raw = off_raw;
                }
                max_rt_raw = max_rt_raw.max(rt_raw);
            }
            // let out_hops = 255 - resp.sender_ttl;
            // if out_hops > out_max_hops {
            //     out_max_hops = out_hops
            // }
            // if out_hops < out_min_hops {
            //     out_min_hops = out_hops
            // }
            // let in_hops = 0u8;
            // if in_hops > in_max_hops {
            //     in_max_hops = in_hops
            // }
            // if in_hops < in_min_hops {
            //     in_min_hops = in_hops
            // }
            // let rt_hops = in_hops as u16 + out_hops as u16;
            // if rt_hops > rt_max_hops {
            //     rt_max_hops = rt_hops
            // }
            // if rt_hops < rt_min_hops {
            //     rt_min_hops = rt_hops
            // }
        }
        let time_ns = t0.elapsed().as_nanos() as u64;
        rt_timing.done();
        in_timing.done();
        out_timing.done();
        let rt_loss = n_packets - pkt_received;
        // Clock offset in nanoseconds, and its error bound: half of the
        // round-trip spread observed over the session
        let clock_offset_ns = ntp_raw_to_ns(offset_raw);
        let clock_error_ns = if min_rt_raw != i128::MAX {
            ((ntp_raw_to_ns(max_rt_raw) - ntp_raw_to_ns(min_rt_raw)) / 2).unsigned_abs()
        } else {
            0u64
        };
        Ok(ReceiverStats {
            time_ns,
            pkt_received,
            clock_offset_ns,
            clock_error_ns,
            rt_timing,
            in_timing,
            out_timing,
            rt_loss,
            in_loss,
            out_loss,
            // rt_min_hops,
            // rt_max_hops,
            // in_min_hops,
            // in_max_hops,
            // out_min_hops,
            // out_max_hops,
            in_octets,
        })
    }
    fn humanize(v: u64) -> String {
        if v >= 10_000_000_000 {
            return format!("{:.1}G", v as f64 / 1_000_000_000.0);
        }
        if v >= 10_000_000 {
            return format!("{:.1}M", v as f64 / 1_000_000.0);
        }
        if v >= 10_000 {
            return format!("{:.1}K", v as f64 / 1_000.0);
        }
        format!("{}", v)
    }
    fn humanize_ns(v: u64) -> String {
        if v >= 10_000_000_000 {
            return format!("{:.1}s", v as f64 / 1_000_000_000.0);
        }
        if v >= 10_000_000 {
            return format!("{:.1}ms", v as f64 / 1_000_000.0);
        }
        if v >= 10_000 {
            return format!("{:.1}µs", v as f64 / 1_000.0);
        }
        format!("{}ns", v)
    }
    fn process_stats(&self, s_stats: SenderStats, r_stats: ReceiverStats) -> Vec<Measure> {
        let total = s_stats.pkt_sent as f64;
        let in_bitrate =
            (r_stats.in_octets as f64 * 8.0 / (r_stats.time_ns as f64 / 1_000_000_000.0)) as u64;
        let in_pps =
            (r_stats.pkt_received as f64 / (r_stats.time_ns as f64 / 1_000_000_000.0)) as u64;
        let out_bitrate =
            (s_stats.out_octets as f64 * 8.0 / (s_stats.time_ns as f64 / 1_000_000_000.0)) as u64;
        let out_pps = (s_stats.pkt_sent as f64 / (s_stats.time_ns as f64 / 1_000_000_000.0)) as u64;
        log::debug!(
            "Packets sent: {pkt_sent}, Packets received: {pkt_recv}, Loss: {loss}, Duration: {duration}",
            pkt_sent = s_stats.pkt_sent,
            pkt_recv = r_stats.pkt_received,
            loss = s_stats.pkt_sent - r_stats.pkt_received,
            duration = Self::humanize_ns(s_stats.time_ns),
        );
        log::debug!(
            "Out octets: {out_octets} ({out_bitrate}bit/s, {out_pps}pps), In octets: {in_octets} ({in_bitrate}bit/s, {in_pps}pps)",
            out_octets = s_stats.out_octets,
            in_octets = r_stats.in_octets,
            out_bitrate = Self::humanize(out_bitrate),
            out_pps = Self::humanize(out_pps),
            in_bitrate = Self::humanize(in_bitrate),
            in_pps = Self::humanize(in_pps),
        );
        log::debug!("Direction  | Min       | Max       | Avg       | Jitter    | Hops    | Loss");
        log::debug!(
            "-----------+-----------+-----------+-----------+-----------+---------+--------------"
        );
        log::debug!(
            "Inbound    | {min_delay:>9} | {max_delay:>9} | {avg_delay:>9} | {jitter:>9} | - | {loss:.2}%",
            min_delay = Self::humanize_ns(r_stats.in_timing.min_ns),
            max_delay = Self::humanize_ns(r_stats.in_timing.max_ns),
            avg_delay = Self::humanize_ns(r_stats.in_timing.avg_ns),
            jitter = Self::humanize_ns(r_stats.in_timing.jitter_ns),
            loss = (r_stats.in_loss as f64) * 100.0 / total,
        );
        log::debug!(
            "Outbound   | {min_delay:>9} | {max_delay:>9} | {avg_delay:>9} | {jitter:>9} | - | {loss:.2}%",
            min_delay = Self::humanize_ns(r_stats.out_timing.min_ns),
            max_delay = Self::humanize_ns(r_stats.out_timing.max_ns),
            avg_delay = Self::humanize_ns(r_stats.out_timing.avg_ns),
            jitter = Self::humanize_ns(r_stats.out_timing.jitter_ns),
            loss = (r_stats.out_loss as f64) * 100.0 / total,
        );
        log::debug!(
            "Round-Trip | {min_delay:>9} | {max_delay:>9} | {avg_delay:>9} | {jitter:>9} | - | {loss:.2}%",
            min_delay = Self::humanize_ns(r_stats.rt_timing.min_ns),
            max_delay = Self::humanize_ns(r_stats.rt_timing.max_ns),
            avg_delay = Self::humanize_ns(r_stats.rt_timing.avg_ns),
            jitter = Self::humanize_ns(r_stats.rt_timing.jitter_ns),
            loss = (r_stats.rt_loss as f64) * 100.0 / total,
        );
        let mut r = vec![
            twamp_tx_packets(s_stats.pkt_sent),
            twamp_rx_packets(r_stats.pkt_received),
            twamp_tx_bytes(s_stats.out_octets),
            twamp_rx_bytes(r_stats.in_octets),
            twamp_duration_ns(s_stats.time_ns),
            twamp_tx_pps(out_pps),
            twamp_rx_pps(in_pps),
            twamp_tx_bitrate(out_bitrate),
            twamp_rx_bitrate(in_bitrate),
            // Inbound
            twamp_in_min_delay(r_stats.in_timing.min_ns),
            twamp_in_max_delay(r_stats.in_timing.max_ns),
            twamp_in_avg_delay(r_stats.in_timing.avg_ns),
            twamp_in_jitter(r_stats.in_timing.jitter_ns),
            twamp_in_loss(r_stats.in_loss),
            // Outbound
            twamp_out_min_delay(r_stats.out_timing.min_ns),
            twamp_out_max_delay(r_stats.out_timing.max_ns),
            twamp_out_avg_delay(r_stats.out_timing.avg_ns),
            twamp_out_jitter(r_stats.out_timing.jitter_ns),
            twamp_out_loss(r_stats.out_loss),
            // Round-trip
            twamp_rt_min_delay(r_stats.rt_timing.min_ns),
            twamp_rt_max_delay(r_stats.rt_timing.max_ns),
            twamp_rt_avg_delay(r_stats.rt_timing.avg_ns),
            twamp_rt_jitter(r_stats.rt_timing.jitter_ns),
            twamp_rt_loss(r_stats.rt_loss),
            // Clock sync
            twamp_clock_offset(r_stats.clock_offset_ns),
            twamp_clock_error(r_stats.clock_error_ns),
        ];
        // Apply MOS if available
        if let Some(emodel) = self.model.get_emodel() {
            r.push(twamp_in_mos(emodel.get_mos(
                (r_stats.in_loss as f32) * 100.0 / total as f32,
                r_stats.in_timing.avg_ns as f32 / 1_000_000.0,
                r_stats.in_timing.jitter_ns as f32 / 1_000_000.0,
            )));
            r.push(twamp_out_mos(emodel.get_mos(
                (r_stats.out_loss as f32) * 100.0 / total as f32,
                r_stats.out_timing.avg_ns as f32 / 1_000_000.0,
                r_stats.out_timing.jitter_ns as f32 / 1_000_000.0,
            )));
        }
        r
    }
}

#[derive(Debug)]
struct SenderStats {
    pkt_sent: u64,
    time_ns: u64,
    out_octets: u64,
}

#[derive(Debug)]
struct ReceiverStats {
    time_ns: u64,
    pkt_received: u64,
    // Clock offset of the reflector relative to the local (sender) host,
    // estimated at the minimum observed round-trip, in nanoseconds (signed)
    clock_offset_ns: i64,
    // Bound on the offset estimation error, in nanoseconds
    clock_error_ns: u64,
    // Roundtrip/Input/Output timings
    rt_timing: Timing,
    in_timing: Timing,
    out_timing: Timing,
    // Roundtrip/Input/Output loss
    rt_loss: u64,
    in_loss: u64,
    out_loss: u64,
    // Roundtrip/Input/Output hops
    // rt_min_hops: u16,
    // rt_max_hops: u16,
    // in_min_hops: u8,
    // in_max_hops: u8,
    // out_min_hops: u8,
    // out_max_hops: u8,
    // Octets
    in_octets: u64,
}

// Defaults
static DEFAULT_KEY_ID: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
static DEFAULT_TOKEN: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
static DEFAULT_CLIENT_IV: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

// Config defaults
fn default_0() -> u16 {
    0
}

fn default_862() -> u16 {
    862
}

fn default_be() -> String {
    "be".into()
}

/// Estimate the clock offset of the reflector relative to the local host
/// from the four session timestamps (raw NTP 32.32 fixed-point, u64):
/// t1 = sender transmit, t2 = reflector receive, t3 = reflector transmit,
/// t4 = local receive. With the true offset `d` (reflector minus sender) and
/// one-way delays `out`/`in`: `(t2 - t1) = out + d` and `(t4 - t3) = in - d`,
/// so `d = ((t2 - t1) - (t4 - t3) - (out - in)) / 2`; the path asymmetry
/// `(out - in)` is unknown, so the estimate is exact only when the path is
/// symmetric, which is best approximated at the minimum round-trip. Returns
/// the round-trip and the offset estimate, both in raw NTP fixed-point
/// (signed, so a broken remote clock cannot wrap the result)
fn clock_offset_raw(t1: u64, t2: u64, t3: u64, t4: u64) -> (i128, i128) {
    let t1 = i128::from(t1);
    let t2 = i128::from(t2);
    let t3 = i128::from(t3);
    let t4 = i128::from(t4);
    let rtt = (t4 - t1) - (t3 - t2);
    let offset = ((t2 - t1) - (t4 - t3)) / 2;
    (rtt, offset)
}

/// Convert a signed NTP 32.32 fixed-point value to nanoseconds (clamped to
/// the i64 range)
fn ntp_raw_to_ns(raw: i128) -> i64 {
    let neg = raw < 0;
    let m = raw.unsigned_abs();
    let secs = m >> 32;
    let frac = m & 0xffffffff;
    let ns = secs * 1_000_000_000 + ((frac * 1_000_000_000 + 2_147_483_648) >> 32);
    let clamped = ns.min(i64::MAX as u128) as i64;
    if neg { -clamped } else { clamped }
}

#[cfg(test)]
mod tests {
    use super::{clock_offset_raw, ntp_raw_to_ns};

    const NS: i64 = 1_000_000_000;
    const FRAC: i128 = 1 << 32;

    fn ntp(secs: u64, nanos: u64) -> u64 {
        (secs << 32) + (nanos * (FRAC as u64) / (NS as u64))
    }

    #[test]
    fn test_ntp_raw_to_ns() {
        assert_eq!(ntp_raw_to_ns(0), 0);
        assert_eq!(ntp_raw_to_ns(FRAC), NS); // 1 second
        assert_eq!(ntp_raw_to_ns(FRAC / 2), NS / 2); // 0.5 second
        assert_eq!(ntp_raw_to_ns(FRAC + FRAC / 2), NS + NS / 2);
        assert_eq!(ntp_raw_to_ns(-FRAC), -NS);
        assert_eq!(ntp_raw_to_ns(-FRAC / 2), -NS / 2);
    }

    #[test]
    fn test_clock_offset_symmetric_path() {
        // Reflector 1 ms ahead of the sender, symmetric 100 us path, no
        // reflector dwell time: t1 = 0, t2 = 100 us + 1 ms, t3 = t2,
        // t4 = 200 us
        let t1 = ntp(0, 0);
        let t2 = ntp(0, 1_100_000);
        let t3 = t2;
        let t4 = ntp(0, 200_000);
        let (rtt, offset) = clock_offset_raw(t1, t2, t3, t4);
        assert_eq!(ntp_raw_to_ns(rtt), 200_000);
        assert_eq!(ntp_raw_to_ns(offset), 1_000_000);
    }

    #[test]
    fn test_clock_offset_asymmetric_path() {
        // Same offset, but out = 100 us, in = 300 us: the estimate absorbs
        // half of the asymmetry, (out - in) / 2 = -100 us
        let t1 = ntp(0, 0);
        let t2 = ntp(0, 1_100_000);
        let t3 = t2;
        let t4 = ntp(0, 400_000);
        let (rtt, offset) = clock_offset_raw(t1, t2, t3, t4);
        assert_eq!(ntp_raw_to_ns(rtt), 400_000);
        assert_eq!(ntp_raw_to_ns(offset), 900_000);
    }

    #[test]
    fn test_clock_offset_reflector_behind() {
        // Reflector 500 us behind, symmetric 1 ms path
        let t1 = ntp(0, 0);
        let t2 = ntp(0, 500_000);
        let t3 = t2;
        let t4 = ntp(0, 2_000_000);
        let (rtt, offset) = clock_offset_raw(t1, t2, t3, t4);
        assert_eq!(ntp_raw_to_ns(rtt), 2_000_000);
        assert_eq!(ntp_raw_to_ns(offset), -500_000);
    }

    #[test]
    fn test_clock_offset_broken_remote_clock_no_wrap() {
        // Reflector clock 24 s behind, out = 0, in = 200 us: the raw
        // differences are large and partly negative; the i128 math must not
        // wrap. offset = d + (out - in) / 2 = -24 s - 100 us
        let t1 = ntp(4_000_000_000, 0);
        let t2 = ntp(3_999_999_976, 0);
        let t3 = t2;
        let t4 = ntp(4_000_000_000, 200_000);
        let (_rtt, offset) = clock_offset_raw(t1, t2, t3, t4);
        assert_eq!(ntp_raw_to_ns(offset), -24_000_100_000);
    }
}
