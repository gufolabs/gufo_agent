# Agent Notes -- gufo_agent

## Identity

- Rust workspace, BSD-3-Clause, part of Gufo Stack (gufolabs).
- GitHub: https://github.com/gufolabs/gufo_agent/
- Docs: https://docs.gufolabs.com/gufo_agent/ (MkDocs Material)

## What it is

A lightweight infrastructure monitoring agent in Rust. It collects system and service metrics via plugin collectors, runs them on an internal scheduler, and exposes the results through an OpenMetrics endpoint (Prometheus-compatible). Core features:

- Zeroconf YAML configuration with automatic Config Discovery for centralized management.
- Plugin collectors (CPU, memory, fs, network, DNS/TWAMP, MySQL, Postgres, Redis, Modbus RTU/TCP, HTTP, procstat, etc.) behind a developer-friendly API.
- QoS/SLA checks and high-precision measurements (TWAMP delay/loss with E-Model from `proto/emodel`).
- Supported platforms: Linux glibc 2.17+, amd64 and aarch64 (cross-built via `cross`).

## File map

```
agent/          Core agent crate: scheduler, collector runtime, OpenMetrics sender
common/         Shared crate: metrics, config discovery, errors, timing, labels
main/           CLI entry point (clap), compiled to the `gufo-agent` binary
proto/          Shared protocol crates: connection, frame, openmetrics, modbus,
                emodel, ps, tos, twamp, udp
collectors/     One crate per built-in collector; _template/ is the source of
                boilerplate for new collectors
docs/           MkDocs documentation (codebase.md, testing.md, devtools.md, ...)
tools/          Developer and build scripts (see below)
examples/       Configuration and usage examples
```

Workspace layout and crate dependencies are documented in `docs/codebase.md`.

## Dev environment

All Rust build steps, linters, and tests must be executed through the devcontainer
wrapper — direct `cargo` calls on the host will use the wrong toolchain or fail
(no target toolchain, no build deps):

```bash
# Run any command inside the devcontainer attached to this repository
# (located via Docker labels, like in noc, gufo_snmp, and the other repos).
./scripts/run-dev cargo fmt
./scripts/run-dev cargo check
```

Then the gates, all must pass before every commit:

```bash
./scripts/run-dev cargo fmt --check
./scripts/run-dev cargo check
./scripts/run-dev cargo clippy
./scripts/run-dev cargo check --tests
./scripts/run-dev cargo clippy --tests
./scripts/run-dev cargo test
```

- The devcontainer is defined in `.devcontainer/devcontainer.json` and built from
  the `dev` target of the `Dockerfile`; it runs `tools/build/setup-rust.sh` to
  install the pinned Rust toolchain.
- Profiling requires the container in `--privileged` mode and `iai-callgrind-runner`
  (see `docs/testing.md`).
- Release builds for all targets use `cross` (images in `Cross.toml`, invoked by
  `tools/build/build-all.sh` from CI).

## Developer tools

- `./tools/dev/new-collector.py <name>` — scaffolds a new collector crate from
  `collectors/_template/`; the canonical way to add a collector
  (`docs/creating_new_collector.md`).
- `./tools/dev/configure.py` — checks dependency version consistency across all
  workspace crates and expands code templates; run it whenever Rust code
  templates change (called automatically by `new-collector.py`).
- `./tools/dev/list-deps.py [dep]` — prints all dependency versions per crate.
- `./tools/build/setup-rust.sh` — installs the pinned Rust toolchain (used by CI
  and the `Dockerfile`).

## Conventions

- Every Rust file starts with a banner header: `Gufo Agent: <what>` +
  `Copyright (C) 2021-<yy>, Gufo Labs`. When touching a file, the end year in
  its banner must be the last two digits of the current year.
- Dependency versions are pinned uniformly across the workspace; do not add a
  second version of an existing dependency (verify with `./tools/dev/configure.py`).
- Commits: single-line imperative title (<=100 chars); prefix with the subsystem
  when the change concerns one (`collector: ...`, `proto: ...`, `config: ...`).
  No body — the PR description is written separately.
- CHANGELOG follows Keep a Changelog; update the `## [Unreleased]` section when
  a change is user-visible.
- Markdown: never hard-wrap paragraphs or list items — each paragraph and each
  list item is a single line; only code blocks and tables use explicit line
  breaks.

## CI

- `tests.yml` — `cargo fmt --check`, `cargo check`, `cargo clippy`,
  `cargo check --tests`, `cargo clippy --tests`, `cargo test`; per push/PR on
  `.rs`/`.toml` changes.
- `build-docs.yml` — MkDocs documentation build.
- `publish.yml` — release artifacts.
