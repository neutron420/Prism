# Prism Copilot AI & UI Redesign — Implementation Specification

> **Status:** Design & Implementation Blueprint (Ready for Execution)  
> **Scope:** Zero-friction AI onboarding (Claude / ChatGPT / Ollama without ToS risk), Read-Only MCP Server, Ironclad Backend Security, GitHub Copilot / `assistant-ui`-inspired Native GPUI Chat UI, and Responsive Welcome Screen Fixes.  
> **Compliance:** Strictly follows [AGENTS.md](../AGENTS.md) and [SECURITY.md](../SECURITY.md) (pure `rustls` + `ring`, zero `unsafe`, OS keyring secrets, hard read-only, Prod approval gates).

---

## 1. Executive Summary & Key Technical Decision

### 1.1 Can We Install `npx assistant-ui@latest init` Directly?

**No — and that is a strength of Prism.**

- `assistant-ui` is a **React / Next.js / TypeScript / Tailwind CSS** library that renders inside a browser DOM (Electron / Chromium).
- **Prism** is a **native Rust + GPUI** desktop binary (~22.6 MB installer, ~63 MB idle RAM — vs 1.2+ GB for Electron/JVM apps). It has no Node.js runtime, no Chromium, and no DOM.
- **Our approach:** Adopt the exact **UX architecture, component hierarchy, spacing rhythm, keyboard behavior, and visual clarity** of **GitHub Copilot Chat** and **`assistant-ui`** — built **100% natively in GPUI + `gpui-component`**. Zero Electron bloat, zero generic "AI slop" (no neon purple/pink gradients, no glowing borders, no cluttered cards).

### 1.2 Best Legal, Zero-Hassle Strategy for Claude & ChatGPT Logins

Third-party desktop apps are **prohibited** under Anthropic's Consumer Terms of Service from extracting, proxying, or embedding direct `claude.ai` subscription OAuth tokens, and OpenAI forbids scraping cookies or storing consumer passwords/sessions.

**The industry-standard, ToS-safe, VS Code / Zed-style solution:**

```mermaid
flowchart TB
    User["User (Existing Claude Pro / ChatGPT Plus / Ollama / API Key)"]
    UI["Prism Copilot UI (Native GPUI)"]
    Router["Prism AI Router (crates/ai)"]
    Policy["Prism Security & Policy Gate (sql_guard + redact + Prod Approval)"]
    MCP["Prism Read-Only MCP Server (prism-mcp, stdio)"]

    subgraph Backends["Zero-Token-Harvesting Backends"]
        B1["Tier 1: Official Local CLI Bridge\nclaude (Claude Code) | codex (Codex CLI)"]
        B2["Tier 2: Free Local Models\nOllama / LM Studio (auto-detected on localhost)"]
        B3["Tier 3: Multi-Provider Native API\nOpenAI | Anthropic | Gemini | Custom"]
    end

    DB["Connected Services (Postgres, MySQL, SQLite, MSSQL, MongoDB, Redis, K8s, S3, RabbitMQ, Jenkins)"]

    User --> UI
    UI --> Router
    Router --> B1
    Router --> B2
    Router --> B3
    B1 -->|"stdio JSON-RPC"| MCP
    B2 --> Policy
    B3 --> Policy
    MCP --> Policy
    Policy -->|"Read-only + Redacted + Prod-gated"| DB
```

**Why this wins for users (zero friction):**
1. **Already logged into Claude Code (`claude`) or Codex (`codex`)?** Prism auto-detects the binary on startup and shows **"Ready · Claude Code (local sign-in)"** — **zero API key pasting, zero setup forms.**
2. **Have Ollama or LM Studio running locally?** Prism auto-probes `127.0.0.1:11434` / `127.0.0.1:1234` and offers 1-click free offline setup.
3. **Prefer API keys (OpenAI, Anthropic, Gemini, Azure, LiteLLM, vLLM)?** Clean provider selector dropdown with auto-filled base URLs and model suggestions; API key stored **exclusively** in OS keyring (`SecretStore`).
4. **Bonus:** Users can also attach Prism's standalone read-only **MCP server** directly inside **Claude Desktop**, **Claude Code**, or **Codex CLI** outside Prism.
5. **Future-ready:** An optional official **OpenAI Sign in with ChatGPT (SIWC)** adapter can plug into the exact same `AiBackend` trait later once app approval is granted — **never** unofficial OAuth or cookie scraping.

---

## 2. Audit of Current UI Bugs (From Live Screenshot)

Inspected directly against the live Windows build screenshot and source files:

| # | Area | Exact Bug Observed | Root Cause in Code | Fix |
| --- | --- | --- | --- | --- |
| 1 | **Welcome Panel — Keyboard Shortcuts** | `New query console` + `[Ctrl+Shift+Q]` clips outside the right border of the card (`Ctrl+Shift+` overflows). | [workspace_view.rs:1454-1615](file:///c:/Users/R.K%20Singh/Downloads/kestrel-main/kestrel-main/crates/ui/src/workspace_view.rs#L1454-L1615): Center pane shrinks to ~360–420px when Explorer + Copilot are both open. Two `flex_1` cards sit side-by-side (`~170px` each) with no vertical wrap fallback, and shortcut labels lack `min_w_0().truncate()`. | Switch cards to responsive layout (stack vertically when center width `< 580px`), add `min_w_0().truncate()` to labels, keep `flex_none()` on `<Kbd>` badges, cap card min-width cleanly. |
| 2 | **Welcome Panel — Outdated Content** | Brand icon strip shows only **8** services (missing **MySQL** and **SQLite**). Shortcut list misses **`Command palette` (`Ctrl+K`)**. | `BRAND_STRIP: [ServiceKind; 8]` and `SHORTCUTS: [(&str, &str); 7]` in `workspace_view.rs:1455-1474`. Also dead duplicate [welcome_panel.rs](file:///c:/Users/R.K%20Singh/Downloads/kestrel-main/kestrel-main/crates/ui/src/panels/welcome_panel.rs) exists. | Update to all **10** `ServiceKind::ALL` icons, add `("Command palette", "Ctrl+K")`, delete or unify duplicate `welcome_panel.rs`. |
| 3 | **Copilot Panel — Clipped Composer Footer** | Bottom helper line (`"Enter to send. SQL is read-only until you insert or run it."`) is sliced vertically at the window bottom edge. | [copilot/mod.rs:1430-1465](file:///c:/Users/R.K%20Singh/Downloads/kestrel-main/kestrel-main/crates/ui/src/copilot/mod.rs#L1430-L1465): Root flex column overflow/min-height squeezing composer below its intrinsic height; single-line `Input` + multi-line hint has no `leading` / bottom safe padding. | Give parent `overflow_hidden()` + `flex_1().min_h_0()` on thread scroll area and `flex_shrink_0()` + `pb_3()` on composer container; shorten hint to `"Read-only · Enter to send · Shift+Enter newline"`. |
| 4 | **Copilot Panel — Cramped / Washed-Out Send Button** | Nested `div("copilot-send-pill")` inside `Button::text()` causes awkward vertical alignment and low-contrast disabled state right next to a single-line input box. | [copilot/mod.rs:1388-1429](file:///c:/Users/R.K%20Singh/Downloads/kestrel-main/kestrel-main/crates/ui/src/copilot/mod.rs#L1388-L1429): Manual nested pill button instead of a unified composer card with bottom action row (GitHub Copilot / `assistant-ui` style). | Replace with a unified bordered Composer Card: auto-growing textarea on top, compact bottom toolbar (`Model/Provider chip` + `Scope chip` on left, crisp square icon `Send` / `Stop` button on right). |
| 5 | **Copilot Panel — Always-Open Clunky History Box** | `History · 0 / Open a connection tab to scope history.` sits permanently above the centered empty state, eating ~100px of height. | [copilot/mod.rs:1214+](file:///c:/Users/R.K%20Singh/Downloads/kestrel-main/kestrel-main/crates/ui/src/copilot/mod.rs#L1214): History drawer should stay **collapsed by default** and open only when the clock icon button is clicked. | Default `history_open = false`; render clean overlay/drawer when toggled. |
| 6 | **Copilot Panel — Hostile Empty State** | Shows only `"AI is not configured / Connect an OpenAI-compatible endpoint"`. Forces users to hunt for API keys even if they already have Claude Code, Codex CLI, or Ollama installed. | [copilot/mod.rs:1175-1212](file:///c:/Users/R.K%20Singh/Downloads/kestrel-main/kestrel-main/crates/ui/src/copilot/mod.rs#L1175-L1212). | Show 1-click detected backends (`Use Claude Code`, `Use Codex CLI`, `Use Ollama`, or `Add API Key…`) directly inside the clean Copilot empty state! |

---

## 3. Target Backend Architecture (`crates/core`, `crates/ai`, `crates/mcp`)

### 3.1 Backwards-Compatible `AiConfig` Extension (`crates/core/src/ai.rs`)

Preserve every existing `ai_settings.json` file with `#[serde(default)]`:

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProviderKind {
    /// Existing OpenAI-compatible `/chat/completions` (OpenAI, Azure, Ollama, vLLM, LiteLLM, custom).
    #[default]
    OpenAiCompatible,
    /// Native Anthropic Messages API (`https://api.anthropic.com/v1/messages`).
    Anthropic,
    /// Native Google Gemini API (`generateContent` / OpenAI-compat endpoint).
    Gemini,
    /// Official local Claude Code CLI (`claude -p --output-format stream-json`).
    ClaudeCli,
    /// Official local OpenAI Codex CLI (`codex exec --json`).
    CodexCli,
}
```

New optional fields on `AiConfig` (`#[serde(default)]`):
- `pub provider: AiProviderKind`
- `pub cli_path: Option<String>` (optional override; auto-discovered from `PATH` + standard install paths when `None`)
- `pub max_rows_to_model: usize` (default `50`, hard cap `200`, only active when `never_send_row_values == false`)
- `pub allow_prod_metadata: bool` (default `true`; data probes on `Prod` still require explicit per-call approval)

Secrets invariant:
- Dedicated keyring keys via `SecretKey`:
  - `ai:openai` / `ai:default` (legacy preserved)
  - `ai:anthropic`
  - `ai:gemini`
- `ClaudeCli` and `CodexCli` store **zero secrets** in Prism (no API key, no OAuth token, no cookies).

### 3.2 Unified Internal Transport Trait (`crates/ai/src/backend.rs`)

Decouple `OpenAiAssistant` into a clean provider-agnostic router implementing the existing `prism_core::AiAssistant` trait (no breaking change to `prism-core` public trait signatures!):

- `OpenAiCompatTransport` (existing `client.rs`, zero regression; adds presets for OpenAI, Ollama, LM Studio, Azure, OpenRouter, Custom)
- `AnthropicTransport` (`POST /v1/messages`, `x-api-key`, `anthropic-version`, streaming SSE, tool-use blocks — uses `prism-provider-http` `reqwest` only!)
- `GeminiTransport` (OpenAI-compatible endpoint or native `v1beta/models/...:streamGenerateContent`)
- `LocalCliTransport` (`ClaudeCli` / `CodexCli`):
  - **Auto-detection (`crates/ai/src/cli_detect.rs`):** Checks `claude` / `codex` on `PATH` and well-known Windows/macOS/Linux locations (`%LOCALAPPDATA%\Programs\...`, `%USERPROFILE%\.local\bin`, `%APPDATA%\npm`, `/opt/homebrew/bin`). Runs `<bin> --version` with a strict `2s` timeout and zero shell interpolation.
  - **Login status check:** Detects signed-in vs signed-out cleanly from non-interactive CLI status command or structured stderr error — if signed out, shows a single crisp button: **"Open Terminal to Sign In"** (launches `claude` / `codex` in the user's terminal — Prism never touches credentials).
  - **Streaming execution:** Spawns child process directly via `tokio::process::Command::new(resolved_bin)` (**NO `cmd /c`, NO `sh -c`** — eliminates command injection completely!).
  - **MCP Injection:** Passes a generated temp MCP config pointing **strictly** to Prism's read-only `prism-mcp` server over stdio with a **single-use, randomly generated 256-bit ephemeral session token** scoped strictly to the active environment (`Dev`, `Test`, or `Prod`).

### 3.3 Dedicated Read-Only MCP Server (`crates/mcp` — Optional Binary / Subcommand)

Add a tiny workspace crate (or `--mcp-stdio` mode inside `prism` to keep a single binary distribution!):

> **Recommended:** `prism --mcp-stdio` (single binary, zero extra executables to package in `Prism-Setup.exe`!).

MCP tools exposed (**strictly read-only** — zero write/DDL/exec/delete tools exist in the schema!):

| Tool Name | Purpose | Respects `never_send_row_values`? | `Prod` Approval Gate? |
| --- | --- | --- | --- |
| `prism_list_connections` | Lists connections in the active single environment scope (no hosts/secrets). | Yes (metadata only) | No |
| `prism_list_databases` | Lists visible databases/schemas for a scoped alias. | Yes (metadata only) | No |
| `prism_search_schema` | Searches tables, views, columns, indexes across scoped SQL/Mongo connections. | Yes (metadata only) | No |
| `prism_describe_table` | Returns columns, types, PK/FK, indexes, triggers (zero row data). | Yes (metadata only) | No |
| `prism_explain_sql` | Runs estimated execution plan (`EXPLAIN`, never `ANALYZE` on read-only). | Yes (plan only) | No |
| `prism_propose_sql` | Returns validated SQL proposal card to the Prism UI (never executes!). | Yes (does not execute) | No |
| `prism_query_readonly` | Runs **single read-only `SELECT`** capped to `max_rows`. | **BLOCKED when `true`** | **YES — every call** |
| `prism_redis_scan_keys` | Scans key names only (no values). | Yes (names only) | No |
| `prism_k8s_logs_tail` | Returns redacted tail of pod logs. | **BLOCKED when `true`** | **YES — every call** |

---

## 4. Security, Integrity & Failure-Mode Guarantees

Every single AI path (CLI, MCP, OpenAI, Anthropic, Gemini, Ollama) enforces the **same 7 non-negotiable layers**:

| Layer | Guarantee | Enforcement Point |
| --- | --- | --- |
| **1. Zero Credential Harvesting** | Prism never prompts for, reads, caches, or proxies `claude.ai` / `chatgpt.com` passwords, cookies, or OAuth tokens. | Architecture + `cli_detect.rs` only spawns official binaries. |
| **2. Single-Environment Scope** | Each chat run is pinned to one `Environment` (`Dev`, `Test`, or `Prod`). Switching environments starts a fresh thread. | Existing `AgentScope` + `resolve_connection` in `crates/ai/src/policy.rs`. |
| **3. Hard Read-Only (Defense in Depth)** | (a) No write/DDL tool exists in Copilot/MCP. (b) `sql_guard` validates every statement (`Dialect::Postgres/TSql/Sqlite/MySql`). (c) Provider enforces driver/OS read-only (`SQLITE_OPEN_READ_ONLY`, `START TRANSACTION READ ONLY`). (d) User must explicitly click **Insert** or **Run** on any proposed SQL — and `Prod` writes still hit confirmation modal. | `prism-core::sql_guard` + provider crates + `sql_panel.rs`. |
| **4. Metadata-Only Default** | `never_send_row_values: true` by default. Row-returning tools hard-fail before touching the database. | `ensure_row_values_allowed` in `policy.rs`. |
| **5. Mandatory Redaction** | All tool output, error strings, log tails, and saved history pass through `prism_core::redact::redact_secrets` (PEM keys, URL passwords, Bearer tokens, JWTs, API keys, emails, IBANs, credit cards). | Shared `crates/core/src/redact.rs`. |
| **6. Subprocess Sandboxing (CLI Mode)** | Direct `Command::new(bin)` (no shell). Working dir set to an empty temp session dir (`0700` on Unix). Minimal env allowlist (`PATH`, `HOME`/`USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `XDG_*`). Explicit **deny list** of built-in CLI tools (`Bash`, `Edit`, `Write`, `WebFetch` disabled via CLI flags so the CLI can **only** call `prism-mcp` read-only tools!). Killed cleanly via `CancellationToken` / drop on Stop or app quit. | `crates/ai/src/cli_bridge.rs`. |
| **7. TLS & Supply-Chain Policy** | All HTTP providers re-export `reqwest` from `prism-provider-http` (`rustls` + `ring` only). Zero `openssl`, `native-tls`, `aws-lc-rs`, `aws-lc-sys`. | `./scripts/check-tls-deps.sh`. |

---

## 5. GitHub Copilot / `assistant-ui`-Inspired Native GPUI Design System

### 5.1 Anti-"AI Slop" Visual Rules

- **Neutral surfaces only:** Use `theme.background`, `theme.secondary`, `theme.muted`, `theme.border` — **zero** purple/indigo/rainbow gradients, **zero** glowing borders, **zero** floating orb avatars.
- **Single restrained accent:** `theme.primary` (blue) reserved strictly for active Send button, focus rings, and links; `theme.danger` strictly for `PROD` badges and destructive/error states; `theme.success` strictly for `READ-ONLY` badge and verified SQL checks.
- **Crisp typography & spacing rhythm:** `4px` base grid, `13px` body prose (`line_height: 1.5`), `12px` mono code blocks (`theme.mono_font_family`), generous vertical spacing between turns (`16px`), subtle borders (`1px`), `8px` radius cards (`rounded(px(8.))`).
- **Accessibility & keyboard-first:** Every icon button has `.tooltip(...)` + `.accessibility_label(...)`. `Enter` sends, `Shift+Enter` inserts newline, `Esc` stops active run, `Up` on empty composer recalls last prompt, `Ctrl+Shift+I` toggles Copilot panel.
- **Width resilience:** Everything renders cleanly from **`300px` narrow sidebar** up to **`600px+` wide dock** with zero horizontal clipping or vertical text slicing.

### 5.2 Copilot Panel Layout Wireframe

```text
┌─────────────────────────────────────────────┐
│ ✦ Copilot   [READ-ONLY]      [+] [◷] [⚙] [×]│  ← Compact single-row header (36px)
├─────────────────────────────────────────────┤
│ [DEV] ● score  (+1 ▾)       Claude Code ▾   │  ← Scope + Provider pill bar (30px)
├─────────────────────────────────────────────┤
│                                             │
│   (Scrollable Thread — flex_1, min_h_0)     │
│                                             │
│   ┌─────────────────────────────────────┐   │
│   │ User message (clean neutral card)   │   │  ← UserTurn
│   └─────────────────────────────────────┘   │
│                                             │
│   ▸ Searched schema (2 tables) · 18 ms      │  ← ToolCallAccordion (collapsed!)
│                                             │
│   Clean markdown answer prose with proper   │  ← AssistantTurn (no bubble clutter!)
│   wrapping, inline code, and spacing.       │
│                                             │
│   ┌─────────────────────────────────────┐   │
│   │ SQL Proposal · PostgreSQL  ✓ Plan   │   │  ← SqlProposalCard
│   │ SELECT id, name FROM users LIMIT 20 │   │
│   │ [Copy]  [Insert]  [Run ▶]           │   │
│   └─────────────────────────────────────┘   │
│                                             │
│   ┌─────────────────────────────────────┐   │
│   │ ⚠ PROD Approval Required            │   │  ← ApprovalCard (inline, clear)
│   │ Allow 1 read-only SELECT (max 20)?  │   │
│   │ [Deny]                [Allow Once]  │   │
│   └─────────────────────────────────────┘   │
│                                             │
├─────────────────────────────────────────────┤
│ ┌─────────────────────────────────────────┐ │
│ │ Ask about schema, queries, or logs…     │ │  ← Unified ComposerCard (auto-grow)
│ │                                         │ │
│ │ [Metadata-only ▾]        [↑ Send / ■]   │ │  ← Bottom bar inside card
│ └─────────────────────────────────────────┘ │
│ Read-only · Enter sends · Shift+Enter ↵     │  ← Single crisp line, never clipped
└─────────────────────────────────────────────┘
```

### 5.3 Clean Empty / Onboarding State (Replaces `"AI is not configured"`)

When no backend is configured yet, render a calm, helpful **zero-jargon** card:

- If `claude` CLI detected: primary button **"Connect Claude Code (signed in)"**
- If `codex` CLI detected: button **"Connect Codex CLI (signed in)"**
- If Ollama detected on `127.0.0.1:11434`: button **"Use Local Ollama (free)"**
- Always available subtle link/button: **"Use API Key / Custom Endpoint…"**
- Clicking **Connect Claude Code** flips `provider = ClaudeCli`, checks readiness, and immediately enables the composer — **zero dialogs, zero copy-pasting keys!**

### 5.4 Component Breakdown (Modular Files Under `crates/ui/src/copilot/`)

Keep `crates/ui/src/copilot/mod.rs` slim instead of growing a monolith:

| New Module | Responsibility (Mirrors `assistant-ui` Concept) |
| --- | --- |
| `crates/ui/src/copilot/composer.rs` | `ComposerCard`: multi-line auto-growing editor, `Metadata-only` pill toggle, crisp `Send` / `Stop` icon button, non-clipping hint line. |
| `crates/ui/src/copilot/thread.rs` | `ThreadView`, `UserTurn`, `AssistantTurn`: clean GitHub Copilot spacing, streaming cursor indicator, copy/retry hover actions. |
| `crates/ui/src/copilot/tool_card.rs` | `ToolCallAccordion`: collapsed-by-default step pill (`▸ Describing public.orders · 12 ms`), expands to show redacted JSON/summary. |
| `crates/ui/src/copilot/sql_card.rs` | `SqlProposalCard`: syntax-highlighted SQL, `Verified / Unverified` badge, `Copy`, `Insert`, `Run` (always routes through `sql_panel` read-only + `Prod` confirmation). |
| `crates/ui/src/copilot/approval_card.rs` | `ApprovalCard`: clear inline `PROD` permission card with `Deny` / `Allow Once`, zero auto-approve. |
| `crates/ui/src/copilot/onboarding.rs` | `EmptyOnboardingState` + quick provider/model switcher popover (auto-detects `claude`, `codex`, `ollama`). |
| `crates/ui/src/copilot/history_drawer.rs` | Collapsible overlay history drawer (`history_open = false` by default!), search filter, delete/clear environment history. |

---

## 6. Welcome Panel & Layout Fix Spec

In [workspace_view.rs:1453-1615](file:///c:/Users/R.K%20Singh/Downloads/kestrel-main/kestrel-main/crates/ui/src/workspace_view.rs#L1453-L1615):

1. **Responsive Grid Breakpoint:** Wrap the 2 cards (`Get started` and `Keyboard Shortcuts`) inside a flex container with `.flex_wrap()` and give each card `.min_w(px(260.)).flex_1()` — so at wide center panes they sit cleanly side-by-side, and when Explorer + Copilot are both open on a laptop screen they stack neatly with **zero horizontal overflow**.
2. **Shortcut Row Safety:**
   - Label: `.min_w_0().flex_1().truncate()`
   - Keycap badge: `.flex_none().whitespace_nowrap()`
   - Add missing `("Command palette", "Ctrl+K")`.
3. **Complete Service Strip:** Replace hardcoded 8-item `BRAND_STRIP` with `ServiceKind::ALL` (all 10 icons: Postgres, MSSQL, Kubernetes, Redis, RabbitMQ, MinIO, Jenkins, MongoDB, SQLite, MySQL).
4. **Cleanup:** Remove unused duplicate [welcome_panel.rs](file:///c:/Users/R.K%20Singh/Downloads/kestrel-main/kestrel-main/crates/ui/src/panels/welcome_panel.rs) once verified unreferenced (or route `render_welcome` cleanly to it so there is one source of truth).

---

## 7. Phased Implementation Plan (Branch-per-Phase)

```mermaid
flowchart LR
    P1["Phase A: UI Fixes & Copilot Redesign\n(feat/copilot-ui-redesign)"] --> P2["Phase B: Multi-Provider API + Ollama\n(feat/ai-multi-provider)"]
    P2 --> P3["Phase C: Read-Only MCP + CLI Bridge\n(feat/ai-cli-mcp-bridge)"]
    P3 --> P4["Phase D: Tests, TLS Gate & Release\n(v0.3.0 Prep)"]
```

### Phase A — Screenshot Fixes & GitHub Copilot Native UI (`feat/copilot-ui-redesign`)
- Fix `render_welcome` overflow, add `Ctrl+K`, show all 10 `ServiceKind::ALL` icons.
- Split `crates/ui/src/copilot/` into `composer.rs`, `thread.rs`, `tool_card.rs`, `sql_card.rs`, `approval_card.rs`, `onboarding.rs`, `history_drawer.rs`.
- Fix bottom composer hint clipping and button alignment; collapse History drawer by default.
- Add headless UI layout bounds tests verifying no clipping at `900×600`, `1280×720`, and `1920×1080` with both sidebars open.

### Phase B — Multi-Provider Presets & Free Local Detection (`feat/ai-multi-provider`)
- Extend `AiConfig` with backwards-compatible `AiProviderKind` (`OpenAiCompatible`, `Anthropic`, `Gemini`, `ClaudeCli`, `CodexCli`).
- Implement `AnthropicTransport` (using `prism-provider-http` `reqwest` only) and `Ollama` / `LM Studio` localhost probe (`127.0.0.1:11434`, `127.0.0.1:1234`, `500ms` timeout).
- Redesign `AiSettingsDialogView` with clean provider tabs, auto-filled base URLs, keyring-isolated API keys, and clear `Never send row values` toggle.

### Phase C — Read-Only MCP Server & Official Local CLI Bridge (`feat/ai-cli-mcp-bridge`)
- Implement `prism-mcp` (or `prism --mcp-stdio` subcommand) exposing strictly read-only tools backed by Prism's policy/redaction/`sql_guard` engine.
- Implement `cli_detect.rs` and `cli_bridge.rs` for official `claude` and `codex` CLIs:
  - No shell interpolation (`Command::new`).
  - Disable CLI built-in file/shell/web tools (`Bash`, `Edit`, `Write`, `WebFetch`).
  - Isolated per-session temp directory + minimal env allowlist.
  - Ephemeral session token + environment-scoped MCP manifest.
  - Clean `CancellationToken` kill-on-Stop and quit cleanup.
- Wire `EmptyOnboardingState` 1-click **Connect Claude Code** / **Connect Codex CLI** buttons.

### Phase D — Verification, Security Audit & Packaging
- **Unit & integration tests:**
  - `AiConfig` legacy JSON backward-compatibility.
  - `AnthropicTransport` SSE & tool-call parsing against mock local HTTP server.
  - `cli_detect` PATH/version parsing & timeout handling.
  - `cli_bridge` mock subprocess streaming, cancellation kill, and forbidden-tool flag verification.
  - `prism-mcp` read-only enforcement (rejects `DELETE`/`DROP`/`PRAGMA query_only=OFF`, blocks row values when `never_send_row_values == true`, redacts secrets, enforces `Prod` approval).
  - GPUI snapshot/bounds tests for `WelcomePanel` + `CopilotPanel` at `900×600` and `1280×720`.
- **Mandatory CI gates:**
  ```sh
  cargo fmt --all -- --check
  bash ./scripts/check-tls-deps.sh
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```

---

## 8. Risk & Mitigation Matrix

| Risk | Severity | Mitigation |
| --- | --- | --- |
| Account suspension from unofficial OAuth scraping | **Critical** | Never implement unofficial `claude.ai` / `chatgpt.com` OAuth. Use official local CLIs (`claude` / `codex`), official API keys, or local Ollama. |
| CLI subprocess prompt injection running shell commands | **Critical** | Spawn with direct argv (no shell), pass explicit flags disabling `Bash`/`Edit`/`Write`/`WebFetch`, expose only read-only MCP tools. |
| Data leak to external LLM | **High** | Keep `never_send_row_values: true` default, run `prism_core::redact::redact_secrets` on every outbound payload, require per-call approval on `Prod`. |
| UI text clipping on laptops (`1280×720` / `1366×768`) | **Medium** | Responsive `.flex_wrap()` cards, `.min_w_0().truncate()`, `flex_shrink_0()` composer, automated GPUI bounds test at `900×600`. |
| Orphaned CLI child processes after Stop / Quit | **Medium** | Tie child PID kill to `CancellationToken`, `Drop`, and `cx.on_app_quit` shutdown hook (same pattern as `prism-tunnel` and `prism-terminal`). |

---

## 9. Decisions to Confirm Before Coding Phase A

1. **Scope order:** Start with **Phase A** (fix the screenshot bugs + GitHub Copilot native GPUI redesign) first, then **Phase B** (Anthropic/Gemini/Ollama), then **Phase C** (`prism --mcp-stdio` + Claude Code / Codex CLI)?
2. **CLI Packaging:** Single binary mode (`prism --mcp-stdio`) so `Prism-Setup.exe` stays one clean executable? *(Recommended)*
3. **Unused `welcome_panel.rs`:** Confirm we can delete/consolidate the duplicate `crates/ui/src/panels/welcome_panel.rs` with `workspace_view.rs::render_welcome`.
