# Changelog

All notable changes to this project will be documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/)
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

To see unreleased changes, please see the 
[CHANGELOG on the main branch guide](https://github.com/gufolabs/gufo_agent/blob/main/CHANGELOG.md).


## [Unreleased]

### Added:

* `twamp_sender` reports `twamp_clock_offset_ns` and `twamp_clock_error_ns`: the estimated wall-clock offset between the sender and the reflector hosts (from the four session timestamps, taken at the minimum round-trip) and its error bound, which flags sessions where one of the hosts has a badly synchronized or broken clock

### Fixed:

* `twamp_sender` no longer misparses the first response of a session: the receive buffer was pre-filled with zeros (length > 0), so the first datagram was parsed from a zeroed region, injecting one bogus ~4·10¹⁸ ns sample into the inbound/outbound/round-trip delay statistics of every session
* `twamp_sender` and `twamp_reflector` accept optional `rcvbuf`/`sndbuf` settings (bytes) to raise `SO_RCVBUF`/`SO_SNDBUF` on the test data UDP sockets, lifting the loopback loss-free ceiling from ~40 kpps to over 750 kpps
* Initial release

### Changed:

* Bump `rand` from 0.8 to 0.10
* Bump `sqlx` from 0.7 to 0.8 and `bigdecimal` from 0.3 to 0.4
* Fix `ConnectionAddr::TcpTls` pattern for `redis` 0.23.5
* Update workspace to 2024 edition
* Replace `lazy_static` with `std::sync::OnceLock` in `tos` and `procstat`
* Bump `thiserror` from 1 to 2
* Bump `env_logger` from 0.10 to 0.11
* Bump `gethostname` from 0.4 to 1.0
* Bump `nom` from 7.1 to 8.0
* Bump `reqwest` from 0.11 to 0.13
* Pin `tokio` to 1.55.1 for deterministic dependency resolution
* Bump `trust-dns-proto` and `trust-dns-resolver` from 0.22 to 0.23
* Bump `redis` from 0.23 to 0.25
* Bump `sqlx` from 0.8 to 0.9, wrapping operator-supplied query strings with `AssertSqlSafe` in `postgres_query` and `mysql_query`
* Bump `redis` from 0.25 to 1.8, adapting to the new builder-based connection API and the multiplexed async connection
* Bump `tokio-modbus` from 0.8 to 0.17 in `modbus_rtu` and `modbus_tcp`, unwrapping the new two-level read results (transport error, Modbus exception)
* Replace `warp` with `axum` and `axum-server` for the OpenMetrics sender endpoints (HTTP and HTTPS with mTLS)
* Optimize the TWAMP per-packet loops (`test_sender`/`test_receiver`): `#[optimize(speed)]` on the futures and `cold_path()` hints on the error branches
* TWAMP hot path: pre-built wire-format template buffers (`TestRequest::patch`/`TestResponse::patch`, `UdpConnection::send_slice`) and `NtpTimeAnchor`; NTP fraction math converted to fixed point (corrects the 2^32-1 scale)
* TWAMP pacing and hot loop: drift-free absolute-deadline send pacing, non-blocking receive fast path (`UdpConnection::try_recv`) that skips per-packet timer allocation, and `in_loss`/`out_loss` now track the worst gap over the session
* Fix silent UDP datagram truncation: `FrameReader::parse` now takes `&[u8]` (a pure read) instead of consuming a `BytesMut`, whose consumed-start cursor shrank the receive window after every parsed frame and made the kernel discard excess bytes; UDP and control-channel receive buffers are now `Vec<u8>` that keep their full capacity across `clear()`
* TWAMP hot path: the per-packet `get_packet` virtual call is replaced with a `PacketSchedule` (constant size/interval, or a repeating size table for imix) precomputed once per session
* TWAMP receiver: clear the read buffer after a failed parse, so a single corrupt or truncated datagram no longer poisons every subsequent read of the session
* TWAMP: guard the remaining control-channel parsers (`ServerGreeting`, `RequestTwSession`, `AcceptSession`, `SetupResponse`, `StartSessions`, `StopSessions`, `StartAck`, `ServerStart`) with a `min_size()` check, so a truncated control frame surfaces as a `FrameError` instead of panicking the task via `Buf::get_*`
* TWAMP receiver: the response read buffer is now sized exactly for the largest frame of the configured packet model instead of a fixed 16384 bytes
* TWAMP session: pass the collector `id` as `&str` instead of cloning the `String` for the sender and receiver tasks
* Unify configuration validation on `bool::ok_or_else` in `sender`, `procstat`, `spool`, `exec`, and `scrape`
* Minor cleanups: `BTreeMap::entry` in the metrics database and `str::strip_circumfix` for `/proc` process names
* Move the `[profile.release]` settings from the `main` package to the workspace root and enable `trim-paths = "object"`: release builds strip debuginfo and no longer embed absolute build paths
* Eliminate intermediate string allocations in the OpenMetrics serialization hot path (`write_openmetrics`) and add a format regression test
* Remove unused dependencies (`log`, `page_size`, `chrono`, `common`) from 12 crates and dead-code warnings in `common`, `redis`, and `agent`
* Enable the `cargo::unused_dependencies` lint across the workspace, check it per package in CI, and make the CI build fail on rustc warnings
