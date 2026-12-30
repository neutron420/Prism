# Prism — Cloud Providers, UX Upgrades & Platform Expansion Plan

> **Document Type:** Master Engineering Specification & Architecture Blueprint  
> **Status:** Draft Specification (Ready for Review & Phased Execution)  
> **Repository:** `https://github.com/neutron420/Prism`  
> **Author / Maintainer:** Ritesh Kumar Singh (`@neutron420`)  
> **Baseline Commit / Branch:** `test/ai-copilot-coverage` (`f6410f9`) — 1,666 workspace tests passing, 0 failing *(re-verify live on every run)*  
> **Companion Execution Prompt:** [EXECUTION_MASTER_PROMPT.md](EXECUTION_MASTER_PROMPT.md) *(branch rules, stop conditions, release gates, and PR templates)*  
> **Compliance:** Strictly adheres to [AGENTS.md](../AGENTS.md), [SECURITY.md](../SECURITY.md), and [CONTRIBUTING.md](../CONTRIBUTING.md)

---

## Executive Summary

Prism is a single-binary, GPU-accelerated native Rust + GPUI desktop workbench (~22.9 MB Windows installer, ~63 MB idle RAM) for operating databases, caches, queues, object storage, Kubernetes clusters, and CI/CD pipelines without Electron, Chromium, or JVM overhead.

This document serves two purposes:

1. **Ground-Truth Inventory of Current Prism:** Documents every crate, provider, capability trait, UI panel, dialog, Copilot/MCP feature, security guardrail, test count, and packaging workflow that exists in the repository today — including exact known gaps observed during live testing.
2. **Complete Modification Blueprint for the Next Wave of Prism:** Specifies, down to exact file paths, Rust traits/structs, REST endpoints, cryptographic signing algorithms, UI wireframes, threat models, test matrices, and branch plans:
   - **Track 1 — Quick High-Impact UX Wins:** Universal Connection URI paste-to-fill, live AI `/models` picker dropdown, 1-click **Copy MCP Config**, SSH tunnel `tls_server_name` SNI parity across MySQL/MSSQL/Redis/MongoDB plus tunneled **Test Connection**, and everyday SQL/data ergonomics.
   - **Track 2 — Unified Cloud Account & Discovery Providers:** **DigitalOcean**, **AWS** (pure-Rust SigV4 — **no `aws-sdk-*` / no `aws-lc-rs`**), **GCP** (RS256 service-account JWT via `ring`), and **Azure** (Entra ID OAuth2 + ARM REST) — all built strictly on `prism-provider-http` (`rustls` + `ring`).
   - **Track 3 — Data & Streaming Ecosystem Providers:** ClickHouse, Apache Kafka / Redpanda, and Elasticsearch / OpenSearch.
   - **Track 4 — Schema Diff, Cloud-Aware Read-Only Copilot/MCP & Redacted Incident Reports.**
   - **Track 5 — In-App Auto-Updater, Code Signing, Package Managers & Maintenance.**

> [!IMPORTANT]
> **The Single Biggest Architectural Rule for Cloud Support in Prism:**  
> Never pull official `aws-sdk-*` crates or OpenSSL-backed cloud SDKs. Official Rust cloud SDKs commonly introduce `aws-lc-rs` / `aws-lc-sys` (violating Prism's TLS policy) and inflate single-binary size by 30–80 MB. Prism already bundles `reqwest 0.12.28` (`rustls 0.23.49` + `ring 0.17.14`), `hmac 0.12.1`, `sha2 0.10.9`, `hex 0.4.3`, `base64 0.22.1`, and `url 2.5.9` in `Cargo.lock`. Talking to cloud control planes directly over lightweight REST APIs keeps Prism tiny, auditable, fast to compile, and 100% policy-compliant.

---

## Table of Contents

1. [Current Prism Feature Inventory & Architecture Baseline](#1-current-prism-feature-inventory--architecture-baseline)
2. [Non-Negotiable Engineering & Security Invariants](#2-non-negotiable-engineering--security-invariants)
3. [Track 1 — Quick High-Impact UX Wins](#3-track-1--quick-high-impact-ux-wins)
4. [Track 2 — Unified Cloud Account & Discovery Architecture](#4-track-2--unified-cloud-account--discovery-architecture)
   - [4.5 Provider Spec A: DigitalOcean](#45-provider-spec-a-digitalocean-cratesprovidersdigitalocean)
   - [4.6 Provider Spec B: AWS (Pure-Rust SigV4)](#46-provider-spec-b-aws-cratesprovidersaws)
   - [4.7 Provider Spec C: GCP (Ring RS256 JWT + ADC)](#47-provider-spec-c-gcp-cratesprovidersgcp)
   - [4.8 Provider Spec D: Azure (Entra ID + ARM REST)](#48-provider-spec-d-azure-cratesprovidersazure)
5. [Track 3 — Data & Streaming Ecosystem Providers](#5-track-3--data--streaming-ecosystem-providers)
6. [Track 4 — Schema Diff, Cloud-Aware Copilot/MCP & Incident Reports](#6-track-4--schema-diff-cloud-aware-copilotmcp--incident-reports)
7. [Track 5 — Auto-Updater, Packaging, Code Signing & Distribution](#7-track-5--auto-updater-packaging-code-signing--distribution)
8. [Threat Model, Security Matrix & Privacy Guarantees](#8-threat-model-security-matrix--privacy-guarantees)
9. [Comprehensive Testing & Verification Strategy](#9-comprehensive-testing--verification-strategy)
10. [Phased Execution Roadmap, Branch Plan & Effort Estimates](#10-phased-execution-roadmap-branch-plan--effort-estimates)
11. [Risk Register, Open Design Decisions & Approval Checklist](#11-risk-register-open-design-decisions--approval-checklist)
12. [Autonomous Engineering Execution Protocol, Stop Conditions & PR Standard](#12-autonomous-engineering-execution-protocol-stop-conditions--pr-standard)

---

## 1. Current Prism Feature Inventory & Architecture Baseline

This inventory is a **historical reference** recorded on branch `test/ai-copilot-coverage` (`f6410f9`). Always re-verify the live branch, commit hash, and test results during Phase 0A.

### 1.1 Workspace Crate Matrix (17 Crates)

| # | Crate | Path | Responsibility | Verified Tests (`cargo test --workspace`) |
| ---: | --- | --- | --- | ---: |
| 1 | `prism-core` | `crates/core` | Domain models, connection profiles, `SecretStore` & keyring abstraction, capability traits, SQL guard/dialect/editing/util, ER diagram types, execution plan parsers, DataGrip/DBeaver importers, redacted query history, shared secret/PII redaction, AI config/agent DTOs | 345 unit + 4 integration |
| 2 | `prism-ui` | `crates/ui` | GPUI views, Islands layout, Explorer tree, 20+ workspace panels, 12 dialogs, Copilot UI (8 modules), theme engine (5 built-in + user JSON themes), session persistence, global `Ctrl+K` Command Palette | 690 unit |
| 3 | `prism` | `crates/app` | Desktop binary entry point, provider registration, `--demo` offline workspace, `--mcp-stdio` headless read-only MCP server mode, Windows runtime icon loader, embedded brand/service assets | 53 unit |
| 4 | `prism-ai` | `crates/ai` | Prism Copilot: OpenAI-compatible HTTP client, native Anthropic Messages API client, Gemini OpenAI-compat routing, sandboxed `claude`/`codex` CLI bridge, loopback Ollama/LM Studio detection, tool execution engine, policy/redaction, conversation history, MCP stdio server | 155 unit |
| 5 | `prism-terminal` | `crates/terminal` | Embedded PTY/ConPTY backend, private per-session temp directories (`0700` on Unix) with lease-based stale cleanup, external system terminal launcher | 23 unit |
| 6 | `prism-tunnel` | `crates/tunnel` | Pure-Rust SSH bastion tunneling (`russh 0.67.1` + `ring`), local loopback port forwarding (`127.0.0.1:0`), `known_hosts` TOFU challenge & hard-fail on key mismatch | 3 unit |
| 7 | `prism-provider-http` | `crates/providers/http` | Shared HTTP client (`reqwest 0.12.28`, `rustls` + `ring`), standard connect timeout, user agent, status/error mapping, auth helpers | 22 unit (1 doc ignored) |
| 8 | `prism-provider-postgres` | `crates/providers/postgres` | PostgreSQL SQL, server admin (roles, grants, tablespaces), `EXPLAIN`, FK/ER metadata, exact-case retry for PascalCase objects (`public.Activity`), `ServerNameOverrideVerifier` for TLS over SSH | 86 unit (27 live ignored) |
| 9 | `prism-provider-mssql` | `crates/providers/mssql` | SQL Server / MSSQL SQL, Windows Auth & SQL Auth, server/database principals, roles, linked servers, Showplan XML parsing | 61 unit (12 live ignored) |
| 10 | `prism-provider-mysql` | `crates/providers/mysql` | MySQL / MariaDB SQL (`mysql_async 0.37.1`, `default-rustls-ring`), ER diagrams, object inspection, inline cell editing, routines | 4 unit |
| 11 | `prism-provider-sqlite` | `crates/providers/sqlite` | Local file & `:memory:` SQLite (`rusqlite 0.44.0`, `bundled`), hard `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only`, `EXPLAIN QUERY PLAN`, inline cell editing | 4 unit |
| 12 | `prism-provider-mongodb` | `crates/providers/mongodb` | MongoDB (`=3.10.2` pinned for `ring`), find & aggregation pipelines, Extended JSON & table views, document CRUD, Atlas SRV & replica sets | 29 unit |
| 13 | `prism-provider-redis` | `crates/providers/redis` | Redis (`redis 1.8.5`), key scan/browser/inspector, command runner, `rediss://` TLS (`rustls` + `ring`) | 39 unit (1 ignored) |
| 14 | `prism-provider-rabbitmq` | `crates/providers/rabbitmq` | RabbitMQ Management HTTP API: vhosts, queues, exchanges, bindings, peek/publish | 24 unit (1 live ignored) |
| 15 | `prism-provider-minio` | `crates/providers/minio` | MinIO / S3-compatible object storage (`rust-s3`), bucket/prefix browser, instant filter, CSV/TSV table preview, PDF/image/text preview with zoom/pan, upload/download | 29 unit (1 live ignored) |
| 16 | `prism-provider-kubernetes` | `crates/providers/kubernetes` | Kubernetes / Rancher resources (`kube 5.3.0`), kubeconfig & API token auth, live pod logs, embedded/external terminal with isolated `KUBECONFIG` | 53 unit (1 ignored) |
| 17 | `prism-provider-jenkins` | `crates/providers/jenkins` | Jenkins folders, jobs, build history, trigger (writable only), live build console logs | 42 unit |

**Historical Reference Total (`f6410f9`):** `1,666 passed`, `0 failed`, `44 ignored` (live/doc tests). Re-verify live during Phase 0A.

### 1.2 Core Capability Traits (`crates/core/src/provider.rs`)

Prism decouples UI views and Copilot tools from concrete backends through optional capability accessors on `ConnectionProvider`:

```text
ConnectionProvider (minimal required contract)
├── id(&self) -> Uuid
├── kind(&self) -> ServiceKind
├── read_only(&self) -> bool
├── test_connection(&self) -> CoreResult<()>
├── disconnect(&self) -> CoreResult<()>
└── Optional Capability Accessors:
    ├── as_sql()       -> Option<Arc<dyn SqlProvider>>
    ├── as_sql_admin() -> Option<Arc<dyn SqlAdminProvider>>
    ├── as_document()  -> Option<Arc<dyn DocumentProvider>>
    ├── as_kv()        -> Option<Arc<dyn KeyValueProvider>>
    ├── as_queue()     -> Option<Arc<dyn QueueProvider>>
    ├── as_object()    -> Option<Arc<dyn ObjectStorageProvider>>
    ├── as_resources() -> Option<Arc<dyn ResourceProvider>>
    ├── as_logs()      -> Option<Arc<dyn LogStreamProvider>>
    └── as_cicd()      -> Option<Arc<dyn CiCdProvider>>
```

`prism-core` contains **zero** dependencies on providers, `prism-ui`, `prism-ai`, or `gpui`. This invariant is why adding cloud providers cleanly in Track 2 will not destabilize any existing UI panel.

### 1.3 Current Domain Modules (`crates/core/src/`)

| File | Current Responsibility |
| --- | --- |
| `profile.rs` | `Environment` (`Dev`, `Test`, `Prod`), `TlsMode`, `ServiceKind` (10 kinds), `AuthKind`/`AuthMethod` (5 variants), `SshTunnelConfig`/`SshAuthMethod`, `SecretKey` (profile, AI per-provider, SSH password/passphrase) |
| `storage.rs` | `ProfileStore` trait, `InMemoryProfileStore`, atomic `JsonProfileStore` (`profiles.json`, zero secrets on disk), `ProfileService` |
| `secrets.rs` | `SecretStore` trait, `KeyringSecretStore` (OS keyring), `InMemorySecretStore`, `OverlaySecretStore` |
| `redact.rs` | Shared `redact_secrets` & `is_sensitive_name` (PEM keys, URI passwords, Bearer tokens, JWTs, API keys, emails, IBANs, credit cards) used by query history, Copilot, MCP, and CLI bridge |
| `query_history.rs` | Atomic `query_history.json` (mode `0600` on Unix), mandatory redaction, 64 KiB SQL cap, 500 unpinned cap, pinned retention, opt-out toggle, saved queries |
| `sql_guard.rs` | Dialect-aware read-only validator (`Postgres`, `TSql`, `Sqlite`, `MySql`), batch splitting (`GO`), explainable checks |
| `sql_util.rs` | Identifier parsing, quoting (`Postgres`, `TSql`, `MySql`), preview `SELECT` builders |
| `sql_edit.rs` | Safe single-table inline editing (`EditBatch`, `build_update`, `key_predicate`, `compose_filter`) |
| `sql_admin.rs` | Roles, grants, principals, tablespaces, linked servers, `SecretText` redaction |
| `role_ddl.rs` | PostgreSQL role DDL generation and validation |
| `plan/` | Execution plan model + Postgres JSON & MSSQL Showplan XML parsers + bottleneck/warning analyzer |
| `diagram.rs` | ER diagram schema model (`MAX_DIAGRAM_TABLES`), relations, scopes |
| `mongo_uri.rs` | MongoDB URI parsing helpers (`mongodb://`, `mongodb+srv://`, userinfo split/inject, query params) — **note: no unified URI parser exists yet for Postgres/MySQL/Redis/MSSQL/SQLite!** |
| `import/` | Local DataGrip (`dataSources.xml`/clipboard) and DBeaver (`.dbp`/local workspace) importers with zip-bomb protections |
| `export.rs` | CSV and JSON export helpers (`write_csv`, `write_json`, `cell_to_json`) |
| `ai.rs` | `AiProviderKind` (5 kinds), backwards-compatible `AiConfig`, `AiAssistant` trait, SQL assist & log analysis DTOs |
| `agent.rs` | `AgentScope`, `AgentPolicy`, `AgentLimits`, `AgentEvent`, `ApprovalKind`, `SqlProposal`, `SavedCopilotConversation` |
| `document.rs` / `object_info.rs` / `resource.rs` / `log_level.rs` / `shell.rs` / `error.rs` | Shared domain DTOs and `CoreError` |

### 1.4 Current UI Inventory (`crates/ui/src/`)

#### Workspace Panels (`crates/ui/src/panels/`)

| Panel / Module | Purpose |
| --- | --- |
| `sql_panel.rs` + `sql_execution.rs` + `sql_completion.rs` + `sql_snippets.rs` | SQL editor with Tree-sitter highlighting, completion, snippets, multi-result tabs, `EXPLAIN`, `Prod` write confirmation, execution recording |
| `result_table.rs` + `result_edit.rs` + `result_copy.rs` + `row_preview.rs` | Virtualized tabular viewer, inline cell edits, FK link navigation, TSV/cell copy, row detail inspector |
| `object_info_view.rs` | Columns, types, PK/FK, indexes, triggers inspector |
| `plan_view.rs` + `plan_graph.rs` | Execution plan tree & graphical node view with warnings/bottlenecks |
| `diagram_panel.rs` | Interactive ER diagram view |
| `history_view.rs` | Redacted local query history modal (filter, pin, delete, clear, opt-out, insert/re-run) |
| `mongo_panel.rs` | MongoDB find/aggregation workbench, table & Extended JSON, CRUD |
| `kv_panel.rs` | Redis key scanner, inspector, command runner |
| `queue_panel.rs` | RabbitMQ queues/exchanges/bindings, peek & publish |
| `bucket_panel.rs` + `pdf_preview.rs` | MinIO/S3 browser, CSV/TSV preview, PDF/image/text preview |
| `resource_panel.rs` | Kubernetes resource browser & quick diagnostics |
| `log_panel/` | Streaming log viewer (K8s pods, Jenkins builds) with level filtering & AI root-cause |
| `k8s_terminal_panel/` | Embedded PTY/ConPTY terminal bound to isolated `KUBECONFIG` |
| `cicd_panel.rs` | Jenkins folders, jobs, build history, trigger, console logs |
| `connection_panel.rs` | Connection landing/status panel |
| `workspace_view.rs` | Main Islands shell, titlebar (with red Prism logo Copilot toggle), responsive Welcome screen (all 10 service icons, `Ctrl+K` shortcut, `flex_wrap()` cards), tab management, SSH TOFU dialog |

#### Dialogs (`crates/ui/src/dialogs/`)

1. `service_picker_dialog.rs` — Service picker grouped by category (Databases, Caches, Queues, Object Storage, Orchestration, CI/CD) + DataGrip/DBeaver import buttons.
2. `connection_dialog.rs` — Create/edit connection profile, auth modes, TLS mode, read-only toggle, collapsible SSH Tunnel card.
3. `ai_settings_dialog.rs` — 7 provider presets (`OpenAI`, `Anthropic`, `Gemini` → `gemini-3.5-flash-lite`, `Ollama`, `LM Studio`, `Claude Code CLI`, `Codex CLI`), metadata-only toggle, history toggle, keyring API key input, CLI binary override, dirty-state guard on **Test tool calling**.
4. `command_palette.rs` — Global `Ctrl+K` / `Ctrl+Shift+P` fuzzy command palette (`PaletteMatcher`).
5. `database_picker_dialog.rs` — Database/catalog switcher.
6. `datagrip_import_dialog.rs` — DataGrip XML/clipboard import preview.
7. `dbeaver_import_dialog.rs` — DBeaver `.dbp`/workspace import preview.
8. `dml_preview_dialog.rs` — Inline cell-edit DML preview & confirm.
9. `prod_query_confirm_dialog.rs` — Production write confirmation modal.
10. `principal_dialog.rs` — MSSQL server/database principal management.
11. `role_dialog.rs` — PostgreSQL role create/edit/rename/grants dialog.

#### Copilot Modules (`crates/ui/src/copilot/`)

| Module | Purpose |
| --- | --- |
| `mod.rs` | Panel orchestration, scope management, history drawer, starter prompts (red Prism logo), event subscriptions |
| `composer.rs` | Unified bordered composer card (`flex_shrink_0()`, safe `pb_3()`, `Metadata-only`/`Read-only` pill, crisp `Send`/`Stop` button, non-clipping footer) |
| `onboarding.rs` | Zero-slop onboarding card with red Prism logo + 1-click **Claude Code CLI**, **Codex CLI**, **Local Ollama**, and **Configure AI / API Key…** buttons |
| `scope_bar.rs` | Single-environment scope header, `READ-ONLY` pill, multi-source picker, CLI-aware subtitle (`Via Claude Code CLI (local sign-in)`), red Prism logo |
| `message_view.rs` | Markdown answer rendering (remote images stripped, raw HTML disabled), citation verification (`[E1]`), inline `PROD` approval cards |
| `tool_trace.rs` | GitHub Copilot-style compact collapsible tool rows (amber dot + `details ▸` collapsed by default for failures — zero giant red walls) |
| `sql_card.rs` | SQL proposal card with verification badge (`Verified` / `Unverified`), `Copy`, `Insert`, `Run` (always routes through `sql_panel` confirmation) |
| `model.rs` | UI view-state types (`CopilotEvent`, `CopilotTurn`, `PendingApproval`, `ToolStepView`) |

### 1.5 Current AI, CLI Bridge & Read-Only MCP Inventory (`crates/ai/`)

| Module | Capability |
| --- | --- |
| `client.rs` | OpenAI-compatible `/chat/completions` + SSE streaming + tool-calling probe (`HttpChatClient`, provider-scoped `SecretKey`) |
| `anthropic.rs` | Native Anthropic Messages API (`POST /v1/messages`, `x-api-key`, `anthropic-version: 2023-06-01`, message/tool translation, consecutive `tool_result` merging, SSE streaming) |
| `local_detect.rs` | Loopback-only 500 ms detector for Ollama (`127.0.0.1:11434/api/tags`) and LM Studio (`127.0.0.1:1234/v1/models`) — **implemented in `prism-ai`, NOT yet wired to a live UI dropdown!** |
| `cli_detect.rs` | Official `claude` and `codex` binary finder (`PATH` + standard install paths; Windows `.cmd` npm shims resolved to `node.exe <script.js>` directly without `cmd /c`) |
| `cli_bridge.rs` | Sandboxed subprocess runner: direct `Command::new`, minimal env allowlist, empty temp session dir (`0700`/`0600` on Unix), Claude `--strict-mcp-config --disallowedTools Bash,Edit,Write,...`, Codex `--sandbox read-only`, kill-on-cancel/drop |
| `mcp.rs` | Single-binary `prism --mcp-stdio` JSON-RPC 2.0 server exposing 9 strictly read-only tools (`prism_list_connections`, `prism_list_databases`, `prism_search_schema`, `prism_describe_table` up to 20 objects, `prism_explain_sql`, `prism_propose_sql`, `prism_query_readonly`, `prism_redis_scan_keys`, `prism_k8s_logs_tail`), constant-time token check, mandatory redaction, `never_send_row_values` enforcement, fail-closed `Prod` approvals |
| `tools/` | `sql.rs` (20-object describe limit), `mongo.rs`, `kv.rs`, `queue.rs`, `object.rs`, `k8s.rs`, `cicd.rs`, `workspace.rs` |
| `agent.rs` / `policy.rs` / `session.rs` / `history.rs` / `investigate.rs` / `render.rs` | Headless tool loop, single-env scope enforcement, SQL read-only/function allowlist, isolated `read_only = true` session cache, redacted history persistence, bounded rendering |

### 1.6 Current Build, Packaging & CI Baseline

- **TLS verification:** `./scripts/check-tls-deps.sh` (bans `openssl`, `openssl-sys`, `native-tls`, `aws-lc-rs`, `aws-lc-sys`).
- **Windows Release Build:** `cargo build --profile dist -p prism` (`lto = "thin"`, `codegen-units = 1`, `strip = true`) → `rcedit-x64.exe` stamps `crates/app/assets/prism.ico` (16–256px) + version info as PE resource `#1` → Inno Setup 6.7.3 compiles `packaging/windows/prism.iss` → `Prism-Setup-0.1.2.exe` (~22.87 MB, per-user, preserves `%APPDATA%\neutron420\prism`).
- **Cross-Platform CI Release:** `.github/workflows/release.yml` targets Windows x86_64, macOS (Apple Silicon & Intel), Linux (x86_64 & ARM64), plus `SHA256SUMS.txt`.
- **Demo Mode:** `cargo run -p prism -- --demo` with `PRISM_DEMO_VIEW` (`mongodb`, `terminal`, `logs`, `redis`, `rabbitmq`, `minio`, `jenkins`).

### 1.7 Exact Known Gaps & Pain Points Driving This Plan

| # | Gap / Pain Point | Observed Impact | Fixed By |
| ---: | --- | --- | --- |
| 1 | No unified URI parser in `connection_dialog.rs` | Users pasting `postgresql://...`, `mysql://...`, `redis://...`, or `mongodb+srv://...` must manually split host, port, user, password, db, and TLS mode (caused live friction during Neon setup) | Track 1 (§3.1) |
| 2 | `local_detect.rs` isn't wired to a live AI Model Picker dropdown | Users type model names by hand and hit deprecation 404s like `gemini-2.5-flash` | Track 1 (§3.2) |
| 3 | No 1-click MCP config export in AI Settings | Users wanting `prism --mcp-stdio` inside Claude Desktop, Cursor, or Codex CLI must hand-write JSON/TOML | Track 1 (§3.3) |
| 4 | SSH `tls_server_name` SNI override only wired in PostgreSQL | `TlsMode::VerifyFull` over SSH fails hostname check on MySQL, MSSQL, Redis, and MongoDB; **Test Connection** bypasses SSH tunnel | Track 1 (§3.4) |
| 5 | No cloud account discovery or native cloud ops | Users on AWS, GCP, Azure, and DigitalOcean still copy endpoints, kubeconfigs, and log streams out of slow browser tabs | Track 2 (§4) |
| 6 | Missing modern data engines | No ClickHouse, Kafka/Redpanda, or Elasticsearch/OpenSearch support | Track 3 (§5) |
| 7 | No Dev-vs-Prod schema diff or incident report export | Users manually compare tables/indexes across environments and screenshot Copilot investigations | Track 4 (§6) |
| 8 | No in-app auto-updater, package managers, or Authenticode signing | Manual installer downloads and Windows SmartScreen warning on unsigned builds | Track 5 (§7) |
| 9 | Minor maintenance | Unused `tempfile` dependency warning in `crates/terminal/Cargo.toml`; local Windows icon stamping lacks a single reusable script | Track 5 (§7.3) |
| 10 | Live CLI bridge flag verification pending | `claude` / `codex` CLI versions installed on user machines need automated smoke-test matrix | Track 5 (§9.4) |
| 11 | Latest `dist\Prism-Setup-0.1.2.exe` predates `f6410f9` | Rebuilt binary needed after Track 1 or to ship the `prism_k8s_logs_tail` metadata-only fix | Track 5 (§7.3) |

---

## 2. Non-Negotiable Engineering & Security Invariants

Every track in this document MUST preserve every invariant below without exception.

### 2.1 TLS & Cryptography Policy

| Rule | Rationale | Enforcement |
| --- | --- | --- |
| Use `rustls` + `ring` exclusively | Consistent, auditable pure-Rust/ring stack across Windows, macOS, Linux | `./scripts/check-tls-deps.sh` in CI and before every commit |
| Never add `openssl`, `openssl-sys`, `native-tls`, `aws-lc-rs`, `aws-lc-sys` | Eliminates C OpenSSL toolchain pain and AWS-LC licensing/build friction | CI dependency gate + PR review |
| Never add `aws-sdk-*`, `rusoto_*`, or `librdkafka` | Pulls banned crypto or massive native C libraries | Architectural rule (Track 2 & Track 3 use `prism-provider-http` or pure-Rust wire crates) |
| Never declare `reqwest` directly in provider crates | Prevents feature drift or accidental `0.13` upgrade (`aws-lc-rs`) | Depend solely on `prism-provider-http` |
| Keep `mongodb = "=3.10.2"` pinned | MongoDB 3.11+ switches `rustls-tls` to `aws-lc-rs` | `Cargo.toml` / `Cargo.lock` |
| Cloud signing uses already-locked crates | `hmac 0.12.1`, `sha2 0.10.9`, `hex 0.4.3`, `base64 0.22.1`, `ring 0.17.14`, `url 2.5.9` are already present | Zero new crypto supply chain risk |

### 2.2 Secret Handling & Privacy Policy

1. **Keyring-only secrets:** Passwords, API tokens, AWS secret access keys, AWS session tokens, GCP service-account private keys, Azure client secrets, and DigitalOcean PATs live **strictly** in `SecretStore` (OS keyring) — **never** in `profiles.json`, `ai_settings.json`, `query_history.json`, logs, crash dumps, clipboard (unless user explicitly clicks Copy), or `Debug` output.
2. **External credential files are read-only:** When referencing `~/.aws/credentials`, `~/.aws/config`, `~/.kube/config`, or GCP ADC (`application_default_credentials.json`), Prism **reads lazily at connect/discovery time** and **never copies secret contents** into Prism's config directory.
3. **Mandatory redaction:** Every outbound AI payload, MCP response, query history record, CLI stderr message, incident report, and diagnostic export passes through `prism_core::redact::redact_secrets`.
4. **No consumer OAuth harvesting:** Prism never prompts for, reads, caches, or proxies consumer `claude.ai`, `chatgpt.com`, or browser session cookies/OAuth tokens.

### 2.3 Safety & Environment Scoping

1. **Hard `read_only` guarantee:** Enforced in UI controls, `sql_guard`, driver/API layer (read-only flags + omitting write HTTP calls when `read_only == true`), and isolated Copilot/MCP sessions (`profile.read_only = true` forced unconditionally).
2. **`Environment::Prod` defaults & gates:** Any imported cloud `Prod` resource (RDS marked production, EKS prod cluster, prod DB) defaults to `read_only = true` and `Environment::Prod`. Data/log probes in Copilot require explicit per-call approval; headless MCP fails closed (`ApprovalDecision::Deny`).
3. **Single-environment Copilot scope:** Every Copilot/MCP run sees aliases strictly inside one `Environment`. Cloud discovery does **not** weaken environment separation.

### 2.4 `AGENTS.md` "Ask First" Changes Flagged in This Plan

Before implementing the items below, explicit maintainer approval is required:

| Change | Where | Why Approval Required |
| --- | --- | --- |
| New public trait `CloudAccountProvider` & `as_cloud()` accessor on `ConnectionProvider` | `crates/core/src/provider.rs`, `crates/core/src/cloud.rs` | Public trait change in `prism-core` |
| New `ServiceKind` variants (`Aws`, `Gcp`, `Azure`, `DigitalOcean`, `ClickHouse`, `Kafka`, `OpenSearch`) | `crates/core/src/profile.rs` | Enum expansion affects exhaustive matches across workspace |
| New `AuthMethod` variants (`CloudAccessKey`, `ServiceAccountFile`, `OAuthClientCredentials`, `AwsProfile`) | `crates/core/src/profile.rs` | Enum expansion affects serialization & importers |
| Any new workspace crate dependency (e.g., `url`, `sha2`, `hmac` promoted to `[workspace.dependencies]`, or pure-Rust Kafka client) | Root `Cargo.toml` | Workspace dependency change (note: `url`, `sha2`, `hmac`, `hex`, `base64`, `ring` are already in `Cargo.lock`!) |
| Any `unsafe` block | Anywhere | **None planned anywhere in Tracks 1–5** |
| Cutting a `v*` release tag | Git tags | Release boundary |

---
## 3. Track 1 — Quick High-Impact UX Wins

Track 1 requires **zero** new cloud SDKs, **zero** breaking changes to `prism-core` traits, and immediately eliminates the top daily-use friction points observed during live testing.

### 3.1 Universal Connection URI Parser & Paste-to-Fill

#### 3.1.1 Problem & Goal

Today, [crates/core/src/mongo_uri.rs](../crates/core/src/mongo_uri.rs) parses MongoDB URIs only. Users copying a connection string from Neon, Supabase, Railway, Render, PlanetScale, Upstash, Aiven, AWS RDS, Azure SQL, or DigitalOcean into [connection_dialog.rs](../crates/ui/src/dialogs/connection_dialog.rs) must manually split scheme, host, port, username, password, database, and TLS parameters.

Goal: Add a single, pure, zero-network, secret-safe parser in `crates/core/src/conn_uri.rs` that accepts any supported URI and auto-populates `ConnectionDialogView` in one click — **without ever logging or persisting the raw URI or password**.

#### 3.1.2 Files to Add / Modify

| Action | File | Responsibility |
| --- | --- | --- |
| **Add** | `crates/core/src/conn_uri.rs` | `ParsedConnectionUri`, `UriParseError`, `parse_connection_uri(raw: &str)`, scheme dispatch, percent-decoding, query param extraction, custom redacting `Debug` impl |
| **Edit** | `crates/core/src/lib.rs` | Re-export `ParsedConnectionUri`, `UriParseError`, `parse_connection_uri` |
| **Edit** | `crates/core/src/mongo_uri.rs` | Reuse shared percent-decoding / authority helpers where sensible (zero behavior regression on existing tests) |
| **Edit** | `crates/ui/src/dialogs/connection_dialog.rs` | Add collapsible **Paste Connection URI** bar at top of dialog + **Fill from URI** button + inline error banner + auto-clear input after successful fill so the pasted secret does not sit in plaintext on screen |
| **Edit** | `crates/ui/src/dialogs/service_picker_dialog.rs` | Optional quick entry **"Paste URI…"** that detects `ServiceKind` automatically and opens `ConnectionDialogView` pre-filled! |

#### 3.1.3 Supported Schemes & Exact Mapping Matrix

| Scheme(s) | `ServiceKind` | Default Port | Default `TlsMode` | Query Parameter Mappings |
| --- | --- | ---: | --- | --- |
| `postgres://`, `postgresql://` | `Postgres` | `5432` | `Prefer` | `sslmode=disable\|prefer\|require\|verify-ca\|verify-full`, `channel_binding` (noted as info badge), `dbname`/`database`, `options`, `read_only=true` |
| `mysql://`, `mariadb://` | `MySql` | `3306` | `Prefer` | `ssl-mode=DISABLED\|PREFERRED\|REQUIRED\|VERIFY_CA\|VERIFY_IDENTITY`, `ssl=true`, `tls=true\|skip-verify\|preferred\|false` |
| `mssql://`, `sqlserver://` | `Mssql` | `1433` | `Prefer` | `encrypt=true\|false`, `trustServerCertificate=true\|false`, `database`, `integratedSecurity=true` (`WindowsAuth`) |
| `redis://` | `Redis` | `6379` | `Disable` | Path `/0`..`/15` → database index; empty username allowed (ACL password-only) |
| `rediss://` | `Redis` | `6379` | `VerifyFull` | `insecure=true` / `ssl_cert_reqs=none` → `Require`; path `/<db>` → database index |
| `mongodb://`, `mongodb+srv://` | `MongoDb` | `27017` (none for SRV) | `VerifyFull` (SRV) / `Prefer` | Delegates to `mongo_uri.rs` (`tls`, `ssl`, `authSource`, `replicaSet`, `directConnection`) |
| `sqlite://`, `file:` | `Sqlite` | `None` | Ignored | `:memory:` or normalized local OS path (`sqlite:///C:/db/app.sqlite` → `C:\db\app.sqlite` on Windows); `mode=ro` → `read_only = true` |
| `s3://`, `minio://` | `Minio` | `443` / `9000` | `VerifyFull` (`https`) | **Only if compatible with the existing profile model.** Bucket from host/path, `region`, `endpoint`, `insecure=true` |

#### 3.1.4 Rust Interface Specification (`crates/core/src/conn_uri.rs`)

```rust
//! Universal, zero-network, secret-redacting connection URI parser.
//!
//! Never prints passwords or raw URIs in `Debug`, `Display`, or error messages.

use crate::profile::{Environment, ServiceKind, TlsMode};

/// Parsed fields returned to `ConnectionDialogView` for one-click form population.
///
/// Custom [`std::fmt::Debug`] redacts `password` unconditionally.
#[derive(Clone, PartialEq, Eq)]
pub struct ParsedConnectionUri {
    pub kind: ServiceKind,
    pub suggested_name: String,
    pub suggested_environment: Option<Environment>,
    pub host: String,
    pub port: Option<u16>,
    pub database: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub local_file_path: Option<String>,
    pub tls_mode: TlsMode,
    pub windows_auth: bool,
    pub read_only_hint: bool,
    /// Preserved non-secret driver notices (for example `channel_binding=require`).
    pub notices: Vec<String>,
    /// Original MongoDB URI when scheme is `mongodb://` or `mongodb+srv://`
    /// (with userinfo stripped before storage in any log/profile hint).
    pub warnings: Vec<String>,
}

impl std::fmt::Debug for ParsedConnectionUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedConnectionUri")
            .field("kind", &self.kind)
            .field("suggested_name", &self.suggested_name)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("local_file_path", &self.local_file_path)
            .field("tls_mode", &self.tls_mode)
            .field("read_only_hint", &self.read_only_hint)
            .field("notices", &self.notices)
            .finish()
    }
}

/// Safe parse failure message guaranteed never to echo password bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UriParseError {
    #[error("Connection URI must not be empty.")]
    Empty,
    #[error("Unsupported URI scheme `{0}`. Supported: postgres, mysql, mssql, redis, rediss, mongodb, sqlite.")]
    UnsupportedScheme(String),
    #[error("URI is missing a host name.")]
    MissingHost,
    #[error("Invalid port number in URI (expected 1..=65535).")]
    InvalidPort,
    #[error("Invalid percent-encoding in URI credentials or path.")]
    InvalidEncoding,
    #[error("Malformed connection URI structure.")]
    Malformed,
}
```

#### 3.1.5 Handling Real-World Quirks

1. **Passwords containing `@`, `#`, `/`, `?`, `%`, or `:`:**
   - First try RFC 3986 strict parsing with `url::Url::parse`.
   - When strict parsing rejects an unencoded `@` inside the password (extremely common in pasted Neon/Supabase/RDS strings), split authority at the **last** `@` rather than the first `@`, matching `mongo_uri::split_userinfo`.
   - Percent-decode username and password exactly once; reject malformed `%ZZ` sequences with `UriParseError::InvalidEncoding`.
2. **Environment auto-suggestion (safe default bias):**
   - Host contains `.prod.`, `-prod`, `production`, or `rds.amazonaws.com` + `prod` → suggest `Environment::Prod` + `read_only_hint = true`.
   - Host contains `staging`, `stage`, `qa`, `-test`, `.test.` → suggest `Environment::Test`.
   - Otherwise keep dialog's current selection (default `Dev`).
3. **Provider-specific TLS hints:**
   - Neon (`*.neon.tech`): default `sslmode=require` → map to `TlsMode::VerifyFull` when cert validates cleanly (show notice: `"TLS Verify Full selected (switch to Require if using a custom CA)"`).
   - PlanetScale (`*.psdb.cloud`), Aiven (`*.aivencloud.com`), Upstash (`*.upstash.io`): map to `TlsMode::VerifyFull`.
   - `channel_binding=require`: append notice `"channel_binding=require noted; Prism uses tokio-postgres over rustls TLS + SCRAM."` so the user is never surprised.
4. **Windows SQLite paths:**
   - `sqlite:///C:/Users/dev/app.db` → strip leading `/` before drive letter `C:/` → `C:\Users\dev\app.db`.
   - `sqlite:///:memory:` → `:memory:`.
5. **Security on paste:**
   - The URI input field in `connection_dialog.rs` uses `.masked(true).mask_toggle()` by default so screen-shares never leak passwords.
   - Immediately after clicking **Fill**, the dialog clears the raw URI input buffer and moves the password into the masked Password field (which writes strictly to OS keyring on Save).

#### 3.1.6 Connection Dialog Wireframe

```text
┌──────────────────────────────────────────────────────────────────────┐
│ New Connection · PostgreSQL                                      [×] │
├──────────────────────────────────────────────────────────────────────┤
│ Paste Connection URI (auto-fills form & clears secret)               │
│ ┌───────────────────────────────────────────────────────┐ ┌────────┐ │
│ │ ••••••••••••••••••••••••••••••••••••••••••••••••  [👁]│ │  Fill  │ │
│ └───────────────────────────────────────────────────────┘ └────────┘ │
│ ℹ Filled from URI · TLS Verify Full · channel_binding noted          │
├──────────────────────────────────────────────────────────────────────┤
│ Name        [ neon-pooler                       ]  Env [ PROD ▾ ]    │
│ Host        [ ep-example-pooler.us-east-2.aws.neon.tech ] Port [ 5432 ] │
│ Database    [ neondb                            ]  TLS  [ Verify ▾ ] │
│ Username    [ neondb_owner                      ]                    │
│ Password    [ ••••••••••••••••••••          [👁]]                    │
│ [✓] Read-only mode (recommended for Prod)                            │
└──────────────────────────────────────────────────────────────────────┘
```

#### 3.1.7 Test Cases (`crates/core/src/conn_uri.rs`)

- Postgres Neon URI with `sslmode=require&channel_binding=require` (no password leaked in `Debug`).
- Postgres password containing percent-encoded `@`, `:`, `#`, `%2F`, and raw unencoded `@` fallback.
- MySQL `ssl-mode=VERIFY_IDENTITY`, `mariadb://` default port `3306`.
- MSSQL `encrypt=true&trustServerCertificate=false` and `integratedSecurity=true`.
- Redis `redis://:secret@host:6379/2` (empty username) and `rediss://default:secret@host:6380/0`.
- MongoDB `mongodb+srv://user:pass@cluster0.xyz.mongodb.net/shop?retryWrites=true`.
- SQLite `sqlite:///:memory:`, `sqlite:///tmp/test.db`, Windows `sqlite:///C:/data/test.db`, `mode=ro`.
- Invalid schemes (`ftp://`), invalid port (`:99999`), empty string, malformed `%ZZ` encoding — verify none of the error strings contain the test password!
- Headless GPUI test in `connection_dialog.rs`: paste URI → click Fill → assert all fields populated, `uri_input` cleared, `password` field set, `Debug` redacted.

---

### 3.2 Live AI Model Picker Dropdown (`/models` Fetcher)

#### 3.2.1 Problem & Goal

In live testing, clicking the **Gemini** preset previously filled `gemini-2.5-flash`, which Google had deprecated for new users (HTTP 404). Even after updating the preset to `gemini-3.5-flash-lite`, cloud providers continuously deprecate and rename models.

Goal: Add a **Refresh Models** button + searchable dropdown directly inside `AiSettingsDialogView` that fetches live available models from the active provider endpoint (using the saved keyring key or keyless localhost), filters out non-chat/embedding models, sorts recommended models first, and keeps manual typing as a fallback.

#### 3.2.2 Files to Add / Modify

| Action | File | Responsibility |
| --- | --- | --- |
| **Add** | `crates/ai/src/model_list.rs` | `ModelOption`, `fetch_models(provider, endpoint_url, secrets, cancel)`, provider-specific parsers, chat-model filters, deprecation sorting |
| **Edit** | `crates/ai/src/lib.rs` | Export `pub mod model_list;` |
| **Edit** | `crates/core/src/ai.rs` | **Do not modify `AiAssistant` public trait without explicit maintainer approval.** Default path: expose model listing through an independent service/callback wired in `crates/app/src/main.rs` into `AppServices` so `AiAssistant` remains untouched! |
| **Edit** | `crates/ui/src/dialogs/ai_settings_dialog.rs` | Add **Refresh** button next to Model input, inline selectable model chip/popover list, spinner, error fallback, and preserve dirty-state guard on **Test tool calling** |

#### 3.2.3 Provider Endpoint & Parsing Matrix

| Provider | HTTP Request | Auth Header | Response JSON Path | Filter Rules |
| --- | --- | --- | --- | --- |
| **OpenAI-compatible** (OpenAI, Azure, Groq, OpenRouter, LiteLLM, vLLM) | `GET {endpoint}/models` | `Authorization: Bearer <key>` (omitted on anonymous loopback) | `data[].id` | Exclude ids containing `embedding`, `whisper`, `tts`, `dall-e`, `moderation`, `realtime`, `audio`, `transcribe` |
| **Gemini** (`v1beta/openai`) | `GET {endpoint}/models` | `Authorization: Bearer <key>` | `data[].id` (strip leading `models/` prefix if present!) | Exclude `embedding`, `imagen`, `veo`, `aqa`; prioritize `flash-lite`, `flash`, `pro` |
| **Anthropic** (`v1`) | `GET {endpoint}/models` | `x-api-key: <key>`, `anthropic-version: 2023-06-01` | `data[].id` (+ optional `display_name`) | Keep all returned Claude chat models, sorted newest-first |
| **Ollama** (`127.0.0.1:11434`) | `GET http://127.0.0.1:11434/api/tags` | None | `models[].name` | Reuse `local_detect::parse_ollama_tags` |
| **LM Studio** (`127.0.0.1:1234`) | `GET http://127.0.0.1:1234/v1/models` | None | `data[].id` | Reuse `local_detect::parse_openai_models` |
| **Claude Code CLI / Codex CLI** | N/A | N/A | Static options: `default` (CLI-managed) | Hide Refresh button; explain CLI uses its own active model |

#### 3.2.4 Reliability & Safety Rules

- Strict **5-second** timeout (`MODEL_LIST_TIMEOUT = Duration::from_secs(5)`), cancellable via `CancellationToken`.
- Never blocks the UI thread (`runtime::spawn_io`).
- If the endpoint returns `404` or `403` (some corporate gateways disable `/models`), show a calm muted hint `"Endpoint does not expose /models — enter model name manually."` instead of an alarming error.
- Never caches API keys; strips credentials from any error message via `redact_secrets`.
- Fixes the `gemini-2.5-flash` surprise permanently: if the typed model is absent from the live `/models` list, show a subtle amber inline note `"Model not listed by this endpoint — it may be deprecated or unavailable."`

#### 3.2.5 Also Fix `Test tool calling` Dirty-State UX

Today (`ai_settings_dialog.rs`), clicking **Test tool calling** with unsaved edits reports `"Unsaved changes — click Save first..."`. Keep that safety check by default, **and** add an optional **"Save & Test"** primary flow once a model is picked from the dropdown so first-time setup takes literally 3 clicks: **Select Provider → Pick Model → Save & Test**.

---

### 3.3 One-Click "Copy MCP Config" Generator

#### 3.3.1 Problem & Goal

Prism already ships a single-binary, strictly read-only MCP server (`prism --mcp-stdio`). External AI clients (Claude Desktop, Claude Code CLI, Cursor, Codex CLI, VS Code Copilot MCP) can connect directly to Prism's scoped read-only tools — **but today users must write the JSON/TOML config manually**, and Windows backslash escaping trips people up constantly.

Goal: Add a **Copy MCP Config** section in `AiSettingsDialogView` (plus a command in `Ctrl+K` Command Palette: `"Copy MCP config for Claude Desktop / Cursor / Codex"`) that generates valid, OS-escaped, **metadata-only, single-environment** MCP configuration snippets.

#### 3.3.2 Files to Add / Modify

| Action | File | Responsibility |
| --- | --- | --- |
| **Add** | `crates/core/src/mcp_config.rs` | `McpClientTarget` enum (`ClaudeDesktop`, `ClaudeCode`, `Cursor`, `CodexCli`, `VsCode`), `render_mcp_config(target, exe_path, env) -> McpSnippet`, safe JSON/TOML escaping, config file location hint per OS |
| **Edit** | `crates/core/src/lib.rs` | Re-export `McpClientTarget`, `McpSnippet`, `render_mcp_config` |
| **Edit** | `crates/ui/src/dialogs/ai_settings_dialog.rs` | Add collapsible **External MCP Clients** card: Environment selector (`Dev` / `Test` / `Prod`), client tabs, mono preview box, **Copy** button with `"Copied!"` toast |
| **Edit** | `crates/ui/src/dialogs/command_palette.rs` | Add `"Copy MCP config (Dev)"` command |

#### 3.3.3 Exact Generated Snippets

**Claude Desktop / Cursor (`claude_desktop_config.json` / `.cursor/mcp.json`):**

```json
{
  "mcpServers": {
    "prism-dev": {
      "command": "C:\\Program Files\\Prism\\prism.exe",
      "args": ["--mcp-stdio", "--env", "dev"]
    }
  }
}
```

**VS Code (`.vscode/mcp.json`):**

```json
{
  "servers": {
    "prism-dev": {
      "type": "stdio",
      "command": "C:\\Program Files\\Prism\\prism.exe",
      "args": ["--mcp-stdio", "--env", "dev"]
    }
  }
}
```

**Claude Code CLI (terminal one-liner):**

```sh
claude mcp add prism-dev -- "C:\Program Files\Prism\prism.exe" --mcp-stdio --env dev
```

**Codex CLI (`~/.codex/config.toml`):**

```toml
[mcp_servers.prism_dev]
command = "C:\\Program Files\\Prism\\prism.exe"
args = ["--mcp-stdio", "--env", "dev"]
```

> [!NOTE]
> Generated configs always pass `--env <dev|test|prod>` explicitly and never embed passwords, API keys, or session tokens. Standalone `--mcp-stdio` always runs with `never_send_row_values = true`, forced `read_only = true`, and fail-closed `Prod` approvals.

#### 3.3.4 Edge Cases & Tests

- Windows paths with spaces (`C:\Users\R.K Singh\AppData\Local\Programs\Prism\prism.exe`) properly escaped in both JSON (`\\` via `serde_json`) and TOML.
- macOS `/Applications/Prism.app/Contents/MacOS/prism` and Linux `/usr/bin/prism`.
- `Prod` selection shows an explicit reminder badge: `"Prod MCP is metadata-only & fails closed on row/log reads."`
- Rejects paths containing control characters (`\r`, `\n`, `\0`).

---

### 3.4 SSH Tunnel `tls_server_name` Parity & Tunneled Test Connection

#### 3.4.1 Exact Current State

`crates/tunnel` (`russh 0.67.1` + `ring`) and `SshTunnelConfig` already work with `known_hosts` TOFU verification and loopback forwarding (`127.0.0.1:0`). However, today:

1. **PostgreSQL** (`crates/providers/postgres/src/tls.rs`) implements `ServerNameOverrideVerifier` so `TlsMode::VerifyFull` validates the remote DB's real hostname certificate even when TCP connects to `127.0.0.1:<local_port>`.
2. **MySQL**, **MSSQL**, **Redis**, and **MongoDB** do **not** yet apply `tls_server_name` override when tunneled via SSH — causing `VerifyFull` certificate mismatch errors (`certificate valid for db.prod.internal, not 127.0.0.1`).
3. **`ConnectionDialogView`'s Test Connection button** currently tests direct TCP instead of opening a temporary SSH tunnel when `ssh_tunnel.enabled == true`.

#### 3.4.2 Modifications Required

| File | Exact Change |
| --- | --- |
| `crates/providers/mysql/src/config.rs` & `provider.rs` | When `profile.tls_server_name` is `Some(sni)`, set `SslOpts::with_root_cert_path` + disable IP-literal hostname check mismatch by passing the effective `ServerName` / `skip_domain_validation(false)` against the real SNI host via `mysql_async` TLS connector options (verify `mysql_async 0.37.1` exposes custom domain or `rustls::ClientConfig` hook; if not, wrap stream via `tokio_rustls` + shared `ServerNameOverrideVerifier`). |
| `crates/providers/mssql/src/provider.rs` | Apply `profile.tls_server_name` as the TLS server name passed to `tiberius::Config::host(...)` / `rustls` connector when connecting over `127.0.0.1:<local_port>`. |
| `crates/providers/redis/src/config.rs` & `provider.rs` | Ensure `rediss://` over SSH uses `profile.tls_server_name` for `rustls::pki_types::ServerName` SNI and certificate hostname verification instead of `127.0.0.1`. |
| `crates/providers/mongodb/src/config.rs` | Document direct-host SSH caveat clearly (replica sets advertise internal member hostnames); apply `tls_server_name` override for standalone / `directConnection=true` connections where supported by `mongodb 3.10.2`. |
| `crates/ui/src/dialogs/connection_dialog.rs` | Update **Test Connection** handler: when `draft.ssh_tunnel.enabled`, spin up an ephemeral `prism_tunnel::SshTunnel` inside `spawn_io`, run TOFU prompt on `SshHostKeyUnknown` (reusing workspace dialog helper!), test the provider through `127.0.0.1:<local_port>`, then drop/close the tunnel unconditionally even on error/cancel. |
| `crates/core/src/import/datagrip.rs` & `dbeaver.rs` | Follow-up: import SSH bastion host/port/user/key path (never copying private key bytes or passwords!). |

---

### 3.5 Everyday SQL & Data Ergonomics (Phase 1D)

1. **Workspace Tab & Editor Buffer Persistence:** Persist open SQL editor contents (non-empty unsaved tabs capped at 256 KiB each, scrubbed via `redact_secrets` only on export, stored locally mode `0600`) across app restarts in `session.json` sidecar files.
2. **Saved Queries Folders & Tags:** Extend [query_history.rs](../crates/core/src/query_history.rs) `SavedQuery` with `#[serde(default)] folder: Option<String>` and `tags: Vec<String>`, plus folder filter chips in `history_view.rs` and `Ctrl+K` quick-run entries.
3. **ER Diagram Export:** Add **Export PNG / SVG / Mermaid** buttons to [diagram_panel.rs](../crates/ui/src/panels/diagram_panel.rs) (pure Rust Mermaid generator in `crates/core/src/diagram.rs` — zero dependencies!).
4. **CSV / JSON Table Export & Safe CSV Import Preview:** Build streaming CSV/JSON export dialog over `crates/core/src/export.rs` + safe read-only preview/DDL-copy generator for CSV imports (never auto-executes writes on `Prod`).
5. **Command Palette Quick Actions:** Add `"Open Demo Mode info"`, `"Copy MCP config"`, `"Import from URI"`, `"Export ER diagram as Mermaid"`, `"Switch AI Provider"`.

---

## 4. Track 2 — Unified Cloud Account & Discovery Architecture

### 4.1 Design Philosophy: "Discovery + Live Ops", Not a Slow Browser Clone

AWS, GCP, Azure, and DigitalOcean web consoles have thousands of configuration screens. Nobody wants Prism to duplicate IAM policy editors or VPC subnet tables.

What developers and SREs **actually** do 20 times a day:

1. **Find** a database, Redis cache, Kubernetes cluster, S3 bucket, queue, VM/bastion, or log group across regions/projects.
2. **Connect** to it immediately inside their real SQL/Redis/K8s/S3/SSH/Logs workbench.
3. **Tail logs** and ask **Prism Copilot** *"why is this service failing?"* without leaving their desktop app.
4. **Keep Prod safe** (read-only by default, zero credentials leaked to disk or AI).

```mermaid
flowchart TB
    User["User (Cloud Account Credentials in OS Keyring or Read-Only Local Config)"]
    Wizard["Cloud Discovery Wizard UI (crates/ui/src/dialogs/cloud_import_dialog.rs)"]
    CloudTrait["CloudAccountProvider Trait (crates/core/src/cloud.rs)"]
    Http["prism-provider-http (reqwest 0.12 + rustls + ring ONLY)"]

    subgraph CloudCrates["Lightweight REST Cloud Provider Crates (ZERO aws-sdk-*, ZERO aws-lc-rs)"]
        DO["prism-provider-digitalocean\nBearer PAT · api.digitalocean.com/v2"]
        AWS["prism-provider-aws\nPure-Rust SigV4 (hmac+sha2)\nRDS · ElastiCache · EKS · EC2 · S3 · SQS · CW Logs · Lambda"]
        GCP["prism-provider-gcp\nRing RS256 JWT / ADC\nCloud SQL · GKE · GCS · Pub/Sub · Logging · GCE"]
        AZ["prism-provider-azure\nEntra ID OAuth2 · ARM REST\nAzure SQL/PG/MySQL · AKS · Blob · Service Bus · Monitor"]
    end

    subgraph ExistingPrism["Reused Existing Prism Workbenches"]
        PG["Postgres / MySQL / MSSQL Providers"]
        RD["Redis Provider"]
        K8S["Kubernetes Provider + Terminal"]
        S3["MinIO / S3 Object Provider"]
        LOG["LogPanel + AI Root-Cause Analysis"]
        SSH["prism-tunnel SSH Bastion"]
        AI["Prism Copilot & Read-Only MCP"]
    end

    User --> Wizard
    Wizard --> CloudTrait
    CloudTrait --> DO & AWS & GCP & AZ
    DO & AWS & GCP & AZ --> Http
    DO & AWS & GCP & AZ -->|"1-Click Import Profiles (Prod = read-only)"| PG & RD & K8S & S3 & SSH
    AWS & GCP & AZ -->|"Stream directly via LogStreamProvider"| LOG
    ExistingPrism --> AI
```

### 4.2 New Additive `prism-core` Contracts (`crates/core/src/cloud.rs`)

> [!IMPORTANT]
> **Approval Gate:** Per `AGENTS.md`, introducing `CloudAccountProvider` and `as_cloud()` on `ConnectionProvider` is a public trait addition in `prism-core` and must be confirmed before coding Track 2.

```rust
//! Cloud account identity, resource discovery, kubeconfig retrieval, and import mapping.
//!
//! Zero HTTP, cloud SDK, or UI dependencies live here.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::CoreResult;
use crate::profile::{ConnectionProfile, Environment, ServiceKind};

/// Supported cloud vendors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudVendor {
    Aws,
    Gcp,
    Azure,
    DigitalOcean,
}

impl CloudVendor {
    pub const ALL: [Self; 4] = [Self::DigitalOcean, Self::Aws, Self::Gcp, Self::Azure];

    pub fn label(self) -> &'static str {
        match self {
            Self::Aws => "AWS",
            Self::Gcp => "Google Cloud (GCP)",
            Self::Azure => "Microsoft Azure",
            Self::DigitalOcean => "DigitalOcean",
        }
    }
}

/// Verified non-secret identity of a connected cloud account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudAccountIdentity {
    pub vendor: CloudVendor,
    /// Account number (AWS), project ID (GCP), subscription ID (Azure), or team/email (DO).
    pub account_id: String,
    pub display_name: String,
    /// Principal ARN, service-account email, or token owner handle (never a secret).
    pub principal: Option<String>,
    /// Regions / locations currently enabled or scanned.
    pub regions: Vec<String>,
}

/// Normalized category of a discovered cloud resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudResourceKind {
    ManagedPostgres,
    ManagedMySql,
    ManagedMssql,
    ManagedMongoDb,
    ManagedRedis,
    KubernetesCluster,
    ObjectBucket,
    MessageQueue,
    LogGroup,
    VirtualMachine,
    ServerlessFunction,
    AppPlatformService,
}

impl CloudResourceKind {
    /// Target Prism [`ServiceKind`] when this resource can be imported as a direct connection.
    pub fn importable_service_kind(self) -> Option<ServiceKind> {
        match self {
            Self::ManagedPostgres => Some(ServiceKind::Postgres),
            Self::ManagedMySql => Some(ServiceKind::MySql),
            Self::ManagedMssql => Some(ServiceKind::Mssql),
            Self::ManagedMongoDb => Some(ServiceKind::MongoDb),
            Self::ManagedRedis => Some(ServiceKind::Redis),
            Self::KubernetesCluster => Some(ServiceKind::Kubernetes),
            Self::ObjectBucket => Some(ServiceKind::Minio),
            _ => None,
        }
    }
}

/// Non-secret metadata for one discovered cloud resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredResource {
    /// Vendor-stable resource ID (ARN, selfLink, ARM ID, DO UUID).
    pub id: String,
    pub vendor: CloudVendor,
    pub kind: CloudResourceKind,
    pub name: String,
    pub region: String,
    pub status: String,
    /// Public/private endpoint host (if exposed and non-secret).
    pub endpoint_host: Option<String>,
    pub port: Option<u16>,
    pub engine_version: Option<String>,
    /// Default database name when reported by control plane.
    pub default_database: Option<String>,
    /// Non-secret tags (environment classification hints, owner, team).
    pub tags: Vec<(String, String)>,
    /// Best-effort environment classification (`Prod` biased whenever ambiguous/tagged prod).
    pub suggested_environment: Environment,
    /// Whether this resource supports 1-click import into Prism Explorer.
    pub importable: bool,
    /// Extra human-readable detail shown in inspector (`db.t4g.medium`, `2 nodes`, etc.).
    pub summary: String,
}

/// Filter passed to [`CloudAccountProvider::discover`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryFilter {
    /// Restrict scan to these regions; empty scans provider's configured default set.
    pub regions: Vec<String>,
    /// Restrict scan to these resource kinds; empty scans all supported kinds.
    pub kinds: Vec<CloudResourceKind>,
    /// Optional case-insensitive substring match against name/id/tags.
    pub query: Option<String>,
}

/// Partial-success discovery result (one denied IAM region never hides healthy regions).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryReport {
    pub resources: Vec<DiscoveredResource>,
    /// Non-fatal per-region or per-service warnings (e.g. `ec2:DescribeInstances AccessDenied in eu-west-1`).
    pub warnings: Vec<String>,
}

/// Draft connection profile produced from a discovered resource, ready for user review.
///
/// Never contains secrets — the user supplies credentials or accepts IAM/kubeconfig auth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudImportDraft {
    pub source_resource_id: String,
    pub profile: ConnectionProfile,
    /// Optional kubeconfig payload to write into a private `0600` file ONLY after user clicks Import.
    pub kubeconfig_yaml: Option<String>,
    /// Human-readable follow-up notes (e.g. `"Enable VPC SSH tunnel if endpoint is private"`).
    pub notes: Vec<String>,
}

/// Optional capability implemented by cloud account providers (`AWS`, `GCP`, `Azure`, `DigitalOcean`).
#[async_trait]
pub trait CloudAccountProvider: Send + Sync + 'static {
    fn vendor(&self) -> CloudVendor;

    /// Verifies credentials and returns the non-secret account identity.
    async fn identity(&self) -> CoreResult<CloudAccountIdentity>;

    /// Lists available regions/locations for this vendor/account.
    async fn list_regions(&self) -> CoreResult<Vec<String>>;

    /// Discovers resources matching `filter`. Must return partial results + warnings on
    /// per-region permission errors instead of aborting the whole scan.
    async fn discover(&self, filter: &DiscoveryFilter) -> CoreResult<DiscoveryReport>;

    /// Builds a reviewable [`CloudImportDraft`] for a discovered resource.
    ///
    /// Must always default `Prod`-tagged resources to `Environment::Prod` and `read_only = true`.
    async fn build_import_draft(
        &self,
        resource: &DiscoveredResource,
        target_env: Environment,
    ) -> CoreResult<CloudImportDraft>;

    /// Fetches a short-lived or read-only kubeconfig for a discovered Kubernetes cluster.
    async fn fetch_kubeconfig(&self, _resource_id: &str) -> CoreResult<String> {
        Err(crate::error::CoreError::Unsupported(
            "kubeconfig fetch is not supported by this cloud provider",
        ))
    }

    /// Returns a parent profile id link when importing resources under a cloud account.
    fn account_profile_id(&self) -> Uuid;
}
```

#### Keyring Secret Key Extensions (`crates/core/src/profile.rs`)

Add clean namespaced helpers — **zero** secret material stored in `profiles.json`:

```rust
impl SecretKey {
    /// AWS secret access key (`cloud_aws_secret:<id>`).
    pub fn for_cloud_secret(id: Uuid) -> Self {
        Self(format!("cloud_secret:{id}"))
    }

    /// Optional temporary session token (STS / SSO) (`cloud_session:<id>`).
    pub fn for_cloud_session_token(id: Uuid) -> Self {
        Self(format!("cloud_session:{id}"))
    }

    /// Optional passphrase or secondary credential (`cloud_extra:<id>`).
    pub fn for_cloud_extra(id: Uuid) -> Self {
        Self(format!("cloud_extra:{id}"))
    }
}
```

### 4.3 `ServiceKind` & `AuthMethod` Additive Extensions

In `crates/core/src/profile.rs` (exhaustive match review across `prism-core`, `prism-ui`, `prism-ai`, `prism-app`):

- **New `ServiceKind` variants (Track 2):**
  - `DigitalOcean`
  - `Aws`
  - `Gcp`
  - `Azure`
- **New `AuthMethod` variants (all secret fields hold `SecretKey` references ONLY):**
  - `CloudAccessKey { access_key_id: String, region: String, secret_key: SecretKey, session_token_key: Option<SecretKey> }` (AWS static/temp keys; `access_key_id` is not secret, `secret_key` lives in keyring).
  - `AwsProfile { profile_name: String, region: String, config_path: Option<String>, credentials_path: Option<String> }` (reads `~/.aws/config` + `~/.aws/credentials` lazily — zero secrets copied into Prism!).
  - `ServiceAccountFile { path: String, project_id: Option<String> }` (GCP JSON key file read lazily at connect time; or `path: "adc"` for Application Default Credentials!).
  - `OAuthClientCredentials { tenant_id: String, client_id: String, subscription_id: String, secret_key: SecretKey }` (Azure Entra ID; `client_secret` lives exclusively in keyring).
  - DigitalOcean reuses existing `AuthMethod::ApiToken { username: None, secret_key }`!
- **Optional Profile Link Field (`#[serde(default)]`):**
  - `pub cloud_parent_id: Option<Uuid>` — lets Explorer visually group imported RDS/EKS/S3 resources under their parent AWS/DO/GCP/Azure account if desired, without breaking flat profiles.
  - `pub cloud_resource_id: Option<String>` — enables deduplication so re-running Discovery shows `"Already imported"` instead of creating duplicate entries!

### 4.4 Unified Cloud Explorer & Discovery Wizard UI

#### Files to Add / Modify

| Action | File | Responsibility |
| --- | --- | --- |
| **Add** | `crates/ui/src/panels/cloud_panel.rs` | Tabbed Cloud Account view: Account Identity header, region filter, resource category tabs (Databases, Kubernetes, Storage, Queues, Compute/VMs, Logs, Serverless), search box, refresh button, status badges, **Import** / **View Logs** / **SSH** actions |
| **Add** | `crates/ui/src/dialogs/cloud_import_dialog.rs` | Multi-step Discovery Wizard: select cloud account → pick regions/kinds → scan with live warning banner → checkbox list showing `"Already imported"` + `PROD (RO)` badge → **Import Selected** |
| **Add** | `crates/ui/assets/services/{digitalocean,aws,gcp,azure}.svg` | Full-color brand SVGs (no `<style>`, `<filter>`, `<text>`, `class=`, `href=` — verified by `icons::tests::every_service_kind_has_a_valid_brand_svg`) |
| **Edit** | `crates/ui/src/icons.rs` | Register the 4 new brand SVG assets |
| **Edit** | `crates/ui/src/dialogs/service_picker_dialog.rs` | Add new **Cloud Accounts** group (DigitalOcean, AWS, GCP, Azure) |
| **Edit** | `crates/ui/src/dialogs/connection_dialog.rs` | Add auth forms for `CloudAccessKey`, `AwsProfile`, `ServiceAccountFile`, `OAuthClientCredentials` |
| **Edit** | `crates/ui/src/explorer/mod.rs` | Support opening `CloudPanel` and displaying optional cloud badges |

#### Cloud Discovery Wizard Wireframe

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ Discover Cloud Resources · AWS (prod-infra · 123456789012)          [×] │
├─────────────────────────────────────────────────────────────────────────┤
│ Regions: [us-east-1 ×] [ap-south-1 ×] [+]   Filter: [ search...       ] │
│ Kinds:   [All] [Databases] [K8s] [Storage] [Queues] [VMs] [Logs]        │
├─────────────────────────────────────────────────────────────────────────┤
│ [✓] ManagedPostgres  orders-prod         us-east-1   PROD · RO  (new)   │
│ [✓] ManagedRedis     session-cache       us-east-1   DEV        (new)   │
│ [ ] Kubernetes       prod-eks-main       us-east-1   PROD · RO  (added) │
│ [✓] VirtualMachine   bastion-ec2         ap-south-1  PROD       (SSH)   │
│ [ ] LogGroup         /aws/lambda/pay     us-east-1   PROD       (Logs)  │
├─────────────────────────────────────────────────────────────────────────┤
│ ⚠ 1 warning: ec2:DescribeInstances denied in eu-west-1 (skipped)        │
│ Zero secrets are written to profiles.json. Prod defaults to read-only.  │
│                                              [Cancel] [Import 3 Items]  │
└─────────────────────────────────────────────────────────────────────────┘
```

#### Environment Auto-Classification Heuristic

Shared pure helper `classify_environment(name: &str, tags: &[(String, String)]) -> Environment`:

1. Inspect tag keys matching `env`, `environment`, `stage`, `tier` (case-insensitive):
   - Value contains `prod` / `prd` / `live` → `Environment::Prod`.
   - Value contains `stag` / `qa` / `uat` / `test` → `Environment::Test`.
   - Value contains `dev` / `sandbox` / `local` → `Environment::Dev`.
2. Fallback to resource `name` tokens (`-prod-`, `_prod`, `.prod.`, `production` → `Prod`; `staging`, `qa`, `test` → `Test`).
3. Always allow the user to override environment per row before clicking **Import**.

---

### 4.5 Provider Spec A: DigitalOcean (`crates/providers/digitalocean`)

DigitalOcean is the ideal **first cloud MVP**: clean Bearer-token REST v2 API, zero custom request signing, fast pagination, and immediate end-to-end proof of `CloudAccountProvider` + `CloudPanel` + `CloudImportDialog`.

#### 4.5.1 Crate Layout

```text
crates/providers/digitalocean/
├── Cargo.toml           # prism-core, prism-provider-http, async-trait, serde, serde_json, tokio, tracing, uuid
└── src/
    ├── lib.rs           # DigitalOceanFactory implementing ProviderFactory
    ├── client.rs        # DoClient (Bearer token from SecretStore, pagination, 429 Retry-After backoff)
    ├── models.rs        # Serde DTOs (Account, DatabaseCluster, K8sCluster, Droplet, App, Project)
    ├── mapping.rs       # Pure mappers: DO DTO -> DiscoveredResource & CloudImportDraft
    └── provider.rs      # DigitalOceanProvider (ConnectionProvider + CloudAccountProvider + ResourceProvider)
```

#### 4.5.2 REST Endpoint Matrix (`https://api.digitalocean.com/v2`)

| Operation | Method & Path | Pagination / Notes | Prism Mapping |
| --- | --- | --- | --- |
| Identity / test connection | `GET /v2/account` | Returns `email`, `uuid`, `team.name`, `status` | `CloudAccountIdentity` |
| Regions | `GET /v2/regions` | Filter `available == true` | `list_regions()` |
| Projects (for grouping/tags) | `GET /v2/projects?per_page=200` | Optional metadata enrichment | Resource tags |
| Managed Databases | `GET /v2/databases?per_page=200` | Engines: `pg`, `mysql`, `redis`, `mongodb`, `opensearch`, `kafka` | `ManagedPostgres` / `MySql` / `Redis` / `MongoDb` |
| Database CA Cert (optional) | `GET /v2/databases/{id}/ca` | Saved only on user request for `VerifyFull` | Import note |
| Managed Kubernetes (DOKS) | `GET /v2/kubernetes/clusters?per_page=200` | Includes `version`, `region`, `status.state` | `KubernetesCluster` |
| DOKS Kubeconfig | `GET /v2/kubernetes/clusters/{id}/kubeconfig` | **Sensitive!** Never logged; written mode `0600` on explicit import | `fetch_kubeconfig()` |
| Droplets (VMs) | `GET /v2/droplets?per_page=200` | Extract public/private IPv4, tags, status | `VirtualMachine` (1-click SSH bastion/host draft) |
| App Platform Apps | `GET /v2/apps?per_page=200` | Read-only status, region, active deployment | `AppPlatformService` |
| Spaces (S3-compatible) | Reuses `prism-provider-minio` | Endpoint: `https://<region>.digitaloceanspaces.com` | Setup guide / URI import |

#### 4.5.3 Rate Limits, Pagination & Security

- Follow `links.pages.next` strictly **only** if host matches `api.digitalocean.com` and scheme is `https://` (prevents SSRF via spoofed pagination link!).
- Cap pages at `MAX_PAGES = 25` (`5,000` resources) to prevent runaway memory/API loops.
- On `HTTP 429`, honor `Retry-After` capped at `10s`, max 2 retries, respecting `CancellationToken`.
- **Never** log `Authorization: Bearer ...` headers or raw `/kubeconfig` YAML bodies.
- **Zero write endpoints** called (`GET` only). Even if a user supplies a read/write DO PAT, Prism strictly issues read-only `GET` requests.
- Custom `Debug` implementation on `DoClient` redacts token completely.
- **Unit & Mock-Server Tests:**
  - `GET /v2/account` success, `401 Unauthorized`, `429` retry-after.
  - Multi-page pagination following `links.pages.next` + rejecting cross-origin pagination URL (`https://evil.example/v2/...`).
  - Engine mapping: `pg` → `ManagedPostgres`, `mysql` → `ManagedMySql`, `redis` → `ManagedRedis`, `mongodb` → `ManagedMongoDb`.
  - `Prod`-tagged database draft sets `Environment::Prod` and `read_only = true`.
  - Kubeconfig body never appears in error/debug output.

---

### 4.6 Provider Spec B: AWS (`crates/providers/aws`)

AWS is the **highest-value cloud integration** for Prism users — and also the place where naive Rust implementations make the fatal mistake of pulling `aws-sdk-*` + `aws-lc-rs`.

Prism builds AWS support cleanly with **zero `aws-sdk-*` crates**, **zero `aws-lc-rs`**, and **zero OpenSSL** — using `prism-provider-http` + a tiny (~220-line) pure-Rust **AWS Signature Version 4 (SigV4)** signer built from crates already in `Cargo.lock` (`hmac 0.12.1`, `sha2 0.10.9`, `hex 0.4.3`, `url 2.5.9`).

#### 4.6.1 Crate Layout

```text
crates/providers/aws/
├── Cargo.toml           # prism-core, prism-provider-http, async-trait, serde, serde_json, roxmltree, hmac, sha2, hex, url, chrono, tokio, tracing, uuid
└── src/
    ├── lib.rs           # AwsFactory implementing ProviderFactory
    ├── sigv4.rs         # Pure-Rust AWS Signature Version 4 signer + official AWS test-suite vectors
    ├── credentials.rs   # Lazy resolver: keyring keys, ~/.aws/credentials + ~/.aws/config INI reader, SSO/IMDS notice
    ├── client.rs        # Regional HTTPS requester (Query XML via roxmltree + JSON 1.1 RPC + REST JSON)
    ├── services/
    │   ├── sts.rs       # GetCallerIdentity (identity + credential check)
    │   ├── rds.rs       # DescribeDBInstances, DescribeDBClusters (Aurora)
    │   ├── elasticache.rs # DescribeCacheClusters, DescribeReplicationGroups
    │   ├── ec2.rs       # DescribeInstances, DescribeRegions (public/private IP + key name for SSH)
    │   ├── eks.rs       # ListClusters, DescribeCluster + safe kubeconfig builder (uses `aws eks get-token` exec plugin!)
    │   ├── sqs.rs       # ListQueues, GetQueueAttributes, ReceiveMessage (peek only when writable/approved!)
    │   ├── logs.rs      # CloudWatch Logs: DescribeLogGroups, DescribeLogStreams, FilterLogEvents -> LogStreamProvider
    │   ├── lambda.rs    # ListFunctions, GetFunctionConfiguration (metadata + linked CW log group)
    │   └── s3.rs        # ListBuckets (returns MinIO/S3 import drafts reusing prism-provider-minio!)
    ├── mapping.rs       # AWS DTO -> DiscoveredResource & CloudImportDraft
    └── provider.rs      # AwsProvider (ConnectionProvider + CloudAccountProvider + ResourceProvider + LogStreamProvider)
```

Notice `roxmltree 0.21` is **already** in root `Cargo.toml`! So parsing STS/RDS/ElastiCache/EC2/SQS XML responses adds **zero** new XML dependencies!

#### 4.6.2 Pure-Rust SigV4 Signing Specification (`src/sigv4.rs`)

```text
Given: method, url, headers, body_bytes, region, service, access_key_id, secret_access_key, session_token?, utc_timestamp

1. amz_date   = YYYYMMDDTHHMMSSZ
   date_stamp = YYYYMMDD

2. canonical_uri          = RFC 3986 path-encoded segments (double-encoded for non-S3, single for S3)
   canonical_querystring  = sorted (uri_encode(k), uri_encode(v)) joined by '&'
   canonical_headers      = sorted lowercase "name:trimmed_value\n" (always includes host, x-amz-date, optional x-amz-security-token, optional x-amz-target)
   signed_headers         = sorted lowercase header names joined by ';'
   payload_hash           = hex(SHA256(body_bytes))

3. canonical_request =
     "{method}\n{canonical_uri}\n{canonical_querystring}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"

4. scope = "{date_stamp}/{region}/{service}/aws4_request"
   string_to_sign =
     "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{hex(SHA256(canonical_request))}"

5. k_date    = HMAC-SHA256("AWS4" + secret_access_key, date_stamp)
   k_region  = HMAC-SHA256(k_date, region)
   k_service = HMAC-SHA256(k_region, service)
   k_signing = HMAC-SHA256(k_service, "aws4_request")
   signature = hex(HMAC-SHA256(k_signing, string_to_sign))

6. Authorization =
     "AWS4-HMAC-SHA256 Credential={access_key_id}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
```

**Mandatory verification:** Test against **official AWS SigV4 Test Suite vectors** (`get-vanilla-query-order-key-case`, `post-header-value-case`, `get-utf8`, `post-x-www-form-urlencoded`). Zero room for signing bugs!

**Security rule:** `secret_access_key` and `session_token` are zeroized / dropped immediately after signing — never stored in logs, errors, `Request`, or `Debug` output.

#### 4.6.3 Credential Resolution & SSO Safety (`src/credentials.rs`)

| Mode | Source | Stored in Prism |
| --- | --- | --- |
| `AuthMethod::CloudAccessKey` | Keyring (`cloud_secret:<id>`, optional `cloud_session:<id>`) | Only `access_key_id` + `region` in `profiles.json` |
| `AuthMethod::AwsProfile` | Lazily reads `~/.aws/config` + `~/.aws/credentials` (respects `AWS_CONFIG_FILE` / `AWS_SHARED_CREDENTIALS_FILE`) | Only `profile_name` + `region` in `profiles.json` |
| AWS IAM Identity Center (SSO) | Detects `sso_session` / `sso_start_url` in `~/.aws/config` — reads unexpired cached access token only if user opts in? **Even safer v1:** show actionable status `"SSO profile detected — run `aws sso login --profile <name>` or paste temporary STS keys."` | Zero SSO refresh tokens ever copied or persisted |
| Cross-region `STS` | Always validate with `sts.amazonaws.com` or regional `sts.<region>.amazonaws.com` | Zero secret exposure |

#### 4.6.4 Complete AWS Read-Only Service & Endpoint Matrix

| AWS Service | Protocol & Host | Action / Path | Key Data Extracted | Prism Target |
| --- | --- | --- | --- | --- |
| **STS** | Query XML · `sts.<region>.amazonaws.com` | `Action=GetCallerIdentity&Version=2011-06-15` | `Account`, `Arn`, `UserId` | `CloudAccountIdentity` |
| **EC2** | Query XML · `ec2.<region>.amazonaws.com` | `DescribeRegions`, `DescribeInstances` (`Version=2016-11-15`) | `instanceId`, `Name` tag, `instanceType`, state, `publicIpAddress`, `privateIpAddress`, `keyName`, `vpcId`, tags | `VirtualMachine` (1-click **SSH / Bastion** draft) |
| **RDS / Aurora** | Query XML · `rds.<region>.amazonaws.com` | `DescribeDBInstances`, `DescribeDBClusters` (`Version=2014-10-31`) | `DBInstanceIdentifier`, `Engine` (`postgres`, `aurora-postgresql`, `mysql`, `aurora-mysql`, `mariadb`, `sqlserver-*`), `Endpoint.Address`, `Port`, `MasterUsername`, `DBName`, `PubliclyAccessible`, `TagList` | `ManagedPostgres` / `MySql` / `Mssql` (private VPC note suggests EC2 SSH tunnel!) |
| **ElastiCache** | Query XML · `elasticache.<region>.amazonaws.com` | `DescribeReplicationGroups`, `DescribeCacheClusters` (`Version=2015-02-02`) | `Engine` (`redis`, `valkey`), primary/configuration endpoint, port, `TransitEncryptionEnabled` → auto-sets `TlsMode::VerifyFull` (`rediss://`)! | `ManagedRedis` |
| **EKS** | REST JSON · `eks.<region>.amazonaws.com` | `GET /clusters`, `GET /clusters/{name}` | `version`, `endpoint`, `certificateAuthority.data`, `status`, `tags` | `KubernetesCluster` + safe kubeconfig draft referencing `aws eks get-token` (zero static bearer tokens!) |
| **S3** | REST XML · `s3.<region>.amazonaws.com` | `GET /` (`ListBuckets`), `GET /{bucket}?location` | Bucket name, creation date, region | `ObjectBucket` → imports directly into `prism-provider-minio`! |
| **SQS** | JSON 1.0 (`AmazonSQS.*`) · `sqs.<region>.amazonaws.com` | `ListQueues`, `GetQueueAttributes` | Queue URL, ApproximateNumberOfMessages, DLQ redrive policy, visibility timeout | `MessageQueue` (read-only metadata & optional gated peek) |
| **CloudWatch Logs** | JSON 1.1 (`Logs_20140328.*`) · `logs.<region>.amazonaws.com` | `DescribeLogGroups`, `DescribeLogStreams`, `FilterLogEvents` | Log groups, streams, timestamped lines | `LogGroup` → streams directly into **`LogPanel` + AI root-cause analysis** via `LogStreamProvider`! |
| **Lambda** | REST JSON · `lambda.<region>.amazonaws.com` | `GET /2015-03-31/functions` | `FunctionName`, `Runtime`, `MemorySize`, `Timeout`, `LastModified`, `LoggingConfig.LogGroup` | `ServerlessFunction` (1-click jump to CloudWatch Logs!) |

#### 4.6.5 EKS Safe Kubeconfig Generation (Zero Embedded Secrets)

When importing an EKS cluster, Prism generates a standard `exec`-credential kubeconfig written once to `~/.prism/kubeconfigs/<profile_id>.yaml` (mode `0600` on Unix) — matching how `aws eks update-kubeconfig` works:

```yaml
apiVersion: v1
kind: Config
clusters:
- name: arn:aws:eks:us-east-1:123456789012:cluster/prod-eks-main
  cluster:
    server: https://<endpoint>.gr7.us-east-1.eks.amazonaws.com
    certificate-authority-data: <base64-ca>
users:
- name: prod-eks-main
  user:
    exec:
      apiVersion: client.authentication.k8s.io/v1beta1
      command: aws
      args: ["eks", "get-token", "--cluster-name", "prod-eks-main", "--region", "us-east-1"]
```

Existing `prism-provider-kubernetes` and `prism-terminal` already isolate this `KUBECONFIG` cleanly inside `0700` per-session directories!

#### 4.6.6 CloudWatch Logs Streaming Adapter (`LogStreamProvider`)

Implementing Prism's existing `LogStreamProvider` trait lets AWS CloudWatch Logs reuse **100%** of `LogPanel` (level filters, search, follow toggle, copy, and **AI Root-Cause Analysis**!):

- `LogTarget::Custom { kind: "cloudwatch", id: log_group_name, .. }` (or `LogTarget` variant if added cleanly — check `crates/core/src/provider.rs` before editing!).
- Polls `FilterLogEvents` with `nextToken` cursor and configurable `startTime` (default last 15m), capped at `MAX_TAIL_EVENTS = 1_000`.
- Runs every log line through `redact_secrets` before emitting when sent to AI.
- `Prod` CloudWatch log reads in Copilot remain gated by `ApprovalKind::ProdLogs`.

#### 4.6.7 Cross-Region Fan-Out & Error Handling

- Scan up to 4 regions concurrently via `tokio::sync::Semaphore::new(4)` (avoids burst throttling).
- Per-service / per-region `AccessDenied` / `UnauthorizedOperation` / `OptInRequired` is recorded in `DiscoveryReport::warnings` — **never** fails healthy regions or services!
- Respects `CancellationToken` between every HTTP call and retry sleep.

---
### 4.7 Provider Spec C: GCP (`crates/providers/gcp`)

GCP support uses **service-account RS256 JWT signing via `ring 0.17.14`** (already locked!) plus **Application Default Credentials (`gcloud` ADC)** — **zero `openssl`**, **zero `google-cloud-*` mega-SDKs**, and **zero `aws-lc-rs`**.

#### 4.7.1 Crate Layout

```text
crates/providers/gcp/
├── Cargo.toml           # prism-core, prism-provider-http, ring, base64, serde, serde_json, tokio, tracing, uuid
└── src/
    ├── lib.rs           # GcpFactory implementing ProviderFactory
    ├── auth.rs          # Service-account JSON JWT RS256 signer (ring::signature::RsaKeyPair) + OAuth2 token TTL cache + ADC file reader
    ├── client.rs        # Authorized HTTPS JSON requester with pagination (`nextPageToken`) & 429 backoff
    ├── services/
    │   ├── crm.rs       # Cloud Resource Manager: list projects
    │   ├── sql.rs       # Cloud SQL Admin API: instances (Postgres, MySQL, MSSQL)
    │   ├── gke.rs       # Kubernetes Engine API: clusters + safe exec kubeconfig draft
    │   ├── gcs.rs       # Cloud Storage JSON API: list buckets
    │   ├── pubsub.rs    # Pub/Sub: list topics & subscriptions (read-only metadata)
    │   ├── logging.rs   # Cloud Logging: entries:list -> LogStreamProvider
    │   └── compute.rs   # Compute Engine: list VMs (SSH bastion/host hints)
    ├── mapping.rs       # GCP DTO -> DiscoveredResource & CloudImportDraft
    └── provider.rs      # GcpProvider (ConnectionProvider + CloudAccountProvider + ResourceProvider + LogStreamProvider)
```

#### 4.7.2 Zero-OpenSSL Service-Account OAuth2 Flow (`src/auth.rs`)

```text
1. Lazily read `service_account.json` from `AuthMethod::ServiceAccountFile { path, project_id }`:
   - Extract `client_email`, `private_key` (PEM PKCS#8), `token_uri` (must be https://oauth2.googleapis.com/token).
   - Never copy `private_key` into Prism's config directory, logs, or Debug output.

2. Build JWT header + claims (base64url-no-pad encoded):
   header = { "alg": "RS256", "typ": "JWT" }
   claims = {
     "iss": client_email,
     "scope": "https://www.googleapis.com/auth/cloud-platform.read-only",
     "aud": token_uri,
     "iat": now_unix,
     "exp": now_unix + 3600
   }

3. Sign "{b64(header)}.{b64(claims)}" with `ring::signature::RsaKeyPair::from_pkcs8(...)`
   using `RSA_PKCS1_SHA256` and `ring::rand::SystemRandom`.

4. POST form-encoded to `token_uri`:
   grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer&assertion={jwt}

5. Cache access_token strictly IN MEMORY inside `tokio::sync::RwLock<Option<CachedToken>>`
   with early refresh skew of 120s. Drop/clear token on `disconnect()`.
```

Notice the scope requested by default is **`cloud-platform.read-only`** — enforcing least privilege even if the user accidentally attaches an Editor service account!

**ADC fallback:** When `path == "adc"`, read `~/.config/gcloud/application_default_credentials.json` (or `%APPDATA%\gcloud\application_default_credentials.json` on Windows), verify `"type": "authorized_user"`, and exchange via `refresh_token` in memory only — never persist refreshed tokens to disk.

#### 4.7.3 REST Endpoint Matrix

| GCP Service | Host & Endpoint | Key Data Extracted | Prism Target |
| --- | --- | --- | --- |
| **Resource Manager** | `cloudresourcemanager.googleapis.com/v1/projects` | `projectId`, `name`, `lifecycleState`, `labels` | `CloudAccountIdentity` / project switcher |
| **Cloud SQL** | `sqladmin.googleapis.com/v1/projects/{project}/instances` | `name`, `databaseVersion` (`POSTGRES_*`, `MYSQL_*`, `SQLSERVER_*`), `region`, `ipAddresses[]`, `state`, `userLabels` | `ManagedPostgres` / `MySql` / `Mssql` |
| **GKE** | `container.googleapis.com/v1/projects/{project}/locations/-/clusters` | `name`, `location`, `currentMasterVersion`, `endpoint`, `masterAuth.clusterCaCertificate`, `status`, `resourceLabels` | `KubernetesCluster` (kubeconfig references `gke-gcloud-auth-plugin` exec — zero static token!) |
| **Cloud Storage** | `storage.googleapis.com/storage/v1/b?project={project}` | `name`, `location`, `storageClass`, `labels` | `ObjectBucket` |
| **Pub/Sub** | `pubsub.googleapis.com/v1/projects/{project}/subscriptions` | `name`, `topic`, `ackDeadlineSeconds`, `deadLetterPolicy` | `MessageQueue` (read-only metadata) |
| **Cloud Logging** | `logging.googleapis.com/v2/entries:list` | Timestamped `textPayload` / `jsonPayload`, `severity`, `resource` | `LogGroup` → `LogStreamProvider` (`LogPanel` + AI RCA) |
| **Compute Engine** | `compute.googleapis.com/compute/v1/projects/{project}/aggregated/instances` | `name`, `zone`, `machineType`, `status`, NAT/internal IP, `labels` | `VirtualMachine` (SSH bastion hints) |

#### 4.7.4 Security & Test Plan

- Validate `token_uri` strictly equals `https://oauth2.googleapis.com/token` (or user-overridden `https://*.googleapis.com`) to prevent JWT exfiltration to rogue endpoints!
- Reject non-PKCS#8 keys cleanly with actionable error message.
- Mock-server tests: generate ephemeral RSA key in test (or fixture), verify JWT header/claims/RS256 signature verification, token TTL cache hit & refresh-before-expiry, pagination via `nextPageToken`, and `cloud-platform.read-only` scope enforcement.

---

### 4.8 Provider Spec D: Azure (`crates/providers/azure`)

Azure support uses **Entra ID OAuth2** (`login.microsoftonline.com`) plus **Azure Resource Manager (ARM) REST** (`management.azure.com`) over `prism-provider-http` (`rustls` + `ring`).

#### 4.8.1 Crate Layout

```text
crates/providers/azure/
├── Cargo.toml           # prism-core, prism-provider-http, serde, serde_json, tokio, tracing, uuid
└── src/
    ├── lib.rs           # AzureFactory implementing ProviderFactory
    ├── auth.rs          # Entra ID client_credentials + optional device-code helper, in-memory token cache
    ├── client.rs        # ARM HTTPS requester (`nextLink` pagination pinned to management.azure.com, 429 retry)
    ├── services/
    │   ├── subscriptions.rs # Subscriptions & Resource Groups
    │   ├── databases.rs     # Azure SQL, PostgreSQL Flexible, MySQL Flexible, Azure Cache for Redis
    │   ├── aks.rs           # AKS clusters + read-only kubeconfig (via `kubelogin` / user creds)
    │   ├── storage.rs       # Storage Accounts (Blob containers metadata)
    │   ├── servicebus.rs    # Service Bus namespaces & queues/subscriptions metadata
    │   ├── monitor.rs       # Log Analytics workspace KQL queries -> LogStreamProvider
    │   └── compute.rs       # Virtual Machines (name, location, power state, IPs)
    ├── mapping.rs
    └── provider.rs
```

#### 4.8.2 REST Endpoint Matrix

| Azure Service | ARM Endpoint (`api-version`) | Key Data Extracted | Prism Target |
| --- | --- | --- | --- |
| **Subscriptions** | `GET /subscriptions?api-version=2022-12-01` | `subscriptionId`, `displayName`, `state`, `tenantId` | `CloudAccountIdentity` |
| **Azure SQL Servers** | `GET /subscriptions/{sub}/providers/Microsoft.Sql/servers?api-version=2023-08-01` | `fullyQualifiedDomainName`, `administratorLogin`, `location`, `tags` | `ManagedMssql` |
| **PostgreSQL Flexible** | `GET /subscriptions/{sub}/providers/Microsoft.DBforPostgreSQL/flexibleServers?api-version=2024-08-01` | `fullyQualifiedDomainName`, `version`, `state`, `tags` | `ManagedPostgres` (`VerifyFull`) |
| **MySQL Flexible** | `GET /subscriptions/{sub}/providers/Microsoft.DBforMySQL/flexibleServers?api-version=2023-12-30` | `fullyQualifiedDomainName`, `version`, `state`, `tags` | `ManagedMySql` (`VerifyFull`) |
| **Cache for Redis** | `GET /subscriptions/{sub}/providers/Microsoft.Cache/redis?api-version=2024-03-01` | `hostName`, `sslPort` (`6380`), `enableNonSslPort`, `tags` | `ManagedRedis` (`rediss://`) |
| **AKS Clusters** | `GET /subscriptions/{sub}/providers/Microsoft.ContainerService/managedClusters?api-version=2024-09-01` | `fqdn`, `kubernetesVersion`, `provisioningState`, `tags` | `KubernetesCluster` |
| **Storage Accounts** | `GET /subscriptions/{sub}/providers/Microsoft.Storage/storageAccounts?api-version=2023-05-01` | `name`, `location`, `primaryEndpoints.blob`, `tags` | `ObjectBucket` |
| **Service Bus** | `GET /subscriptions/{sub}/providers/Microsoft.ServiceBus/namespaces?api-version=2024-01-01` | `name`, `location`, `status`, `serviceBusEndpoint` | `MessageQueue` |
| **Log Analytics (KQL)** | `POST https://api.loganalytics.io/v1/workspaces/{id}/query` | Timestamped rows from bounded KQL read-only query (`take 500`) | `LogGroup` → `LogStreamProvider` |
| **Virtual Machines** | `GET /subscriptions/{sub}/providers/Microsoft.Compute/virtualMachines?api-version=2024-07-01` | `name`, `location`, `hardwareProfile.vmSize`, `tags` | `VirtualMachine` |

#### 4.8.3 Safety Rules

- `client_secret` lives strictly in OS keyring (`SecretKey::for_profile(id)`).
- Pin `nextLink` pagination strictly to `https://management.azure.com` (prevents SSRF / token forwarding to arbitrary URLs!).
- Default Log Analytics KQL queries enforce `timespan=PT1H` and `| take 500` caps.
- `Prod`-tagged resources import with `Environment::Prod` and `read_only = true`.

---

## 5. Track 3 — Data & Streaming Ecosystem Providers

Expanding beyond relational/Mongo/Redis/RabbitMQ makes Prism the single daily workbench for modern backend stacks.

### 5.1 ClickHouse (`crates/providers/clickhouse`)

- **Why:** Fast-growing analytics DB; native HTTP API means **zero new protocol dependencies** — reuses `prism-provider-http` (`rustls` + `ring`)!
- **Capabilities implemented:** `ConnectionProvider` + `SqlProvider` (reuses `SqlPanel`, `ResultTable`, `ObjectInfoView`, `DiagramPanel` with `LIMIT`/FK hints, `Copilot` SQL tools!).
- **Wire Protocol:**
  - `POST {endpoint}/?database={db}&default_format=JSONCompactEachRowWithNamesAndTypes`
  - Auth: `X-ClickHouse-User` + `X-ClickHouse-Key` (or HTTP Basic from `SecretStore`).
  - Read-only enforcement: pass **`readonly=1`** query parameter on every request when `read_only == true` **in addition to** `sql_guard`!
  - Schema metadata: `system.databases`, `system.tables`, `system.columns`.
  - Execution plans: `EXPLAIN PLAN json = 1 <query>`.
  - Add `Dialect::ClickHouse` in `crates/core/src/sql_guard.rs` (`read_only` blocks `INSERT`, `ALTER`, `DROP`, `TRUNCATE`, `OPTIMIZE`, `CREATE`, `ATTACH`, `DETACH`, `RENAME`, `SYSTEM`).

### 5.2 Apache Kafka / Redpanda (`crates/providers/kafka`)

- **Why:** Complements RabbitMQ for event-driven architectures; also works seamlessly with DigitalOcean Managed Kafka, AWS MSK, Confluent Cloud, and Redpanda!
- **Critical Dependency Rule:** Do **NOT** use `rdkafka` / `librdkafka` (pulls C/CMake/OpenSSL/SASL build headaches and breaks Prism's tiny static binary).
- **Strategy Options:**
  - **Option A (Recommended v1 — Zero C deps):** Support **Kafka HTTP Proxy / Redpanda Console / Confluent REST Proxy v3** via `prism-provider-http` (`rustls` + `ring`) first!
  - **Option B (v2 — Direct TCP/TLS wire protocol):** Audit a pure-Rust Kafka client crate configured strictly with `rustls` + `ring` (zero `openssl`/`native-tls`/`aws-lc-rs`) — validate with `scripts/check-tls-deps.sh` **before** adding to `Cargo.toml`.
- **Capabilities mapped to existing `QueueProvider` (or `StreamingProvider`):**
  - List topics, partition counts, replication factor, consumer groups & lag.
  - Read-only bounded peek (`max_messages <= 50`, offset/timestamp seek, `never_send_row_values` blocks payloads in Copilot, mandatory `redact_secrets`!).
  - Writable-only produce message gated by `Environment::Prod` confirmation.

### 5.3 Elasticsearch / OpenSearch (`crates/providers/opensearch`)

- **Why:** Reuses `prism-provider-http` (`rustls` + `ring`) directly over JSON REST; works with Elastic Cloud, AWS OpenSearch, and DigitalOcean Managed OpenSearch!
- **Capabilities mapped to existing `DocumentProvider` / `ResourceProvider`:**
  - `GET /_cluster/health`, `GET /_cat/indices?format=json`, `GET /{index}/_mapping` (metadata-only safe!).
  - `POST /{index}/_search` (capped `size <= 100`, `read_only` never calls `_delete`, `_update`, `_bulk`, or `DELETE /{index}`).
  - Reuses `mongo_panel`-style JSON/table document viewer & Copilot redaction!

---

## 6. Track 4 — Schema Diff, Cloud-Aware Copilot/MCP & Incident Reports

### 6.1 Dev vs Prod Schema Diff & Safe Migration Generator (`crates/core/src/schema_diff.rs`)

#### Problem

Developers constantly ask: *"Which table, column, or index exists in Dev/Staging that I forgot to apply to Prod?"*

#### Design

Pure, zero-network, deterministic diff engine comparing two `Vec<ObjectDetails>` snapshots fetched via existing `SqlProvider::list_tables` + `describe_object` (**strictly metadata-only — zero row values ever read!**):

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaDiffReport {
    pub source_label: String,
    pub target_label: String,
    pub dialect: Dialect,
    pub table_diffs: Vec<TableDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TableDiff {
    MissingInTarget { table: String, details: ObjectDetails },
    MissingInSource { table: String },
    Changed {
        table: String,
        missing_columns: Vec<ObjectColumn>,
        extra_columns: Vec<ObjectColumn>,
        type_mismatches: Vec<ColumnTypeMismatch>,
        missing_indexes: Vec<ObjectIndex>,
        missing_foreign_keys: Vec<ForeignKey>,
    },
}
```

- **Safe SQL Generator:** Generates copyable, reviewable migration SQL (`CREATE TABLE`, `ALTER TABLE ... ADD COLUMN`, `CREATE INDEX`) — **never executes automatically**, and explicitly wraps destructive findings (`MissingInSource` → commented `-- DROPPED manually?`) so no accidental `DROP TABLE` is ever suggested as runnable code!
- **UI:** Side-by-side diff dialog/panel (`crates/ui/src/panels/schema_diff_panel.rs`) showing green `+` additions, amber `~` type changes, and muted `−` extras, plus **Copy SQL** and **Open in SQL Console**.
- **Works across:** PostgreSQL, MySQL/MariaDB, MSSQL, SQLite (and ClickHouse once Track 3 lands).

### 6.2 Cloud-Aware Read-Only Copilot & MCP Tools

Extend `crates/ai/src/tools/` and `crates/ai/src/mcp.rs` with **strictly read-only** cloud tools (zero `create`, `delete`, `terminate`, `reboot`, `modify`, `put` tools exist!):

| MCP Tool Name | Internal Agent Tool | Purpose | `never_send_row_values`? | `Prod` Approval Gate? |
| --- | --- | --- | --- | --- |
| `prism_cloud_list_accounts` | `cloud_list_accounts` | List scoped cloud account aliases & vendors (no IDs/tokens) | Metadata only (allowed) | No |
| `prism_cloud_list_resources` | `cloud_list_resources` | List discovered RDS/EKS/S3/Redis/EC2/LogGroup metadata in active env | Metadata only (allowed) | No |
| `prism_cloud_describe_resource` | `cloud_describe_resource` | Describe one resource's engine, version, status, non-secret tags | Metadata only (allowed) | No |
| `prism_cloud_logs_tail` | `cloud_logs_tail` | Tail redacted CloudWatch / GCP Logging / Azure Monitor lines | **BLOCKED when `true`** | **YES — fail closed in MCP** |

**Killer cross-source investigation flow:**

> *"My Neon/RDS Prod API is slow — check CloudWatch errors, active SQL locks, and missing indexes on `public.Order`."*

Copilot safely pulls (with approvals where required):
1. Redacted CloudWatch tail (`[E1]`)
2. Active `pg_stat_activity` locks without query text if metadata-only (`[E2]`)
3. Exact-case `sql_describe("public.Order")` indexes (`[E3]`)
4. Proposed read-only `CREATE INDEX` SQL card marked **copy/review only** (never auto-run!)

### 6.3 Redacted Incident Report Exporter (`crates/core/src/incident_report.rs`)

One click on any Copilot conversation (**Export Report → Markdown / Copy**) produces a clean, shareable post-mortem/ticket summary:

- Header: Prism version, timestamp, environment badge (`DEV`/`TEST`/`PROD`), **no hosts/usernames/credentials**.
- Summary & user prompt.
- Collapsed/formatted evidence appendix (`[E1]`, `[E2]`, ...) strictly passed through **`prism_core::redact::redact_secrets`**!
- Proposed SQL statements clearly marked `NOT EXECUTED AUTOMATICALLY`.
- Optional save to `.md` file via native OS file dialog.

---

## 7. Track 5 — Auto-Updater, Packaging, Code Signing & Distribution

### 7.1 In-App Auto-Updater (`crates/core/src/updater.rs`)

- **Opt-in / manual-confirm only** — never silently replaces binaries without user consent.
- Queries `https://api.github.com/repos/neutron420/Prism/releases/latest` (via `prism-provider-http`, `rustls` + `ring`, 5s timeout, `User-Agent: Prism/<version>`).
- Compares semantic version (`v0.2.0` vs `env!("CARGO_PKG_VERSION")`); respects user setting `"Include pre-releases"` (default `false`).
- Downloads `SHA256SUMS.txt` alongside release asset metadata and verifies the SHA-256 digest of the downloaded installer **before** offering to launch `Prism-Setup-<ver>.exe` / open release page!
- Respects offline / air-gapped enterprise environments: toggle `"Check for updates automatically"` in settings (zero background network traffic when disabled!).

### 7.2 Code Signing & Package Managers

| Channel | Implementation | Benefit |
| --- | --- | --- |
| **Windows Authenticode Signing** | Sign both `prism-windows-x86_64.exe` and `Prism-Setup-<ver>.exe` in `.github/workflows/release.yml` (SignPath Foundation OSS / Azure Trusted Signing / OV cert) | Eliminates Windows SmartScreen "Unknown publisher" warning |
| **Winget** | Submit `manifests/n/neutron420/Prism/<ver>/` PR to `microsoft/winget-pkgs` | `winget install neutron420.Prism` |
| **Scoop** | Create `scoop-prism` bucket JSON referencing GitHub Release zip + SHA-256 | `scoop install prism` |
| **Homebrew Cask (macOS)** | Create `homebrew-tap` Cask formula (`arm64` + `x86_64` `.dmg`) | `brew install --cask neutron420/tap/prism` |
| **Linux Packages** | Add `.deb` / AppImage / Flathub manifests alongside tarballs | Native Linux desktop integration |
| **GitHub Pages Docs / Website** | Expand `website/` with Cloud Discovery showcase, MCP setup guide, and Security architecture page | Better onboarding & OSS adoption |

### 7.3 Immediate Maintenance Cleanups

1. **Remove unused `tempfile` dependency warning** in `crates/terminal/Cargo.toml` (move to `[dev-dependencies]` if used in tests, or remove if unused).
2. **Add `scripts/package-windows.ps1`:** Automates `cargo build --profile dist -p prism` → `rcedit-x64.exe` icon/version stamp (`crates/app/assets/prism.ico`, PE resource `#1`) → `ISCC.exe` Inno Setup compile → SHA-256 checksum printout so local builds ALWAYS include the crisp red Prism taskbar/Explorer icon (matching `.github/workflows/release.yml`).
3. **Rebuild `dist\Prism-Setup-0.1.2.exe`** after Track 1 merges (also ships the `prism_k8s_logs_tail` metadata-only security fix from `f6410f9`).

---

## 8. Threat Model, Security Matrix & Privacy Guarantees

### 8.1 Complete Threat & Mitigation Table

| # | Threat | Vector | Severity | Mitigation |
| ---: | --- | --- | --- | --- |
| 1 | Banned TLS / crypto crate enters graph | Cloud SDK (`aws-sdk-*`, `rdkafka`, `reqwest 0.13`) | **Critical** | Use REST via `prism-provider-http` + locked `hmac`/`sha2`/`ring` only; enforce via `./scripts/check-tls-deps.sh` on every PR |
| 2 | Cloud credentials leaked to disk or Git | Saving AWS secret, DO PAT, GCP key, Azure secret in `profiles.json` | **Critical** | Keyring-only `SecretKey` references; lazy read of external files (`~/.aws/*`, GCP JSON); redacting `Debug` impls; unit tests assert zero secret substrings on disk |
| 3 | SSRF / Bearer token exfiltration via pagination | Malicious `links.pages.next` / `nextLink` / `token_uri` | **High** | Pin pagination URLs strictly to expected vendor origin (`https://api.digitalocean.com`, `https://management.azure.com`) and exact `token_uri` (`oauth2.googleapis.com`) |
| 4 | Accidental write/delete on Prod cloud resources | Cloud discovery or Copilot running mutating API call | **Critical** | Cloud providers call `GET`/read-only `Describe`/`List`/`FilterLogEvents` exclusively; no write tools exist in Copilot or MCP; `Prod`-tagged imports auto-lock `read_only = true` |
| 5 | Secret leak in pasted connection URI | Screen-share, crash log, `Debug`, or error message | **High** | Masked URI input buffer, auto-cleared immediately after Fill, redacting `Debug` impl, safe `UriParseError` enum never echoes input |
| 6 | Secret leak in CloudWatch / GCP / Azure logs sent to AI | API keys, JWTs, DB passwords in pod/app logs | **High** | Mandatory `redact_secrets` before model/history/report; `never_send_row_values: true` hard-blocks log tools in MCP; `Prod` requires explicit approval |
| 7 | Forged/tampered auto-updater binary | Compromised mirror or MITM | **High** | HTTPS (`rustls` + `ring` WebPKI roots), mandatory `SHA256SUMS.txt` digest match, explicit user confirmation before launching installer |
| 8 | Cross-environment data mixing in Copilot | Cloud scan lists both `Dev` and `Prod` resources | **High** | `AgentScope` pins one `Environment`; `cloud_list_resources` filters strictly to `scope.environment`; switching env resets conversation |
| 9 | Runaway cloud API pagination / billing spikes | Huge AWS account with 10,000s of log groups/VMs | **Medium** | `MAX_PAGES` caps, semaphore concurrency cap (`4` regions), explicit region picker, `CancellationToken` checked before every page/retry |
| 10 | Shell injection via CLI/kubeconfig exec helpers | Malicious cluster name or binary path | **Critical** | Direct `Command::new(bin)` argv (zero `cmd /c` / `sh -c`); reject control characters in generated MCP paths and EKS cluster identifiers |

### 8.2 What Prism Never Does

- Never stores plaintext passwords, API keys, cloud secrets, or kubeconfig bearer tokens in `profiles.json`, `ai_settings.json`, or `query_history.json`.
- Never sends telemetry, crash analytics, or connection metadata to Prism-owned servers (there are no Prism backend servers).
- Never embeds consumer `claude.ai` / `chatgpt.com` OAuth tokens or cookies.
- Never silently executes SQL writes, DDL, or cloud mutations from Copilot, MCP, Schema Diff, or URI import.

---

## 9. Comprehensive Testing & Verification Strategy

### 9.1 Per-Track Automated Test Matrix

| Track / Module | Unit Tests (Pure, Zero Network) | Mock HTTP / Loopback Integration Tests | Headless GPUI UI Tests |
| --- | --- | --- | --- |
| `conn_uri.rs` | All 8 schemes, percent/unencoded `@` passwords, TLS mappings, Windows SQLite paths, env hints, redacted `Debug`, error safety | N/A | Paste URI → Fill → fields populated, URI box cleared, error rendered inline |
| `model_list.rs` | OpenAI/Gemini/Anthropic/Ollama/LM Studio filtering, `models/` prefix stripping, deprecation warning | Loopback `TcpListener`: `200 OK`, `404` fallback, `401` redacted error, timeout | Refresh Models populates picker, selecting fills input & marks dirty |
| `mcp_config.rs` | JSON/TOML escaping for Windows/macOS/Linux, spaces in paths, control-char rejection, `--env` scoping | N/A | Copy MCP Config tabs switch cleanly & trigger copy callback |
| SSH `tls_server_name` | Config builder propagates SNI override for MySQL, MSSQL, Redis, MongoDB | Loopback `russh` mock server + TLS handshake verification | ConnectionDialog Test Connection spawns & cleans up tunnel |
| `prism-provider-digitalocean` | DTO→`DiscoveredResource`/`CloudImportDraft`, `Prod`→`read_only`, env classifier | Loopback `TcpListener`: account, regions, pagination, cross-origin `next` rejection, `429` retry, kubeconfig redaction | `CloudImportDialog` renders rows, warnings, dedup `"Already imported"`, imports selected |
| `prism-provider-aws` | Official **AWS SigV4 test-suite vectors**, INI parser for `~/.aws/*`, XML parsing (`roxmltree`), EKS exec kubeconfig builder (zero tokens) | Loopback `TcpListener`: STS, RDS, ElastiCache, EC2, EKS, S3, SQS, CloudWatch Logs, partial `AccessDenied` warning resilience | `CloudPanel` category tabs + jump to `LogPanel` |
| `prism-provider-gcp` | JWT header/claims format, RS256 verification with `ring`, `token_uri` validation, ADC parser | Loopback token exchange + TTL cache + Cloud SQL/GKE/GCS/Logging pagination | GCP auth form validates path without reading key at UI startup |
| `prism-provider-azure` | `nextLink` origin pinning, KQL query bounding (`take 500`), ARM DTO mappers | Loopback Entra ID OAuth2 + ARM resource discovery + `429` backoff | Azure auth form redacts `client_secret` in `Debug` |
| `schema_diff.rs` | Missing table/col/index/FK, type mismatch, safe SQL generation (no runnable `DROP`) | N/A | Side-by-side diff view & Copy SQL |
| `incident_report.rs` | Secret/PII redaction, evidence formatting, `NOT EXECUTED` banner | N/A | Export button produces valid Markdown |
| `updater.rs` | Semver compare, pre-release filter, SHA-256 mismatch hard-fail | Loopback GitHub release JSON + checksum file | Update notice respects opt-out |

### 9.2 Live CLI & Cloud Smoke Test Checklist (Manual / Optional CI)

- [ ] `claude --version` + `prism` Claude Code CLI bridge against local Demo PG (confirm disallowed tools truly cannot run `Bash`/`Edit`).
- [ ] `codex --version` + `prism` Codex CLI bridge against local Demo PG (confirm `--sandbox read-only` + MCP works).
- [ ] `prism --mcp-stdio --env dev` attached to Claude Desktop using snippet generated by **Copy MCP Config**.
- [ ] DigitalOcean read-only PAT: discover Managed PG + DOKS + Droplet + import into Explorer.
- [ ] AWS read-only IAM key + IAM profile: verify STS identity, RDS Postgres (with Neon-like `VerifyFull` + private-VPC SSH note), ElastiCache Redis (`rediss://`), EKS exec kubeconfig, CloudWatch Logs in `LogPanel` + AI root-cause.
- [ ] Windows fresh install via `scripts/package-windows.ps1`: verify red Prism icon in Explorer, taskbar, Start Menu, and Desktop shortcut.

### 9.3 Mandatory CI Verification Gates (Every Branch & PR)

```sh
cargo fmt --all -- --check
./scripts/check-tls-deps.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

When modifying `website/`:

```sh
cd website && npm run check && npm run build
```

---

## 10. Phased Execution Roadmap, Branch Plan & Effort Estimates

Follow Prism's GitHub Flow: every phase ships on its own topic branch targeting `main`, with Conventional Commits and green CI gates.

```mermaid
flowchart LR
    T1A["Phase 1A\nfeat/conn-uri-parser\n(1 day)"] --> T1B["Phase 1B\nfeat/ai-model-picker-mcp-copy\n(1-2 days)"]
    T1B --> T1C["Phase 1C\nfeat/ssh-tls-sni-parity\n(1-2 days)"]
    T1C --> T2A["Phase 2A\nfeat/cloud-core-digitalocean\n(3-5 days)"]
    T2A --> T2B["Phase 2B\nfeat/cloud-aws-sigv4\n(1-2 weeks)"]
    T2B --> T2C["Phase 2C\nfeat/cloud-gcp-azure\n(2-3 weeks)"]
    T2B --> T3["Phase 3\nfeat/clickhouse-kafka-opensearch\n(2-3 weeks)"]
    T2C --> T4["Phase 4\nfeat/schema-diff-reports-updater\n(1-2 weeks)"]
```

| Phase | Branch | Deliverables | Breaking Trait Changes? | Est. Effort |
| --- | --- | --- | --- | ---: |
| **0A (Audit & Baseline)** | *(read-only)* | Inspect Git state, working tree, divergence from `origin/main`, and run baseline quality gates (`fmt`, `check-tls-deps.sh`, `clippy`, `cargo test --workspace`). **No feature code.** | None | 0.25 day |
| **0B (Packaging & Cleanup)** | `chore/windows-packaging-and-cleanup` | Remove unused `tempfile` warning in `prism-terminal` and add `scripts/package-windows.ps1` (distinct deliverable from 0A) | None | 0.25 day |
| **1A** | `feat/conn-uri-parser` | `conn_uri.rs` + `ConnectionDialogView` Paste URI auto-fill + `ServicePicker` shortcut | None | 1 day |
| **1B** | `feat/ai-model-picker-mcp-copy` | `model_list.rs` live `/models` dropdown (independent service/callback) + `mcp_config.rs` 1-click Copy MCP Config + Save & Test UX | None (`AiAssistant` untouched) | 1–2 days |
| **1C** | `feat/ssh-tls-sni-parity` | `tls_server_name` in MySQL, MSSQL, Redis, MongoDB + tunneled **Test Connection** | None | 1–2 days |
| **1D** | `feat/sql-ergonomics` | Unsaved SQL tab persistence, Saved Query folders/tags, ER Diagram Mermaid/SVG/PNG export | None | 2–3 days |
| **2A (Design Review Only)** | *(docs PR)* | Evaluate `CloudAccountProvider` contract (auth lifecycle, async, cancellation, pagination, rate limits, error mapping, capabilities, testability, compat, exhaustive matches) and **wait for explicit maintainer approval** — **zero public trait/enum code merged yet** | Design review gate | 0.5–1 day |
| **2B (DigitalOcean Prototype)** | `feat/cloud-core-digitalocean` | **Starts only after Phase 2A approval.** Minimal read-only DigitalOcean discovery (PAT auth, account identity, Droplets, Managed DBs, K8s clusters, pagination, rate limits, mocked HTTP tests, permissions doc). **No AWS/GCP/Azure in this phase.** | Yes (additive trait + `ServiceKind::DigitalOcean`) | 3–5 days |
| **2C (AWS / GCP / Azure)** | `feat/cloud-aws-sigv4`, `feat/cloud-gcp`, `feat/cloud-azure` | Pure-Rust AWS SigV4, GCP `ring` RS256 JWT + ADC, Azure Entra ID + ARM + Log Analytics KQL (separate PRs per vendor) | Yes (`ServiceKind::Aws`/`Gcp`/`Azure`, auth variants) | 3–5 weeks |
| **3** | `feat/clickhouse` / `feat/kafka` / `feat/opensearch` | ClickHouse HTTP, Kafka REST/pure-Rust, OpenSearch REST | Yes (`ServiceKind` + `Dialect::ClickHouse`) | 2–3 weeks |
| **4** | `feat/schema-diff-and-reports` | Dev-vs-Prod Schema Diff + safe migration SQL + Redacted Incident Report Exporter | None | 1 week |
| **5** | `feat/auto-updater-and-packaging` | GitHub Releases auto-updater (`SHA256SUMS.txt`), Authenticode CI signing, Winget/Scoop/Homebrew/AppImage manifests | None | 1 week |

### Immediate Recommended Milestone (`v0.2.0`)

Bundle **Phase 0 + Phase 1A + Phase 1B + Phase 1C** as **`v0.2.0`**:
- Zero `prism-core` public trait breaks.
- Huge daily UX leap (Paste URI, live `/models` picker, Copy MCP Config, full SSH TLS parity, clean Windows icon packaging script).
- Rock-solid base for **`v0.3.0`** (Cloud Discovery MVP: DigitalOcean + AWS!).

---

## 11. Risk Register, Open Design Decisions & Approval Checklist

### 11.1 Risk Register

| Risk | Likelihood | Impact | Mitigation |
| --- | --- | --- | --- |
| Official `aws-sdk` or Kafka crate accidentally introduces `aws-lc-rs`/`openssl` | Medium | High | Strictly use `prism-provider-http` + locked `hmac`/`sha2`/`ring`; CI runs `scripts/check-tls-deps.sh` |
| AWS/GCP/Azure API schema drift across API versions | Medium | Low | Pin explicit `api-version` / `Version=` query params; tolerant `#[serde(default)]` DTOs; fixture-backed unit tests |
| `mysql_async 0.37.1` / `tiberius` TLS override limitations over `127.0.0.1` SSH forward | Medium | Medium | Prototype during Phase 1C; fall back to wrapping the raw TCP stream in `tokio_rustls` with shared `ServerNameOverrideVerifier` if crate API lacks custom SNI setter |
| Huge AWS accounts slow down Discovery Wizard | Medium | Low | User-selected regions, semaphore concurrency cap (4), cancel button, `MAX_PAGES` cap |
| Kubeconfig `exec` plugin missing (`aws` / `gke-gcloud-auth-plugin` not installed) | High | Low | Detect binary via `PATH` during import draft and display clear inline install note instead of cryptic terminal failure |
| Windows SmartScreen blocks unsigned installer | High (until signed) | Medium | Apply for SignPath Foundation OSS signing or Azure Trusted Signing during Phase 5; publish `SHA256SUMS.txt` on every release |
| User accidentally imports Prod cloud DB as writable | Low | Critical | Hard default `Environment::Prod` + `read_only = true` on all `prod`-tagged or ambiguous resources; require explicit opt-out checkbox in dialog |
| Local `claude`/`codex` CLI flags change in future CLI releases | Medium | Medium | Add version check + graceful error message pointing to API/Ollama presets + live smoke test script |

### 11.2 Open Design Decisions to Confirm Before Coding Track 2

1. **Explorer Grouping for Cloud Resources:** Group imported RDS/EKS/S3 profiles nested under their parent AWS/DO/GCP/Azure node, OR keep a flat environment list with a subtle vendor badge (`aws · prod`)? *(Recommended: flat by `Environment` with subtle parent/vendor badge first — avoids changing Explorer tree drag/sort invariants; add optional group-by-cloud toggle later!)*
2. **Track 1B `AiAssistant` Trait:** Add `list_models` as a default method on `prism_core::AiAssistant` (cleanest long-term), OR inject a separate `ModelLister` callback in `AppServices` so `AiAssistant` stays untouched?
3. **Kafka v1 Strategy:** Ship Kafka via **HTTP/REST Proxy (Redpanda Console / Confluent REST v3)** first (zero new deps, instant TLS compliance), or evaluate a pure-Rust Kafka TCP wire crate directly?
4. **AWS SSO v1:** Start with **Static/Temporary Keys + `~/.aws/credentials` INI profile picker** (and show `"Run aws sso login or paste STS keys"` when SSO detected), adding full OIDC device-flow SSO in a follow-up PR? *(Recommended)*
5. **Cloud Workspace Crates:** One crate per vendor (`prism-provider-digitalocean`, `prism-provider-aws`, `prism-provider-gcp`, `prism-provider-azure`) so users/maintainers can reason about each vendor cleanly and parallel compiles stay fast. *(Recommended)*

### 11.3 Pre-Coding Approval Checklist

- [ ] Confirm starting with **Phase 0 + Track 1 (`feat/conn-uri-parser`, `feat/ai-model-picker-mcp-copy`, `feat/ssh-tls-sni-parity`)** for `v0.2.0`.
- [ ] Approve adding `CloudAccountProvider` + `as_cloud()` in `prism-core` (`crates/core/src/cloud.rs`) before starting Phase 2A.
- [ ] Approve adding `ServiceKind::{DigitalOcean, Aws, Gcp, Azure}` and cloud `AuthMethod` variants before starting Phase 2A/2B/2C.
- [ ] Approve promoting already-locked `hmac`, `sha2`, `hex`, `base64`, `ring`, `url` into root `[workspace.dependencies]` (zero new crates downloaded to `Cargo.lock`!).
- [ ] Confirm whether to merge the currently stacked feature branches (`feat/redis-tls` → … → `test/ai-copilot-coverage`) into `main` via PR **before** cutting Track 1 branches.

---

<div align="center">

*Prism — Native Rust + GPUI Infrastructure Workbench · Pure `rustls` + `ring` · Zero Telemetry · Built by Ritesh Kumar Singh (`@neutron420`)*

</div>

---

## Appendix A — Exact Current Codebase Reference Map

Quick-jump index linking every planned capability directly to verified repository paths.

### A.1 `prism-core` (`crates/core/src/`) Touchpoints

| Track / Feature | Existing File | Planned Change |
| --- | --- | --- |
| Universal URI parser | *(new)* `conn_uri.rs` | Pure parser supporting Postgres, MySQL/MariaDB, MSSQL, Redis/`rediss`, MongoDB/SRV, SQLite, S3/MinIO |
| MongoDB URI reuse | `mongo_uri.rs` | Reuse existing `split_userinfo`, `has_userinfo`, `is_srv_uri`, `query_param` helpers from `conn_uri.rs` |
| Exports & re-exports | `lib.rs` | Export `conn_uri`, `mcp_config`, `cloud`, `schema_diff`, `incident_report`, `updater` |
| Profile extensions | `profile.rs` | `ServiceKind` cloud/data variants, `AuthMethod` cloud variants, `SecretKey::for_cloud_*`, `cloud_parent_id`, `cloud_resource_id` |
| Capability traits | `provider.rs` | Optional `as_cloud()` accessor on `ConnectionProvider` (**Ask first!**) |
| AI config / models | `ai.rs` | Optional `list_models()` helper or default method (**Ask first!**) |
| SQL guard dialect | `sql_guard.rs` | Track 3: `Dialect::ClickHouse` read-only statement validation |
| Query history folders | `query_history.rs` | `#[serde(default)] folder: Option<String>`, `tags: Vec<String>` on `SavedQuery` |
| ER diagram export | `diagram.rs` | Pure-Rust `to_mermaid(&DiagramSchema) -> String` formatter |
| Shared redaction | `redact.rs` | Reused unchanged by `conn_uri`, `cloud`, `incident_report`, `updater`, and cloud `LogStreamProvider`s |

### A.2 `prism-ai` (`crates/ai/src/`) Touchpoints

| Track / Feature | Existing File | Planned Change |
| --- | --- | --- |
| Live `/models` fetcher | *(new)* `model_list.rs` | OpenAI, Gemini (`models/` prefix strip), Anthropic, Ollama, LM Studio with 5s timeout |
| MCP config exporter | *(core)* `crates/core/src/mcp_config.rs` | Shared across AI Settings dialog and `Ctrl+K` Command Palette |
| Cloud Copilot tools | *(new)* `tools/cloud.rs` | Strictly read-only `cloud_list_accounts`, `cloud_list_resources`, `cloud_describe_resource`, `cloud_logs_tail` |
| MCP registration | `mcp.rs` | Add 4 read-only cloud tools; enforce `never_send_row_values` & fail-closed `Prod` on `prism_cloud_logs_tail` |
| Policy checks | `policy.rs` | Add `scope_has_cloud(scope)` and enforce `Environment` isolation on cloud tool calls |
| Local detection reuse | `local_detect.rs` | Reuse `parse_ollama_tags` and `parse_openai_models` inside `model_list.rs` |

### A.3 `prism-ui` (`crates/ui/src/`) Touchpoints

| Track / Feature | Existing File | Planned Change |
| --- | --- | --- |
| Paste URI bar | `dialogs/connection_dialog.rs` | Masked URI input, **Fill** button, auto-clear after fill, inline notices |
| Paste URI shortcut | `dialogs/service_picker_dialog.rs` | `"Paste Connection URI…"` entry + **Cloud Accounts** section |
| Model Picker + MCP Copy | `dialogs/ai_settings_dialog.rs` | **Refresh** models button, selectable popover list, deprecation hint, **External MCP Clients** copy card |
| Command Palette commands | `dialogs/command_palette.rs` | `"Paste connection URI"`, `"Copy MCP config (Dev)"`, `"Discover cloud resources"`, `"Compare schemas"` |
| Cloud Discovery Wizard | *(new)* `dialogs/cloud_import_dialog.rs` | Multi-region scan, partial warnings, dedup badge, `PROD · RO` default lock, batch import |
| Cloud Account Panel | *(new)* `panels/cloud_panel.rs` | Account identity header, resource category tabs, jump to SQL/K8s/S3/Logs/SSH |
| Schema Diff Panel | *(new)* `panels/schema_diff_panel.rs` | Side-by-side table/column/index/FK diff, Copy safe SQL, Open in SQL Console |
| History folders | `panels/history_view.rs` | Folder filter chips and tag pills |
| ER diagram export | `panels/diagram_panel.rs` | **Export Mermaid / SVG / PNG** toolbar buttons |
| Incident report export | `copilot/mod.rs` & `copilot/scope_bar.rs` | **Export Report** action invoking `incident_report.rs` + `redact_secrets` |
| Service brand SVGs | `icons.rs` + `assets/services/` | Add `digitalocean.svg`, `aws.svg`, `gcp.svg`, `azure.svg`, `clickhouse.svg`, `kafka.svg`, `opensearch.svg` |
| Update banner | `workspace_view.rs` | Non-intrusive dismissible update badge when opt-in updater finds a verified newer release |

### A.4 Provider Crates & App Entry Point Touchpoints

| Crate / File | Planned Change |
| --- | --- |
| `crates/providers/postgres/src/tls.rs` | Already implements `ServerNameOverrideVerifier` — extract/document shared helper pattern for MySQL/MSSQL/Redis |
| `crates/providers/mysql/src/{config,provider}.rs` | Wire `profile.tls_server_name` SNI override for SSH-tunneled `VerifyFull` |
| `crates/providers/mssql/src/provider.rs` | Wire `profile.tls_server_name` SNI override for SSH-tunneled `VerifyFull` |
| `crates/providers/redis/src/{config,provider}.rs` | Wire `profile.tls_server_name` SNI override for SSH-tunneled `rediss://` |
| `crates/providers/mongodb/src/config.rs` | Document/wire standalone direct-connection `tls_server_name` over SSH |
| `crates/providers/digitalocean` *(new)* | Track 2A MVP |
| `crates/providers/aws` *(new)* | Track 2B pure-Rust SigV4 + 9 read-only AWS service adapters |
| `crates/providers/gcp` *(new)* | Track 2C `ring` RS256 JWT + ADC + 7 read-only GCP service adapters |
| `crates/providers/azure` *(new)* | Track 2C Entra ID + ARM + 9 read-only Azure service adapters |
| `crates/providers/clickhouse` *(new)* | Track 3 HTTP SQL provider |
| `crates/providers/kafka` *(new)* | Track 3 HTTP proxy v1 / audited pure-Rust wire v2 |
| `crates/providers/opensearch` *(new)* | Track 3 REST JSON document/search provider |
| `crates/app/src/main.rs` | Register new provider factories in `register_providers(demo)` (shared by GUI & `--mcp-stdio`!) |
| `crates/terminal/Cargo.toml` | Remove unused `tempfile` warning |
| `scripts/package-windows.ps1` *(new)* | Standardized local dist build + `rcedit-x64.exe` icon stamp + Inno Setup + SHA-256 printout |

---

## Appendix B — Reference Wire Payloads & Expected Mappings

Concrete JSON/XML fixtures to copy directly into provider unit tests (`#[cfg(test)]`).

### B.1 DigitalOcean `GET /v2/databases?per_page=200`

```json
{
  "databases": [
    {
      "id": "9cc10173-e9ea-4176-9dbc-a4cee4c4ff30",
      "name": "orders-prod-pg",
      "engine": "pg",
      "version": "16",
      "status": "online",
      "region": "nyc3",
      "size": "db-s-2vcpu-4gb",
      "tags": ["prod", "orders"],
      "connection": {
        "host": "orders-prod-pg-do-user-123.db.ondigitalocean.com",
        "port": 25060,
        "user": "doadmin",
        "database": "defaultdb",
        "ssl": true
      }
    }
  ],
  "links": {
    "pages": {
      "next": "https://api.digitalocean.com/v2/databases?page=2&per_page=200"
    }
  },
  "meta": { "total": 201 }
}
```

**Expected `DiscoveredResource`:**
- `vendor`: `CloudVendor::DigitalOcean`
- `kind`: `CloudResourceKind::ManagedPostgres`
- `name`: `"orders-prod-pg"`
- `region`: `"nyc3"`
- `endpoint_host`: `Some("orders-prod-pg-do-user-123.db.ondigitalocean.com")`
- `port`: `Some(25060)`
- `default_database`: `Some("defaultdb")`
- `suggested_environment`: `Environment::Prod` (matched tag `"prod"` and name `"-prod-"`)
- `importable`: `true`
- **Imported profile:** `read_only = true`, `tls = TlsMode::VerifyFull`, username `"doadmin"`, password **blank** (user enters or keeps in OS keyring; **never** read/written from DO response!).

### B.2 AWS STS `GetCallerIdentity` Response XML

```xml
<GetCallerIdentityResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/">
  <GetCallerIdentityResult>
    <Arn>arn:aws:iam::123456789012:user/prism-readonly</Arn>
    <UserId>AIDACKCEVSQ6C2EXAMPLE</UserId>
    <Account>123456789012</Account>
  </GetCallerIdentityResult>
  <ResponseMetadata>
    <RequestId>01234567-89ab-cdef-0123-456789abcdef</RequestId>
  </ResponseMetadata>
</GetCallerIdentityResponse>
```

**Parsed with `roxmltree::Document::parse`:**
- `account_id`: `"123456789012"`
- `principal`: `Some("arn:aws:iam::123456789012:user/prism-readonly")`

### B.3 AWS RDS `DescribeDBInstances` Response XML

```xml
<DescribeDBInstancesResponse xmlns="http://rds.amazonaws.com/doc/2014-10-31/">
  <DescribeDBInstancesResult>
    <DBInstances>
      <DBInstance>
        <DBInstanceIdentifier>billing-prod</DBInstanceIdentifier>
        <Engine>aurora-postgresql</Engine>
        <EngineVersion>16.4</EngineVersion>
        <DBInstanceStatus>available</DBInstanceStatus>
        <MasterUsername>prism_ro</MasterUsername>
        <DBName>billing</DBName>
        <DBInstanceClass>db.r7g.large</DBInstanceClass>
        <PubliclyAccessible>false</PubliclyAccessible>
        <Endpoint>
          <Address>billing-prod.cluster-abc123.us-east-1.rds.amazonaws.com</Address>
          <Port>5432</Port>
        </Endpoint>
        <TagList>
          <Tag><Key>environment</Key><Value>production</Value></Tag>
        </TagList>
      </DBInstance>
    </DBInstances>
  </DescribeDBInstancesResult>
</DescribeDBInstancesResponse>
```

**Expected `CloudImportDraft` notes:**
- `Environment::Prod`, `read_only = true`, `TlsMode::VerifyFull`
- Note: `"Private VPC instance (PubliclyAccessible=false) — enable SSH Tunnel through a bastion EC2 instance in us-east-1."`

### B.4 AWS CloudWatch Logs `FilterLogEvents` Response JSON

```json
{
  "events": [
    {
      "logStreamName": "2026/12/30/[$LATEST]9ab3c1",
      "timestamp": 1798620000000,
      "message": "ERROR connection timeout host=db.internal Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.secret.sig\n",
      "ingestionTime": 1798620000500,
      "eventId": "380000000000000000000001"
    }
  ],
  "nextToken": "eyJuZXh0IjoxfQ=="
}
```

**After `redact_secrets`:** JWT token is scrubbed before reaching `Copilot`, `MCP`, or `incident_report`.

### B.5 AWS Official SigV4 Verification Vector (Baseline)

```text
Test vector: get-vanilla-query-order-key-case
Service:     service
Region:      us-east-1
Timestamp:   20150830T123600Z
Access Key:  AKIDEXAMPLE
Secret Key:  wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY
Method:      GET
Endpoint:    https://example.amazonaws.com/?Param2=value2&Param1=value1
Headers:     Host: example.amazonaws.com
             X-Amz-Date: 20150830T123600Z

Expected Canonical Query:
Param1=value1&Param2=value2

Expected Credential Scope:
20150830/us-east-1/service/aws4_request

Expected SignedHeaders:
host;x-amz-date
```

`crates/providers/aws/src/sigv4.rs` MUST verify exact byte-for-byte signature match against the canonical AWS SigV4 test suite vectors.

### B.6 GCP `service_account.json` (Fields Read Lazily; Never Copied)

```json
{
  "type": "service_account",
  "project_id": "my-prod-project",
  "private_key_id": "<ignored>",
  "private_key": "-----BEGIN PRIVATE KEY-----\n...\n-----END PRIVATE KEY-----\n",
  "client_email": "prism-viewer@my-prod-project.iam.gserviceaccount.com",
  "token_uri": "https://oauth2.googleapis.com/token"
}
```

Only `project_id`, `client_email`, `private_key` (in memory during RS256 sign only), and validated `token_uri` are read.

### B.7 Azure ARM `Microsoft.DBforPostgreSQL/flexibleServers`

```json
{
  "value": [
    {
      "id": "/subscriptions/00000000-0000-0000-0000-000000000001/resourceGroups/rg-prod/providers/Microsoft.DBforPostgreSQL/flexibleServers/orders-pg",
      "name": "orders-pg",
      "location": "eastus",
      "tags": { "env": "prod" },
      "properties": {
        "fullyQualifiedDomainName": "orders-pg.postgres.database.azure.com",
        "version": "16",
        "state": "Ready",
        "administratorLogin": "pgadmin"
      }
    }
  ],
  "nextLink": null
}
```

### B.8 OpenAI / Gemini / Anthropic `/models` Responses

**Gemini (`GET https://generativelanguage.googleapis.com/v1beta/openai/models`):**

```json
{
  "object": "list",
  "data": [
    { "id": "models/gemini-3.5-flash-lite", "object": "model" },
    { "id": "models/text-embedding-004", "object": "model" }
  ]
}
```

Parser strips `models/` prefix and drops `embedding` → returns `["gemini-3.5-flash-lite"]`.

**Anthropic (`GET https://api.anthropic.com/v1/models`):**

```json
{
  "data": [
    { "id": "claude-sonnet-4-5", "display_name": "Claude Sonnet 4.5", "created_at": "2025-09-29T00:00:00Z" }
  ],
  "has_more": false
}
```

---

## Appendix C — Rust Implementation Skeletons

Ready-to-adapt reference skeletons following Prism's exact conventions (zero `unsafe`, `thiserror`, custom redacting `Debug`, `rustls` + `ring` only).

### C.1 Pure Environment Classifier (`crates/core/src/cloud.rs`)

```rust
/// Classifies a cloud resource into `Dev`, `Test`, or `Prod`.
///
/// Deliberately biases ambiguous `prod`/`prd`/`live` indicators toward [`Environment::Prod`]
/// so production resources default to `read_only = true` during import.
pub fn classify_environment(name: &str, tags: &[(String, String)]) -> Environment {
    for (key, value) in tags {
        let k = key.trim().to_ascii_lowercase();
        if matches!(k.as_str(), "env" | "environment" | "stage" | "tier" | "app-env") {
            let v = value.trim().to_ascii_lowercase();
            if v.contains("prod") || v == "prd" || v.contains("live") {
                return Environment::Prod;
            }
            if v.contains("stag") || v.contains("qa") || v.contains("uat") || v.contains("test") {
                return Environment::Test;
            }
            if v.contains("dev") || v.contains("sandbox") || v.contains("local") {
                return Environment::Dev;
            }
        }
    }

    let lower = name.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(['-', '_', '.', '/', ' '])
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.iter().any(|t| matches!(*t, "prod" | "production" | "prd")) {
        return Environment::Prod;
    }
    if tokens.iter().any(|t| matches!(*t, "staging" | "stage" | "qa" | "uat" | "test")) {
        return Environment::Test;
    }
    Environment::Dev
}
```

### C.2 Origin-Pinned Pagination Guard (Shared Pattern for DO / GCP / Azure)

```rust
/// Verifies that a server-supplied pagination URL stays strictly on the expected HTTPS origin.
///
/// Prevents SSRF and Bearer-token exfiltration if a response contains a rogue `next` / `nextLink`.
pub fn validate_next_page_url(next: &str, expected_host: &str) -> Result<String, String> {
    let trimmed = next.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| "invalid pagination URL".to_string())?;
    if parsed.scheme() != "https" {
        return Err("pagination URL must use https".to_string());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "pagination URL is missing host".to_string())?;
    if !host.eq_ignore_ascii_case(expected_host) {
        return Err(format!(
            "rejected unexpected pagination host `{host}` (expected `{expected_host}`)"
        ));
    }
    Ok(trimmed.to_string())
}
```

### C.3 Pure-Rust SigV4 Key Derivation Helper (`crates/providers/aws/src/sigv4.rs`)

```rust
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts keys of any length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// Derives the SigV4 signing key without storing or logging the secret access key.
pub(crate) fn derive_signing_key(
    secret_access_key: &str,
    date_stamp: &str,
    region: &str,
    service: &str,
) -> [u8; 32] {
    let prefixed = format!("AWS4{secret_access_key}");
    let k_date = hmac_sha256(prefixed.as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    hmac_sha256(&k_service, b"aws4_request")
}
```

### C.4 Connection URI Authority Splitter (Handles Raw `@` in Passwords)

```rust
/// Splits `user:pass@host:port` at the **last** `@` so unencoded `@` inside passwords works.
pub(crate) fn split_authority(authority: &str) -> (Option<&str>, &str) {
    match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    }
}

/// Maps libpq `sslmode` values to Prism [`TlsMode`].
pub(crate) fn map_pg_sslmode(value: &str) -> TlsMode {
    match value.trim().to_ascii_lowercase().as_str() {
        "disable" | "allow" => TlsMode::Disable,
        "prefer" => TlsMode::Prefer,
        "require" | "verify-ca" => TlsMode::Require,
        "verify-full" => TlsMode::VerifyFull,
        _ => TlsMode::Prefer,
    }
}
```

### C.5 MCP Config Control-Character Guard (`crates/core/src/mcp_config.rs`)

```rust
pub fn validate_exe_path(path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Prism executable path must not be empty.".to_string());
    }
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err("Executable path contains invalid control characters.".to_string());
    }
    Ok(trimmed.to_string())
}
```

---

## Appendix D — Verified `ServiceKind` Exhaustive Match Impact Checklist

Exact files in the current workspace referencing `ServiceKind::Postgres` (audit each when adding `DigitalOcean`, `Aws`, `Gcp`, `Azure`, `ClickHouse`, `Kafka`, or `OpenSearch`):

### D.1 `prism-core`
- `crates/core/src/profile.rs` (`ALL`, `label`, `default_port`, `supports_tls_mode`, `allows_empty_username`, `supported_auth`)
- `crates/core/src/provider.rs`
- `crates/core/src/storage.rs`
- `crates/core/src/query_history.rs`
- `crates/core/src/error.rs`
- `crates/core/src/import/datagrip.rs`
- `crates/core/src/import/dbeaver.rs`

### D.2 `prism-ai`
- `crates/ai/src/policy.rs` (`dialect_for_kind` for `ClickHouse`; cloud capability helper)
- `crates/ai/src/tools/sql.rs`
- `crates/ai/src/tools/workspace.rs`
- `crates/ai/src/mcp.rs`
- `crates/ai/src/cli_bridge.rs`
- `crates/ai/src/agent_tests.rs`

### D.3 `prism-ui`
- `crates/ui/src/icons.rs` (`services::ALL`, `service_icon`, `service_icon_path`)
- `crates/ui/src/connections.rs` (`implicit_default_database`)
- `crates/ui/src/service_menu.rs` (`SERVICE_GROUPS`)
- `crates/ui/src/session.rs`
- `crates/ui/src/workspace_view.rs`
- `crates/ui/src/explorer/mod.rs`, `model.rs`, `row.rs`
- `crates/ui/src/dialogs/service_picker_dialog.rs`
- `crates/ui/src/dialogs/connection_dialog.rs`
- `crates/ui/src/dialogs/command_palette.rs`
- `crates/ui/src/dialogs/database_picker_dialog.rs`
- `crates/ui/src/dialogs/datagrip_import_dialog.rs`
- `crates/ui/src/dialogs/dbeaver_import_dialog.rs`
- `crates/ui/src/dialogs/role_dialog.rs`
- `crates/ui/src/panels/sql_panel.rs`
- `crates/ui/src/panels/diagram_panel.rs`
- `crates/ui/src/copilot/mod.rs`

### D.4 App & Existing Providers
- `crates/app/src/main.rs` (`register_providers`)
- `crates/app/src/demo/postgres.rs`
- `crates/providers/kubernetes/src/{config,factory}.rs`
- `crates/providers/mongodb/src/lib.rs`
- `crates/providers/mssql/src/{config,provider}.rs`
- `crates/providers/postgres/src/{config,provider}.rs`
- `crates/providers/redis/src/{config,provider}.rs`

*(Note: When adding cloud providers, keep `SERVICE_GROUPS` test indices stable by appending the new **Cloud Accounts** group at the end of `SERVICE_GROUPS`, just as `MySql`/`Sqlite` were appended cleanly to `Databases`.)*

---

## Appendix E — Additional UI Component Wireframes

### E.1 AI Settings Dialog — Live Model Picker + Copy MCP Config

```text
┌──────────────────────────────────────────────────────────────────────┐
│ AI Settings                                                      [×] │
├──────────────────────────────────────────────────────────────────────┤
│ Provider presets:                                                    │
│ [OpenAI] [Anthropic] [Gemini] [Ollama] [LM Studio] [Claude] [Codex]  │
│                                                                      │
│ Model                                                                │
│ ┌────────────────────────────────────────────────────┐ ┌───────────┐ │
│ │ gemini-3.5-flash-lite                          [▾] │ │ ↻ Refresh │ │
│ └────────────────────────────────────────────────────┘ └───────────┘ │
│ ▾ Available models from endpoint (3)                                 │
│   ● gemini-3.5-flash-lite   (fast · recommended)                     │
│     gemini-3.5-flash                                                 │
│     gemini-2.5-pro                                                   │
│                                                                      │
│ ▸ External MCP Clients (Claude Desktop · Cursor · Codex · VS Code)   │
│   Env: [DEV] [TEST] [PROD]     Client: [Claude Desktop ▾]  [Copy]    │
│   ┌────────────────────────────────────────────────────────────────┐ │
│   │ { "mcpServers": { "prism-dev": { "command": "...", ... } } }   │ │
│   └────────────────────────────────────────────────────────────────┘ │
│   Read-only · Metadata-only · Prod fails closed on data/log reads.   │
├──────────────────────────────────────────────────────────────────────┤
│ Tool calling: [Native]                  [Test tool calling]          │
│                                             [Cancel]  [Save & Test]  │
└──────────────────────────────────────────────────────────────────────┘
```

### E.2 Cloud Account Panel (`crates/ui/src/panels/cloud_panel.rs`)

```text
┌──────────────────────────────────────────────────────────────────────┐
│ ☁ prod-aws  ·  123456789012  ·  arn:.../prism-ro     [Discover] [↻]  │
├──────────────────────────────────────────────────────────────────────┤
│ [Databases 4] [K8s 2] [Storage 7] [Queues 3] [VMs 5] [Logs 12]       │
│ Region: [All ▾]   Filter: [ billing...                    ]          │
├──────────────────────────────────────────────────────────────────────┤
│ NAME                  ENGINE/TYPE     REGION      STATUS    ACTION   │
│ billing-prod          aurora-pg 16.4  us-east-1   available [Import] │
│ billing-replica       aurora-pg 16.4  us-east-1   available [Open]   │
│ billing-cache         valkey 8.0      us-east-1   available [Import] │
│ /aws/ecs/billing-api  CloudWatch Logs us-east-1   active    [Logs]   │
│ bastion-us-east       t4g.small       us-east-1   running   [SSH]    │
└──────────────────────────────────────────────────────────────────────┘
```

### E.3 Dev vs Prod Schema Diff Panel (`crates/ui/src/panels/schema_diff_panel.rs`)

```text
┌──────────────────────────────────────────────────────────────────────┐
│ Schema Diff:  [DEV · neon-dev ▾]  →  [PROD · neon-prod ▾]    [↻ Run] │
├──────────────────────────────────────────────────────────────────────┤
│ 2 tables changed · 1 missing index · 0 destructive auto-statements   │
│                                                                      │
│ + public.WebhookEvent (missing in PROD)              [Copy CREATE]   │
│ ~ public.Bookmark                                                    │
│   + column  archived_at timestamptz NULL                             │
│   + index   idx_bookmark_user_created (user_id, created_at DESC)     │
│   − column  legacy_flag (extra in PROD — commented only)             │
├──────────────────────────────────────────────────────────────────────┤
│ Reviewable SQL Preview (never executed automatically):               │
│ ┌──────────────────────────────────────────────────────────────────┐ │
│ │ ALTER TABLE "public"."Bookmark" ADD COLUMN "archived_at" ...;    │ │
│ │ CREATE INDEX "idx_bookmark_user_created" ON ...;                 │ │
│ │ -- MANUAL REVIEW: extra column "legacy_flag" exists only in PROD │ │
│ └──────────────────────────────────────────────────────────────────┘ │
│                                  [Copy SQL]  [Open in SQL Console]   │
└──────────────────────────────────────────────────────────────────────┘
```

### E.4 Non-Intrusive Auto-Update Banner

```text
┌──────────────────────────────────────────────────────────────────────┐
│ ℹ Prism v0.2.0 is available (current v0.1.2) · SHA-256 verified      │
│                                    [Release Notes] [Update] [Later]  │
└──────────────────────────────────────────────────────────────────────┘
```

---

## Appendix F — Windows Local Packaging Reference Script (`scripts/package-windows.ps1`)

Matches `.github/workflows/release.yml` exactly so every local build embeds the multi-resolution `prism.ico` (16–256px) into PE resource `#1` before running Inno Setup:

```powershell
param(
    [string]$Version = "0.1.2",
    [string]$RceditPath = ""
)

$ErrorActionPreference = "Stop"

# 1. Remove stale installers/portables so packaging can never pick up old output.
New-Item -ItemType Directory -Force dist | Out-Null
Remove-Item -Force dist\*.exe -ErrorAction SilentlyContinue

# 2. Build optimized single binary using the dist profile (ThinLTO + strip).
cargo build -p prism --profile dist
if ($LASTEXITCODE -ne 0) { throw "cargo build --profile dist failed ($LASTEXITCODE)" }
Copy-Item -Force target\dist\prism.exe dist\prism-windows-x86_64.exe

# 3. Stamp multi-resolution icon resource #1 + Windows PE version metadata.
if (-not $RceditPath) {
    $RceditPath = Join-Path $env:TEMP "rcedit-x64.exe"
    if (-not (Test-Path $RceditPath)) {
        Invoke-WebRequest `
            -Uri "https://github.com/electron/rcedit/releases/download/v2.0.0/rcedit-x64.exe" `
            -OutFile $RceditPath
    }
}
$winVer = "$Version.0"
& $RceditPath dist\prism-windows-x86_64.exe `
    --set-icon crates\app\assets\prism.ico `
    --set-version-string ProductName "Prism" `
    --set-version-string FileDescription "Prism" `
    --set-version-string OriginalFilename "prism-windows-x86_64.exe" `
    --set-file-version $winVer `
    --set-product-version $winVer
if ($LASTEXITCODE -ne 0) { throw "rcedit failed ($LASTEXITCODE)" }

# 4. Build per-user Inno Setup installer.
$iscc = @(
    (Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source),
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 (ISCC.exe) not found." }

& $iscc "/DAppVersion=$Version" packaging\windows\prism.iss
if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }

# 5. Print sizes and SHA-256 checksums.
Get-ChildItem dist\*.exe | ForEach-Object {
    $hash = (Get-FileHash $_.FullName -Algorithm SHA256).Hash
    "{0} | {1} bytes | {2:N2} MB | SHA256={3}" -f $_.Name, $_.Length, ($_.Length / 1MB), $hash
}
```

### F.1 Release Readiness Checklist (`v0.2.0` & `v0.3.0`)

- [ ] `cargo fmt --all -- --check` exits `0`.
- [ ] `./scripts/check-tls-deps.sh` exits `0` (zero `openssl`, `native-tls`, `aws-lc-rs`, `aws-lc-sys`).
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits `0`.
- [ ] `cargo test --workspace` exits `0` (all unit/integration/UI tests passing).
- [ ] No live credentials, personal emails, or internal hosts committed in code, fixtures, or docs.
- [ ] Fresh `Prism-Setup-<ver>.exe` tested on Windows 10/11: crisp red Prism icon visible in Explorer, taskbar, Start Menu, and Desktop shortcut.
- [ ] Release tag (`v0.2.0-pre` or `v0.2.0`) cut only from green `main` after maintainer approval.

---

<div align="center">

*Prism — Native Rust + GPUI Infrastructure Workbench · Pure `rustls` + `ring` · Zero Telemetry · Built by Ritesh Kumar Singh (`@neutron420`)*

</div>

---

## 12. Autonomous Engineering Execution Protocol, Stop Conditions & PR Standard

This section is the binding execution contract for human contributors and AI coding agents implementing the Prism `v0.2.0`+ roadmap defined in this document.

### 12.1 Source of Truth & Inspection Rules

1. Before writing any code, inspect:
   - `AGENTS.md`, `SECURITY.md`, `CONTRIBUTING.md`
   - Root `Cargo.toml` and `Cargo.lock`
   - Existing crate architecture, tests, and `.github/workflows/*`
   - `docs/CLOUD_PROVIDERS_PLAN.md`
2. **The live repository is the implementation source of truth.** This document is the design reference. Never assume a planned file, struct, trait, function, or dependency already exists.
3. If the repository differs from this specification, stop, investigate, and document the discrepancy before implementing.
4. Work **incrementally**: finish **one phase**, verify every gate, report results, and **wait for maintainer review** before starting the next phase.

### 12.2 Non-Negotiable Execution Rules

- Preserve existing working functionality; never delete or rewrite unrelated code.
- Never overwrite, discard, or force-push over user changes.
- Never perform destructive Git operations (`reset --hard`, `push --force`, `clean -fd`) without explicit approval.
- Never automatically merge PRs.
- Never commit secrets, credentials, tokens, or private keys.
- Never log raw connection URIs, passwords, PATs, or OAuth tokens (including in `Debug`, `Display`, or errors).
- Never weaken TLS certificate verification, never use `danger_accept_invalid_certs`, and never bypass `known_hosts` verification.
- Never introduce `openssl`, `openssl-sys`, `native-tls`, `aws-lc-rs`, `aws-lc-sys`, or official `aws-sdk-*` crates; preserve `rustls` + `ring`.
- Do not introduce `unsafe` Rust or unnecessary dependencies.
- Do not modify public `prism-core` traits without explicit maintainer approval.
- Never report a test as passed unless it actually ran and exited `0`.

### 12.3 Phase-by-Phase Execution Checklist & Acceptance Criteria

#### Phase 0A — Repository Audit & Baseline Report *(Read-Only)*
- Inspect current branch, commit hash, working tree cleanliness, divergence from `origin/main`, unique commits, and rebase safety.
- Preserve uncommitted user changes; do **not** rebase automatically if conflicts or lost work are possible.
- Fetch `origin/main` only when safe and appropriate.
- Run and record exact baseline results (separating pre-existing failures from new regressions):
  ```sh
  cargo fmt --all -- --check
  ./scripts/check-tls-deps.sh
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```
- **Gate:** Deliver baseline Repository Health Report and wait for approval before starting Phase 0B or Phase 1A.

#### Phase 0B — Packaging & Maintenance Cleanup (`chore/windows-packaging-and-cleanup`)
- Distinct deliverable from Phase 0A (passing `fmt` and tests does not mark packaging complete).
- Remove unused `tempfile` warning in `crates/terminal/Cargo.toml` (only if confirmed unused) and add `scripts/package-windows.ps1` matching `.github/workflows/release.yml`.
- **Gate:** All §5 checks + icon resource verification pass.

#### Phase 1A — Universal Connection URI Parser (`feat/conn-uri-parser`)
- Audit existing connection handling and `crates/core/src/mongo_uri.rs`; reuse helpers without breaking existing MongoDB behavior.
- Support: PostgreSQL, MySQL/MariaDB, MSSQL/SQL Server, Redis/`rediss`, MongoDB/`mongodb+srv`, SQLite/`file` (`:memory:` + Windows paths), and S3/MinIO **only if compatible with the existing profile model**.
- Enforce strict scheme validation, IPv4/IPv6/hostname parsing, valid port range (`1..=65535`), percent-decoding (reject malformed `%ZZ`), empty Redis username, TLS mapping, safe notices, redacted `Debug`/`Display`/errors, raw URI input cleared immediately after form fill, and zero raw URI persistence.
- Test parser independently (every scheme, malformed inputs, security/redaction, regressions) **before** wiring `connection_dialog.rs`.
- **Acceptance:** All parser & existing MongoDB tests pass; zero password leaks; existing connection workflows intact; all quality gates green.

#### Phase 1B — Live AI Model Picker + MCP Config Generator (`feat/ai-model-picker-mcp-copy`)
- Keep both features in cleanly separated modules:
  - **Model Picker (`crates/ai/src/model_list.rs`):** Live discovery for OpenAI-compatible, Gemini, Anthropic, Ollama, LM Studio (reusing `local_detect.rs` parsers), and CLI-managed providers. Filter non-chat models, sort sensibly, support manual entry, add **Refresh**, show loading/empty/error states, enforce **5-second timeout**, support `CancellationToken`, keep network I/O off the UI thread, redact keys from errors, and preserve the currently selected model when possible. Do **not** hardcode lists as a substitute for live discovery. Do **not** add a public `AiAssistant` trait method without explicit approval (prefer an independent service/callback).
  - **MCP Config Generator (`crates/core/src/mcp_config.rs`):** Valid configs for Claude Desktop, Claude Code CLI, Cursor, Codex CLI, and VS Code with proper JSON/TOML escaping, Windows paths with spaces, macOS/Linux paths, explicit `--env` selection, zero embedded secrets, metadata-only + read-only guarantees, control-char rejection, preview + **Copy** in AI Settings, and **never** auto-executing generated configs.
- **Acceptance:** All generated configs parse cleanly, Windows-space paths work, zero credentials exposed, existing MCP tests green, all quality gates green.

#### Phase 1C — SSH & TLS SNI Parity (`feat/ssh-tls-sni-parity`)
- Inspect PostgreSQL's `ServerNameOverrideVerifier` first.
- Implement consistent SNI, hostname verification, certificate-chain validation, explicit timeouts, and cancellation across **MySQL**, **MSSQL**, **Redis**, and **MongoDB**.
- Fix `ConnectionDialogView` **Test Connection** to open and reliably tear down a temporary SSH tunnel when SSH tunneling is enabled.
- Never silently fall back to insecure TLS, never use `danger_accept_invalid_certs`, and never bypass `known_hosts`.
- If a driver cannot safely support the required SNI override through its public API, **document the exact limitation** and evaluate a safe transport-level wrapper (`tokio_rustls`) before implementing any workaround.
- **Acceptance:** Mocked SSH/TLS tests pass; live tests that cannot run in CI are explicitly documented; all quality gates green.

#### Phase 2A — Cloud Provider Contract Review *(Design Gate — Zero Code)*
- Review `CloudAccountProvider` against real `prism-core` capability traits and profile models:
  - Authentication & credential lifecycle
  - Async execution & `CancellationToken`
  - Error handling & redaction
  - Provider capabilities & extensibility
  - Resource discovery, pagination & rate limiting
  - API versioning
  - Testability & mockability
  - Backward compatibility, environment separation & read-only enforcement
  - Relationship to `ConnectionProvider` and every affected public API / exhaustive match
- Deliver a concise design review document and **stop for explicit maintainer approval**.
- **Forbidden in Phase 2A:** Adding `CloudAccountProvider`, `as_cloud()`, or cloud `ServiceKind`/`AuthMethod` variants before approval is explicitly granted.

#### Phase 2B — DigitalOcean Minimal Read-Only Discovery Prototype (`feat/cloud-core-digitalocean`)
- **Starts only after Phase 2A approval.**
- Implement minimal read-only DigitalOcean discovery using `prism-provider-http`:
  - PAT authentication strictly via `SecretStore`/keyring (zero disk persistence, zero logging/`Debug`)
  - Account identity validation
  - Droplet, Managed Database, and Kubernetes cluster discovery
  - Origin-pinned pagination, `429` rate-limit handling, timeouts & `CancellationToken`
  - Clear authentication errors
  - Zero resource mutations; never auto-import `Prod` resources as writable
  - Mocked HTTP / fixture-based tests and documented required API permissions & limitations
- **Out of scope for Phase 2B:** AWS, GCP, and Azure integrations.

### 12.4 Mandatory Stop Conditions

Immediately pause the affected task and request maintainer approval if:

1. A public trait in `prism-core` must change.
2. A new dependency violates or may violate the `rustls` + `ring` TLS policy.
3. A breaking serialization change is required for `profiles.json`, `ai_settings.json`, `query_history.json`, or `session.json`.
4. Existing uncommitted user changes conflict with the implementation.
5. A secure TLS / hostname-verification implementation cannot be established.
6. This specification conflicts with the live repository architecture.
7. A destructive Git operation appears necessary.

Never invent a workaround to bypass a stop condition.

### 12.5 Pull Request Description Template (All 8 Required Sections)

Every PR targeting `main` must include:

```markdown
## 1. Summary
## 2. Motivation / Problem Solved
## 3. Architecture Decisions
## 4. Changed Files
## 5. Security Considerations
## 6. Tests Added
## 7. Commands Executed & Exact Results
## 8. Known Limitations
```

### 12.6 Phase Execution Report Template (Required After Every Phase)

1. **Phase completed**
2. **Git branch and commit**
3. **Files added and modified**
4. **New modules, interfaces, or features implemented**
5. **Architecture decisions**
6. **Tests executed and exact results**
7. **Security findings and checks (`check-tls-deps.sh`, secret audit)**
8. **Build failures or baseline issues (if any)**
9. **PR URL (if created)**
10. **Remaining tasks & proposed next action**

> **Starting Point:** Begin with **repository inspection and Phase 0A only**. Report the baseline and proposed next action, then proceed one approved phase at a time.
