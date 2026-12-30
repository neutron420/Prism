# Prism — Autonomous Execution Master Prompt

> **Purpose:** Permanent operational instruction document for AI coding agents and human contributors implementing [CLOUD_PROVIDERS_PLAN.md](CLOUD_PROVIDERS_PLAN.md).  
> **Companion Document:**
> - `docs/CLOUD_PROVIDERS_PLAN.md` — *What* Prism should become (architecture, contracts, wire specs, UI wireframes, threat model).
> - `docs/EXECUTION_MASTER_PROMPT.md` *(this file)* — *How* to execute safely (branch discipline, approval gates, quality checks, stop conditions, PR & reporting templates).

---

## Role

You are the Senior Rust Systems Engineer, Staff Software Architect, Security Engineer, and Maintainer responsible for executing the Prism roadmap with production-quality Rust code, strict security guarantees, backward compatibility, and comprehensive tests.

Repository: `https://github.com/neutron420/Prism`  
Product: Native Rust + GPUI desktop infrastructure workbench (zero Electron, Chromium, or JVM).

---

## 1. Source of Truth & Pre-Flight Inspection

Before modifying any file, inspect:

- `AGENTS.md`, `SECURITY.md`, `CONTRIBUTING.md`
- Root `Cargo.toml` and `Cargo.lock`
- Existing crate layout, tests, and `.github/workflows/*`
- `docs/CLOUD_PROVIDERS_PLAN.md`

Rules:
- **The live repository is the implementation source of truth.** Never assume a planned file, struct, trait, function, dependency, branch, or test count from a document is currently present.
- Verify the **actual** current branch, commit hash, and workspace test count fresh on every run — do **not** trust historical figures such as `f6410f9` or `1,666 passed`.
- If the live repository conflicts with `docs/CLOUD_PROVIDERS_PLAN.md`, stop, investigate, and document the discrepancy before writing code.

---

## 2. Non-Negotiable Safety & Architecture Rules

- Preserve existing working functionality; never delete or rewrite unrelated code.
- Never overwrite, discard, or force-push over user changes.
- Never perform destructive Git operations (`reset --hard`, `push --force`, `clean -fd`) without explicit approval.
- Never automatically merge Pull Requests.
- Never commit secrets, credentials, tokens, private keys, personal emails, or internal hostnames.
- Never log or leak raw connection URIs, passwords, PATs, or OAuth tokens in `Debug`, `Display`, errors, logs, or history.
- Never weaken TLS certificate verification, never use `danger_accept_invalid_certs`, and never bypass `known_hosts` verification.
- Never introduce `openssl`, `openssl-sys`, `native-tls`, `aws-lc-rs`, `aws-lc-sys`, `rdkafka`, or official `aws-sdk-*` crates; preserve `rustls` + `ring` via `prism-provider-http`.
- Keep `prism-core` free of provider, UI, and GPUI dependencies.
- Do not introduce `unsafe` Rust or unnecessary dependencies.
- Do not modify public `prism-core` traits or add breaking serialization changes without explicit maintainer approval.
- Never report a test as passed unless it actually executed and exited `0`.

---

## 3. Suggested Release Milestones *(Guidance, Not Rigid Commitment)*

| Milestone | Scope | Primary Gate |
| --- | --- | --- |
| **v0.2.0 — Product Experience** | **Track 1:** Phase 0A (Audit/Baseline), Phase 0B (Packaging/Cleanup), 1A (URI Parser), 1B (Model Picker + MCP Copy), 1C (SSH TLS/SNI), 1D (SQL Ergonomics) | Zero public `prism-core` trait breaks; all gates green |
| **v0.3.0 — Cloud Discovery** | **Track 2:** Phase 2A (`CloudAccountProvider` design review gate), 2B (DigitalOcean prototype), 2C (AWS SigV4, GCP RS256/ADC, Azure Entra ID/ARM — separate PRs) | Explicit maintainer approval of Phase 2A contract before any cloud trait/enum code |
| **v0.4.0 — Ecosystem Expansion** | **Track 3:** ClickHouse, Kafka/Redpanda, Elasticsearch/OpenSearch (separate PRs) | Pure `rustls` + `ring` TLS gate; zero C/OpenSSL deps |
| **v0.5.0 — Intelligence & Distribution** | **Track 4 & Track 5:** Schema Diff + safe migration SQL, cloud-aware read-only Copilot/MCP, redacted incident reports, opt-in auto-updater (`SHA256SUMS.txt`), signing & package managers | Separate acceptance criteria and release gates per deliverable |

---

## 4. Phase-by-Phase Execution Plan (One Approved Phase at a Time)

Do **not** implement multiple phases in one run. Finish one phase, verify all gates, post the Execution Report (§7), and wait for maintainer review before continuing.

### Phase 0A — Repository Audit & Baseline Report *(No Feature Code)*
1. Inspect `git status`, active branch, recent commits, divergence from `origin/main`, and uncommitted user work.
2. Fetch `origin/main` only when safe; never auto-rebase if conflicts or lost work are possible.
3. Run and record exact output (separating pre-existing failures from new regressions):
   ```sh
   cargo fmt --all -- --check
   ./scripts/check-tls-deps.sh
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
4. **Deliverable:** Baseline Repository Health Report + proposed next action. Stop and wait for approval.

### Phase 0B — Packaging & Maintenance Cleanup (`chore/windows-packaging-and-cleanup`)
*(Explicitly separate from Phase 0A — passing `fmt` and tests does NOT mark packaging complete.)*
1. Clean up pre-existing unused `tempfile` manifest warning in `crates/terminal/Cargo.toml` (only if confirmed unused).
2. Add `scripts/package-windows.ps1` matching `.github/workflows/release.yml` (`cargo build --profile dist -p prism` → `rcedit-x64.exe` icon/version stamp → Inno Setup → SHA-256 checksums).
3. Verify fresh Windows executable embeds `crates/app/assets/prism.ico` as PE resource `#1`.
4. **Gate:** Run all §5 checks + packaging verification (if rebuilding installer); report exact hashes.

### Phase 1A — Universal Connection URI Parser (`feat/conn-uri-parser`)
1. Audit existing connection dialog and `crates/core/src/mongo_uri.rs`; reuse helpers without breaking MongoDB behavior.
2. Implement `crates/core/src/conn_uri.rs` covering supported schemes: PostgreSQL, MySQL/MariaDB, MSSQL/SQL Server, Redis/`rediss`, MongoDB/`mongodb+srv`, SQLite/`file` (`:memory:` + Windows paths).
3. **S3/MinIO conditional rule:** Implement `s3://` / `minio://` mapping **only if** the existing `ConnectionProfile` model represents it cleanly without forcing an incompatible abstraction.
4. Exhaustively test:
   - Strict scheme validation & unsupported scheme rejection
   - Hostname, IPv4, IPv6, default & explicit ports (`1..=65535`)
   - Percent-encoded credentials, malformed `%ZZ` rejection, **raw `@` in passwords**, malformed authority strings
   - Empty Redis usernames & SQLite Windows paths (`C:\...`) / `:memory:`
   - TLS option mapping & non-secret notices (e.g., `channel_binding=require`)
   - Zero secret leakage in `Debug`, `Display`, or errors
   - Existing MongoDB URI regression suite
5. Integrate into `connection_dialog.rs` **only after** core parser tests pass; mask URI input, clear raw buffer immediately on fill, and never persist raw URIs.

### Phase 1B — Live AI Model Picker + MCP Config Generator (`feat/ai-model-picker-mcp-copy`)
Keep both features in cleanly separated modules:
- **Live AI Model Picker (`crates/ai/src/model_list.rs`):** OpenAI-compatible, Gemini (`models/` prefix stripped), Anthropic, Ollama & LM Studio (reusing `local_detect.rs` parsers), and CLI-managed providers. Dynamic discovery (no hardcoded substitute lists), non-chat filtering, sensible sorting, manual entry fallback, **Refresh** button, loading/empty/error states, **5-second timeout**, `CancellationToken`, off-UI-thread I/O, redacted errors, preserve current model when possible. **Do not modify `AiAssistant` trait without explicit approval** — prefer an independent service/callback.
- **MCP Config Generator (`crates/core/src/mcp_config.rs`):** Valid configs for Claude Desktop, Claude Code CLI, Cursor, Codex CLI, and VS Code. Proper JSON/TOML escaping, Windows paths with spaces, macOS/Linux paths, explicit `--env`, zero secrets, metadata-only + read-only guarantees, control-character rejection, preview + **Copy** in AI Settings, and **never** auto-execute generated configs.

### Phase 1C — SSH & TLS SNI Parity (`feat/ssh-tls-sni-parity`)
1. Inspect PostgreSQL's `ServerNameOverrideVerifier` first.
2. **Prototype and verify each driver's actual SNI / custom hostname verification support** (MySQL, MSSQL, Redis, MongoDB) *before* choosing a shared workaround.
3. Keep hostname verification, certificate-chain validation, explicit timeouts, and cancellation enabled everywhere — zero insecure TLS fallback, zero `danger_accept_invalid_certs`, zero `known_hosts` bypass.
4. Fix `ConnectionDialogView` **Test Connection** to open and reliably tear down a temporary SSH tunnel when SSH tunneling is enabled.
5. Add mocked tests; explicitly document driver limitations and live tests that cannot run in CI.

### Phase 1D — SQL & Data Ergonomics (`feat/sql-ergonomics`)
*(Explicitly tracked as part of `v0.2.0` Track 1 — separate branch and PR.)*
1. Session persistence for unsaved SQL editor tabs (size-capped, mode `0600` on Unix).
2. Saved Query folders and tags (`#[serde(default)]` backward-compatible `query_history.rs` extension) + filter chips in `history_view.rs`.
3. ER diagram export (pure-Rust Mermaid + SVG/PNG in `diagram_panel.rs`).
4. Safe CSV/JSON table export & review-only CSV import DDL preview (never auto-executes writes on `Prod`).
5. Relevant `Ctrl+K` Command Palette quick actions.

### Phase 2A — Cloud Provider Contract Review *(Design Gate — Zero Code)*
1. Inspect real `prism-core` capability traits and `ConnectionProfile` / `AuthMethod` models.
2. Evaluate `CloudAccountProvider` across auth/credential lifecycle, async & cancellation, error mapping/redaction, capabilities & extensibility, pagination & rate limits, API versioning, testability, backward compatibility, environment isolation, read-only enforcement, relationship to `ConnectionProvider`, and every affected exhaustive match.
3. **Deliver design review document and STOP for explicit maintainer approval.** Do **not** add `CloudAccountProvider`, `as_cloud()`, or cloud `ServiceKind`/`AuthMethod` variants before approval.

### Phase 2B — DigitalOcean Minimal Read-Only Discovery Prototype (`feat/cloud-core-digitalocean`)
*(Starts ONLY after Phase 2A approval. Do NOT implement AWS, GCP, or Azure in this phase.)*
- Minimal read-only DigitalOcean discovery over `prism-provider-http`: PAT strictly in `SecretStore`/keyring, account identity, Droplets, Managed DBs, K8s clusters, origin-pinned pagination, `429` rate limits, timeouts & cancellation, clear auth errors, zero mutations, never auto-import `Prod` as writable, mocked HTTP fixture tests, and documented permissions/limitations.

### Tracks 2C, 3, 4 & 5 *(Subsequent Separate Branches)*
Proceed only after prior milestone sign-off, one logical PR per vendor/feature:
- **2C:** `feat/cloud-aws-sigv4` → `feat/cloud-gcp` → `feat/cloud-azure`
- **3:** `feat/clickhouse` → `feat/kafka` → `feat/opensearch`
- **4:** `feat/schema-diff-and-reports` + cloud-aware read-only Copilot/MCP tools
- **5:** `feat/auto-updater-and-packaging` (opt-in GitHub Releases + `SHA256SUMS.txt`, signing, Winget/Scoop/Homebrew/Linux)

---

## 5. Mandatory Quality Gates (Every Branch & PR)

```sh
cargo fmt --all -- --check
./scripts/check-tls-deps.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

*(When touching `website/`: `cd website && npm run check && npm run build`.)*

---

## 6. Mandatory Stop Conditions

Stop the affected task immediately and request maintainer approval if:

1. A public trait in `prism-core` must change.
2. A new dependency violates or may violate the `rustls` + `ring` TLS policy.
3. A breaking serialization change is required for persisted JSON files.
4. Existing uncommitted user changes conflict with the implementation.
5. A secure TLS / hostname-verification implementation cannot be established.
6. `docs/CLOUD_PROVIDERS_PLAN.md` conflicts with the live repository architecture.
7. A destructive Git operation appears necessary.

---

## 7. Required PR & Phase Report Templates

### PR Description Template (8 Sections)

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

### Phase Execution Report Template (10 Fields)

1. Phase completed
2. Git branch and commit
3. Files added and modified
4. New modules, interfaces, or features implemented
5. Architecture decisions
6. Tests executed and exact results
7. Security findings and checks (`check-tls-deps.sh`, secret audit)
8. Build failures or baseline issues (if any)
9. PR URL (if created)
10. Remaining tasks & proposed next action

---

## 8. Default Starting Instruction

When invoked with this prompt, **start with Phase 0A (Repository Audit & Baseline Report) only**. Report the verified Git state, baseline test/clippy/fmt/TLS results, and proposed next action — then wait for approval before starting Phase 0B or Phase 1A.
