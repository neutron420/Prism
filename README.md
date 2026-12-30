<div align="center">
  <img src="crates/ui/assets/prism-logo.png" alt="Prism logo" width="84" height="84" />
  <h1>Prism</h1>
  <p>
    <strong>Databases, queues, and clusters in one native Rust + GPUI desktop app.</strong>
  </p>
  <p>
    <a href="https://github.com/neutron420/prism/releases/latest"><img src="https://img.shields.io/github/v/release/neutron420/prism?include_prereleases&label=download&color=0284C7" alt="Latest Release" /></a>
    <a href="https://github.com/neutron420/prism/actions/workflows/ci.yml"><img src="https://github.com/neutron420/prism/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/rust-stable-orange?logo=rust" alt="Rust" /></a>
    <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg" alt="License" /></a>
  </p>
  <p>
    <a href="https://github.com/sponsors/neutron420"><img src="https://img.shields.io/badge/Sponsor_on_GitHub-ea4aaa?style=plastic&logo=githubsponsors&logoColor=white" alt="Sponsor on GitHub" /></a>
    <a href="https://www.buymeacoffee.com/RiteshSingh"><img src="https://img.shields.io/badge/Buy_Me_a_Coffee-FFDD00?style=plastic&logo=buymeacoffee&logoColor=000000" alt="Buy Me a Coffee" /></a>
  </p>
  <p>
    <a href="https://github.com/neutron420/prism/releases/latest">Download (Windows · macOS · Linux)</a> ·
    <a href="#building-from-source">Build from Source</a> ·
    <a href="#support">Sponsor</a>
  </p>
</div>

## Supported Services

| Service | Capabilities |
| --- | --- |
| **PostgreSQL** | SQL console, SSH tunnel, multi-result tabs, WHERE filter, FK navigation, ER diagrams, row counts, roles/grants DDL, tablespaces |
| **MySQL / MariaDB** | SQL console, SSH tunnel, `rustls` + `ring` TLS, ER diagrams, object inspection, inline cell editing, routines |
| **SQLite** | Local file & `:memory:` databases, hard `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only`, ER diagrams, `EXPLAIN QUERY PLAN`, inline cell editing |
| **SQL Server / MSSQL** | SQL console, SSH tunnel, Windows Auth & SQL Auth, ER diagrams, row counts, server/database principals, linked servers |
| **MongoDB** | Find & aggregation pipelines, table & Extended JSON views, document CRUD, Atlas SRV & replica sets |
| **Redis** | Key browser, scanner, inspector, command runner, `rediss://` TLS (`rustls` + `ring`) |
| **RabbitMQ** | Queues, exchanges, bindings, message peek/publish |
| **Kubernetes** | Resources, live pod logs, embedded ConPTY/PTY terminal with isolated `KUBECONFIG`, external terminal launcher |
| **MinIO / S3** | Bucket/prefix browser, instant filter, structured CSV/TSV table preview, PDF/image/text preview with zoom/pan, upload/download |
| **Jenkins** | Jobs, build history, live build console logs |

## Native Performance

Prism compiles to a single native binary with GPU-accelerated rendering (`gpui`), with no Electron, Chromium, or JVM runtime.

| Scenario (Windows 11 Task Manager) | Prism | DataGrip | Difference |
| --- | ---: | ---: | ---: |
| **Idle** (no open connections) | **63.3 MB** | 1,240.5 MB | **19.6x less RAM** |
| **Active** (connections & tabs open) | **103.0 MB** | 1,395.8 MB | **13.5x less RAM** |

## Highlights

- **GPU-accelerated Islands UI (`gpui`)** with 5 built-in themes (Prism Dark, Prism Midnight, Prism Light, Tokyo Night, Catppuccin Mocha) and custom user themes (`themes/*.json`).
- **Safety by default:** OS keyring secret storage, hard Read-Only mode, SSH bastion tunneling with `known_hosts` TOFU/mismatch verification (`russh` + `ring`), and Production write confirmation guardrails.
- **Fast daily workflow:** `Ctrl+K` / `Ctrl+Shift+P` global Command Palette and redacted local Query History (`500` unpinned entries, pinning, opt-out toggle).
- **Local migration:** import connections from DataGrip (`dataSources.xml` / clipboard) and DBeaver (`.dbp` / local workspace) without sending credentials over the network.
- **Optional Prism Copilot:** read-only, metadata-only by default (`never_send_row_values: true`) cross-datasource AI assistant with automatic secret and PII redaction plus Production approval gates.
- **Pure `rustls` + `ring` TLS stack:** zero OpenSSL or `aws-lc-rs` dependencies, verified in CI by `scripts/check-tls-deps.sh`.

## Download & Demo Mode

Pre-built binaries for **Windows (x86_64)** (both portable `prism-windows-x86_64.exe` and per-user installer `Prism-Setup-<version>.exe`), **macOS (Apple Silicon & Intel)**, and **Linux (x86_64 & ARM64)** are published on [GitHub Releases](https://github.com/neutron420/prism/releases/latest).

You can also try Prism with in-process demo providers and sample data, without any live services:

```sh
cargo run -p prism -- --demo
```

Open a specific demo view with `PRISM_DEMO_VIEW`:

```sh
PRISM_DEMO_VIEW=mongodb cargo run -p prism -- --demo
```

Supported views: `mongodb`, `terminal`, `logs`, `redis`, `rabbitmq`, `minio`, `jenkins`.

## Building from Source

Requirements:

- Rust stable toolchain (see `rust-toolchain.toml`).
- Linux: `pkg-config`, `libdbus-1-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, and the X11/Wayland/fontconfig development packages required by GPUI.

```sh
cargo run -p prism
cargo build --release -p prism
cargo test --workspace
./scripts/check-tls-deps.sh
```

Tagged releases use the `dist` Cargo profile (`cargo build --profile dist -p prism`).

## Support

Prism is free and open source. If it helps your daily workflow, consider supporting development:

<p>
  <a href="https://github.com/sponsors/neutron420"><img src="https://img.shields.io/badge/Sponsor_on_GitHub-ea4aaa?style=plastic&logo=githubsponsors&logoColor=white" alt="Sponsor on GitHub" /></a>
  <a href="https://www.buymeacoffee.com/RiteshSingh"><img src="https://img.shields.io/badge/Buy_Me_a_Coffee-FFDD00?style=plastic&logo=buymeacoffee&logoColor=000000" alt="Buy Me a Coffee" /></a>
</p>

## Contributing & License

See [CONTRIBUTING.md](CONTRIBUTING.md) for the GitHub Flow branching model, commit conventions, and verification checklist. Security reports should follow [SECURITY.md](SECURITY.md).

Prism is dual-licensed under either of:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project shall be dual-licensed as above, without any additional terms or conditions.

---

<div align="center">

Built by **Ritesh Kumar Singh** ([@neutron420](https://github.com/neutron420)) · Licensed under [MIT OR Apache-2.0](LICENSE-MIT) · App ID `com.neutron420.prism`

</div>
