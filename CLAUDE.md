# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What is dora-rs

`dora-rs` is a **Dataflow-Oriented Robotic Architecture** framework. Applications are modeled as directed graphs of isolated process nodes connected by typed data streams. Dataflows are declared in YAML files and nodes communicate using Apache Arrow over shared memory (local) or Zenoh (remote/distributed).

## Build Commands

This is a Cargo workspace with minimum Rust version 1.85.0.

```bash
# Check all packages
cargo check --all

# Build (Python API crates require maturin and must be excluded from regular builds)
cargo build --all --exclude dora-node-api-python --exclude dora-operator-api-python --exclude dora-ros2-bridge-python

# Run all tests
cargo test --all --exclude dora-node-api-python --exclude dora-operator-api-python --exclude dora-ros2-bridge-python

# Test a specific package
cargo test -p dora-daemon

# Format (required before submitting PRs)
cargo fmt --all

# Lint
cargo clippy

# Build and install CLI
cargo install --path binaries/cli --locked

# Build all examples
cargo build --examples

# Run a specific example (each example runs a full dataflow)
cargo run --example rust-dataflow
cargo run --example c-dataflow
cargo run --example multiple-daemons
```

## Architecture

The system has four main binaries and several libraries:

### Binaries

- **`binaries/cli`** — The `dora` CLI. Subcommands include `run`, `build`, `start`, `stop`, `list`, `logs`, `up`, `destroy`, etc. The CLI communicates with the coordinator via TCP control channel.

- **`binaries/coordinator`** — Manages dataflow lifecycle. Receives commands from the CLI, registers daemons, distributes dataflow startup/stop instructions to daemons, and tracks node completion. Exposes a TCP socket for daemon connections and a tarpc RPC server for CLI.

- **`binaries/daemon`** — Runs on each machine (one per host). Spawns node processes, manages local shared-memory and TCP sockets for node communication, and relays events between nodes and the coordinator. For distributed dataflows, daemons communicate peer-to-peer via Zenoh.

- **`binaries/runtime`** — Hosts "operator" nodes (Python operators and Rust operators defined in shared libraries). Loaded by the daemon instead of spawning a new process for each operator.

### APIs

- **`apis/rust/node`** (`dora-node-api`) — Rust node API: `DoraNode::init_from_env()` returns a `(DoraNode, EventStream)` pair. Outputs are sent via `node.send_output()` using Arrow arrays.
- **`apis/python/node`** (`dora-node-api-python`) — Python bindings built with **maturin**. Entry point is `dora/__init__.py`. The `Node` class mirrors the Rust API. The `builder.py` provides a Pythonic imperative API for defining dataflows (`dora.builder`).
- **`apis/c/node`**, **`apis/c++/node`** — C/C++ node APIs.
- **`apis/rust/operator`** — Operator trait for multi-operator runtime nodes.
- **`apis/python/operator`** — Python operator base class.

### Libraries

- **`libraries/message`** (`dora-message`) — All message types and serialization used for IPC between components (CLI↔coordinator, coordinator↔daemon, daemon↔node). Also contains the `Descriptor` struct (the YAML dataflow spec) and the `descriptor` module. Versioned independently at `0.7.0`.
- **`libraries/core`** (`dora-core`) — Descriptor parsing/validation, build utilities, topics (port constants), shared-library path helpers, Python binary detection. Re-exports `dora-message` types.
- **`libraries/shared-memory-server`** — Shared memory slot management for zero-copy inter-process Arrow messages.
- **`libraries/communication-layer/request-reply`** — Low-level request-reply transport.
- **`libraries/arrow-convert`** — Helpers to convert Rust types to/from Arrow arrays.
- **`libraries/extensions/ros2-bridge`** — ROS2 ↔ Arrow message bridge.
- **`libraries/extensions/telemetry`** — OpenTelemetry tracing and metrics.

### Communication Flow

```
CLI ──TCP──► Coordinator ──TCP──► Daemon ──shmem/TCP/Unix──► Node process
                                     │                            │
                                     └────────── Zenoh ──────────┘
                                        (inter-daemon, distributed)
```

Nodes receive events from the daemon through `DaemonCommunication` channels (configured per-node as shared memory, TCP, or Unix domain socket). Node outputs go back to the daemon which fans them out to subscribing nodes.

## Dataflow YAML Structure

```yaml
nodes:
  - id: my-node
    build: cargo build -p my-crate   # optional build command
    path: target/debug/my-executable # executable path, "dynamic", or "shell"
    inputs:
      tick: dora/timer/millis/100    # built-in timer source
      data: other-node/output-name
    outputs:
      - result
    env:
      MY_VAR: value
```

Special path values: `dynamic` (node must self-connect), `shell` (runs a shell command), Python operator nodes use the `operator:` key with `python:` field.

## Testing Notes

- Integration tests in `tests/example-tests.rs` use `DORA_TEST_WITH_INPUTS` env var to drive nodes without a running daemon.
- Example tests run each example's full `run.rs` which builds and executes a dataflow end-to-end.
- Python packages (`dora-node-api-python`, `dora-operator-api-python`, `dora-ros2-bridge-python`) must be excluded from standard `cargo build/test` — they require `maturin`.

## Versioning

All crates are at `0.4.1` (except `dora-message` at `0.7.0`). When bumping the version, also update `apis/python/node/__init__.py`.
