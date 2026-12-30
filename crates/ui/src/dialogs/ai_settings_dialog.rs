//! AI assistant settings dialog.
//!
//! The form logic lives in [`AiSettingsForm`], which has no GPUI dependency and can be tested
//! headlessly. The view binds those fields to the dialog widgets and persists the non-secret
//! config through the [`AiAssistant`] trait off the UI thread. The API key is masked and never
//! read back from the secret store; leaving it blank keeps the existing keyring entry.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogClose, DialogFooter, DialogId};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::{Tag, TagVariant};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use prism_core::{
    AiAssistant, AiConfig, AiProviderKind, CancellationToken, Environment, MCP_SESSION_TOKEN_ENV,
    McpClientTarget, ToolCallingSupport, render_mcp_config, render_mcp_config_with_env_refs,
};

use crate::runtime;
use crate::state::{AiModelDiscovery, AiModelListOutcome, AiModelOption, AppServices};

const MAX_VISIBLE_MODEL_CHIPS: usize = 16;

/// UI state of the live `/models` discovery picker.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum ModelFetchState {
    #[default]
    Idle,
    Loading,
    Loaded(Vec<AiModelOption>),
    UnsupportedEndpoint,
    CliManaged,
    Error(String),
}

pub(crate) fn default_prism_exe_path() -> String {
    std::env::current_exe()
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
        .filter(|path| !path.trim().is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "prism.exe".to_string()
            } else {
                "prism".to_string()
            }
        })
}

fn env_label(env: Environment) -> &'static str {
    match env {
        Environment::Dev => "Dev",
        Environment::Test => "Test",
        Environment::Prod => "Prod",
    }
}

/// One quick-select preset shown in the AI settings dialog.
#[derive(Clone, Copy)]
struct ProviderPreset {
    id: &'static str,
    label: &'static str,
    provider: AiProviderKind,
    endpoint_url: &'static str,
    model: &'static str,
}

const PROVIDER_PRESETS: [ProviderPreset; 7] = [
    ProviderPreset {
        id: "preset-openai",
        label: "OpenAI",
        provider: AiProviderKind::OpenAiCompatible,
        endpoint_url: "https://api.openai.com/v1",
        model: "gpt-4o-mini",
    },
    ProviderPreset {
        id: "preset-anthropic",
        label: "Anthropic",
        provider: AiProviderKind::Anthropic,
        endpoint_url: "https://api.anthropic.com/v1",
        model: "claude-sonnet-4-5",
    },
    ProviderPreset {
        id: "preset-gemini",
        label: "Gemini",
        provider: AiProviderKind::Gemini,
        endpoint_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        model: "gemini-3.5-flash-lite",
    },
    ProviderPreset {
        id: "preset-ollama",
        label: "Ollama",
        provider: AiProviderKind::OpenAiCompatible,
        endpoint_url: "http://127.0.0.1:11434/v1",
        model: "llama3.2",
    },
    ProviderPreset {
        id: "preset-lmstudio",
        label: "LM Studio",
        provider: AiProviderKind::OpenAiCompatible,
        endpoint_url: "http://127.0.0.1:1234/v1",
        model: "local-model",
    },
    ProviderPreset {
        id: "preset-claude-cli",
        label: "Claude Code CLI",
        provider: AiProviderKind::ClaudeCli,
        endpoint_url: "",
        model: "default",
    },
    ProviderPreset {
        id: "preset-codex-cli",
        label: "Codex CLI",
        provider: AiProviderKind::CodexCli,
        endpoint_url: "",
        model: "default",
    },
];

/// Pure form state of the AI settings dialog.
#[derive(Clone, PartialEq, Eq)]
pub struct AiSettingsForm {
    /// Selected provider transport.
    pub provider: AiProviderKind,
    /// Whether AI actions are enabled.
    pub enabled: bool,
    /// OpenAI-compatible or native API base URL.
    pub endpoint_url: String,
    /// Model name sent to the endpoint.
    pub model: String,
    /// Optional binary path override for local CLI bridges.
    pub cli_path: String,
    /// New API key typed by the user. Blank keeps the existing keyring secret.
    pub api_key: String,
    /// When true, row values must never be sent to the AI model.
    pub never_send_row_values: bool,
    /// Whether redacted Copilot conversations are saved locally for later review.
    pub save_history: bool,
}

impl std::fmt::Debug for AiSettingsForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiSettingsForm")
            .field("provider", &self.provider)
            .field("enabled", &self.enabled)
            .field("endpoint_url", &self.endpoint_url)
            .field("model", &self.model)
            .field("cli_path", &self.cli_path)
            .field("never_send_row_values", &self.never_send_row_values)
            .field("save_history", &self.save_history)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

impl AiSettingsForm {
    /// Builds a form pre-filled from the persisted config, with an empty API key field.
    pub fn from_config(config: &AiConfig) -> Self {
        Self {
            provider: config.provider,
            enabled: config.enabled,
            endpoint_url: config.endpoint_url.clone(),
            model: config.model.clone(),
            cli_path: config.cli_path.clone().unwrap_or_default(),
            api_key: String::new(),
            never_send_row_values: config.never_send_row_values,
            save_history: config.save_history,
        }
    }

    /// Validates the form and returns the config plus an optional new API key.
    ///
    /// A blank API key becomes `None`, so [`AiAssistant::update_config`] keeps the stored secret.
    pub fn build(&self) -> Result<(AiConfig, Option<String>), String> {
        let cli_path = {
            let trimmed = self.cli_path.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        if self.provider.is_cli() {
            return Ok((
                AiConfig {
                    provider: self.provider,
                    endpoint_url: String::new(),
                    model: self.provider.default_model().to_string(),
                    cli_path,
                    enabled: self.enabled,
                    never_send_row_values: self.never_send_row_values,
                    save_history: self.save_history,
                    ..AiConfig::default()
                },
                None,
            ));
        }

        let endpoint_url = self.endpoint_url.trim().trim_end_matches('/').to_string();
        if endpoint_url.is_empty() {
            return Err("Endpoint URL is required.".to_string());
        }
        if !(endpoint_url.starts_with("http://") || endpoint_url.starts_with("https://")) {
            return Err("Endpoint URL must start with http:// or https://.".to_string());
        }
        let model = self.model.trim().to_string();
        if model.is_empty() {
            return Err("Model name is required.".to_string());
        }
        let api_key = self.api_key.trim();
        Ok((
            AiConfig {
                provider: self.provider,
                endpoint_url,
                model,
                cli_path: None,
                enabled: self.enabled,
                never_send_row_values: self.never_send_row_values,
                save_history: self.save_history,
                ..AiConfig::default()
            },
            (!api_key.is_empty()).then(|| api_key.to_string()),
        ))
    }
}

/// Builds the config to persist, resetting the probed tool-calling state when the target changes.
fn build_saved_config(
    current: &AiConfig,
    form: &AiSettingsForm,
    tool_calling: ToolCallingSupport,
) -> Result<(AiConfig, Option<String>), String> {
    let (mut config, new_api_key) = form.build()?;
    let provider_changed = current.provider != config.provider;
    let endpoint_changed = current.endpoint_url.trim().trim_end_matches('/') != config.endpoint_url;
    let model_changed = current.model.trim() != config.model;
    config.tool_calling = if provider_changed || endpoint_changed || model_changed {
        ToolCallingSupport::Unknown
    } else {
        tool_calling
    };
    Ok((config, new_api_key))
}

/// Dialog view for editing AI settings.
pub struct AiSettingsDialogView {
    ai: Arc<dyn AiAssistant>,
    model_discovery: Option<AiModelDiscovery>,
    form: AiSettingsForm,
    endpoint: Entity<InputState>,
    model: Entity<InputState>,
    cli_path: Entity<InputState>,
    api_key: Entity<InputState>,
    model_fetch_state: ModelFetchState,
    model_fetch_gen: u64,
    model_fetch_cancel: Option<CancellationToken>,
    mcp_open: bool,
    mcp_env: Environment,
    mcp_target: McpClientTarget,
    mcp_include_session_token_ref: bool,
    mcp_exe_path: String,
    mcp_copy_feedback: Option<(bool, String)>,
    tool_calling: ToolCallingSupport,
    testing_tool_calling: bool,
    tool_calling_error: Option<String>,
    saving: bool,
    save_error: Option<String>,
    dialog_id: Option<DialogId>,
    focus_handle: FocusHandle,
}

impl Drop for AiSettingsDialogView {
    fn drop(&mut self) {
        if let Some(cancel) = self.model_fetch_cancel.take() {
            cancel.cancel();
        }
    }
}

impl AiSettingsDialogView {
    /// Builds the dialog from the currently active AI configuration.
    pub fn new(ai: Arc<dyn AiAssistant>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = ai.config();
        let form = AiSettingsForm::from_config(&config);
        let model_discovery = cx.try_global::<AiModelDiscovery>().cloned();
        let model_fetch_state = if form.provider.is_cli() {
            ModelFetchState::CliManaged
        } else {
            ModelFetchState::Idle
        };
        let tool_calling = config.tool_calling;
        let endpoint = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.openai.com/v1")
                .default_value(form.endpoint_url.clone())
        });
        let model = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("gpt-4o-mini")
                .default_value(form.model.clone())
        });
        let cli_path = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Auto-detect from PATH (optional override)")
                .default_value(form.cli_path.clone())
        });
        let api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("API key (leave blank to keep existing)")
                .masked(true)
        });
        Self {
            ai,
            model_discovery,
            form,
            endpoint,
            model,
            cli_path,
            api_key,
            model_fetch_state,
            model_fetch_gen: 0,
            model_fetch_cancel: None,
            mcp_open: false,
            mcp_env: Environment::Dev,
            mcp_target: McpClientTarget::ClaudeDesktop,
            mcp_include_session_token_ref: false,
            mcp_exe_path: default_prism_exe_path(),
            mcp_copy_feedback: None,
            tool_calling,
            testing_tool_calling: false,
            tool_calling_error: None,
            saving: false,
            save_error: None,
            dialog_id: None,
            focus_handle: cx.focus_handle(),
        }
    }

    fn apply_preset(
        &mut self,
        preset: ProviderPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(cancel) = self.model_fetch_cancel.take() {
            cancel.cancel();
        }
        self.model_fetch_gen = self.model_fetch_gen.wrapping_add(1);
        self.model_fetch_state = if preset.provider.is_cli() {
            ModelFetchState::CliManaged
        } else {
            ModelFetchState::Idle
        };
        self.form.provider = preset.provider;
        self.form.endpoint_url = preset.endpoint_url.to_string();
        self.form.model = preset.model.to_string();
        self.form.enabled = true;
        self.save_error = None;
        self.tool_calling_error = None;
        self.endpoint.update(cx, |state, cx| {
            state.set_value(preset.endpoint_url, window, cx);
        });
        self.model.update(cx, |state, cx| {
            state.set_value(preset.model, window, cx);
        });
        cx.notify();
    }

    /// Queries the active provider endpoint for live chat models off the UI thread.
    pub fn refresh_models(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.model_fetch_cancel.take() {
            cancel.cancel();
        }
        self.model_fetch_gen = self.model_fetch_gen.wrapping_add(1);
        let generation = self.model_fetch_gen;
        self.sync_form(cx);

        if self.form.provider.is_cli() {
            self.model_fetch_state = ModelFetchState::CliManaged;
            cx.notify();
            return;
        }

        let endpoint_url = self
            .form
            .endpoint_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        if endpoint_url.is_empty()
            || !(endpoint_url.starts_with("http://") || endpoint_url.starts_with("https://"))
        {
            self.model_fetch_state = ModelFetchState::Error(
                "Enter a valid http:// or https:// endpoint URL first.".to_string(),
            );
            cx.notify();
            return;
        }

        let Some(discovery) = self.model_discovery.clone() else {
            self.model_fetch_state = ModelFetchState::Error(
                "Live model discovery is unavailable — enter a model name manually.".to_string(),
            );
            cx.notify();
            return;
        };

        let inline_api_key = {
            let trimmed = self.form.api_key.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let provider = self.form.provider;
        let cancel = CancellationToken::new();
        self.model_fetch_cancel = Some(cancel.clone());
        self.model_fetch_state = ModelFetchState::Loading;
        cx.notify();

        let task = runtime::spawn_io(cx, async move {
            discovery
                .fetch(provider, endpoint_url, inline_api_key, cancel)
                .await
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.model_fetch_gen != generation {
                    return;
                }
                this.model_fetch_cancel = None;
                this.model_fetch_state = match outcome {
                    Ok(AiModelListOutcome::Models(models)) => ModelFetchState::Loaded(models),
                    Ok(AiModelListOutcome::UnsupportedEndpoint) => {
                        ModelFetchState::UnsupportedEndpoint
                    }
                    Ok(AiModelListOutcome::CliManaged) => ModelFetchState::CliManaged,
                    Err(prism_core::CoreError::Cancelled) => ModelFetchState::Idle,
                    Err(err) => ModelFetchState::Error(err.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_model_fetch(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.model_fetch_cancel.take() {
            cancel.cancel();
        }
        self.model_fetch_gen = self.model_fetch_gen.wrapping_add(1);
        self.model_fetch_state = ModelFetchState::Idle;
        cx.notify();
    }

    fn select_model(&mut self, model_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.form.model = model_id.clone();
        self.model.update(cx, |state, cx| {
            state.set_value(model_id, window, cx);
        });
        cx.notify();
    }

    fn current_mcp_snippet(&self) -> Result<prism_core::McpSnippet, prism_core::McpConfigError> {
        if self.mcp_include_session_token_ref {
            render_mcp_config_with_env_refs(
                self.mcp_target,
                &self.mcp_exe_path,
                self.mcp_env,
                &[MCP_SESSION_TOKEN_ENV],
            )
        } else {
            render_mcp_config(self.mcp_target, &self.mcp_exe_path, self.mcp_env)
        }
    }

    fn copy_mcp_config(&mut self, cx: &mut Context<Self>) {
        match self.current_mcp_snippet() {
            Ok(snippet) => {
                cx.write_to_clipboard(ClipboardItem::new_string(snippet.content));
                self.mcp_copy_feedback = Some((
                    false,
                    format!(
                        "Copied {} config ({}).",
                        snippet.target.label(),
                        env_label(snippet.environment)
                    ),
                ));
            }
            Err(err) => {
                self.mcp_copy_feedback = Some((true, err.to_string()));
            }
        }
        cx.notify();
    }

    fn sync_form(&mut self, cx: &App) {
        self.form.endpoint_url = self.endpoint.read(cx).value().to_string();
        self.form.model = self.model.read(cx).value().to_string();
        self.form.cli_path = self.cli_path.read(cx).value().to_string();
        self.form.api_key = self.api_key.read(cx).value().to_string();
    }

    /// Validates the form and saves it off the UI thread, closing the dialog on success.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.sync_form(cx);
        self.save_error = None;

        let (config, new_api_key) =
            match build_saved_config(&self.ai.config(), &self.form, self.tool_calling) {
                Ok(values) => values,
                Err(message) => {
                    self.save_error = Some(message);
                    cx.notify();
                    return;
                }
            };

        self.saving = true;
        cx.notify();

        let ai = self.ai.clone();
        let task = runtime::spawn_io(
            cx,
            async move { ai.update_config(config, new_api_key).await },
        );
        let dialog_id = self.dialog_id;
        let window_handle = window.window_handle();

        cx.spawn(async move |this, cx| match task.await {
            Ok(()) => {
                let _ = window_handle.update(cx, |_, window, cx| match dialog_id {
                    Some(id) => window.close_dialog_by_id(id, cx),
                    None => window.close_dialog(cx),
                });
                let _ = this.update(cx, |this, cx| {
                    this.saving = false;
                    this.form.api_key.clear();
                    cx.notify();
                });
            }
            Err(err) => {
                let message = err.to_string();
                let _ = this.update(cx, |this, cx| {
                    this.saving = false;
                    this.save_error = Some(message);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Probes the configured endpoint for tool-calling support.
    pub fn test_tool_calling(&mut self, cx: &mut Context<Self>) {
        if self.testing_tool_calling {
            return;
        }
        self.sync_form(cx);
        let saved = self.ai.config();
        let endpoint = self.form.endpoint_url.trim().trim_end_matches('/');
        let saved_endpoint = saved.endpoint_url.trim().trim_end_matches('/');
        let model = self.form.model.trim();
        let cli_override = self.form.cli_path.trim();
        let saved_cli = saved.cli_path.as_deref().unwrap_or("").trim();
        let dirty = self.form.provider != saved.provider
            || (!self.form.provider.is_cli()
                && (endpoint != saved_endpoint || model != saved.model.trim()))
            || (self.form.provider.is_cli() && cli_override != saved_cli)
            || !self.form.api_key.trim().is_empty()
            || self.form.enabled != saved.enabled;
        if dirty {
            self.tool_calling_error = Some(
                "Unsaved changes — click Save first, then reopen AI Settings and click Test tool \
                 calling."
                    .to_string(),
            );
            cx.notify();
            return;
        }
        self.testing_tool_calling = true;
        self.tool_calling_error = None;
        cx.notify();

        let ai = self.ai.clone();
        let cancel = CancellationToken::new();
        let task = runtime::spawn_io(cx, async move { ai.test_tool_calling(cancel).await });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                this.testing_tool_calling = false;
                match outcome {
                    Ok(support) => {
                        this.tool_calling = support;
                        this.tool_calling_error = None;
                    }
                    Err(prism_core::CoreError::Cancelled) => {}
                    Err(err) => {
                        this.tool_calling_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Focusable for AiSettingsDialogView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn section_label(label: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

impl Render for AiSettingsDialogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .id("ai-settings-dialog")
            .debug_selector(|| "ai-settings-dialog".to_string())
            .gap_3()
            .p_1()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        "Connect Prism to OpenAI, Anthropic, Gemini, local Ollama / LM Studio, \
                         or your signed-in Claude Code / Codex CLI. API keys live strictly in the \
                         OS keyring; CLI mode stores zero credentials in Prism.",
                    ),
            )
            .child(
                v_flex()
                    .gap_1p5()
                    .w_full()
                    .min_w_0()
                    .child(section_label("Provider presets", cx))
                    .child(h_flex().flex_wrap().gap_1p5().w_full().children(
                        PROVIDER_PRESETS.into_iter().map(|preset| {
                            let selected = self.form.provider == preset.provider
                                && (preset.provider.is_cli()
                                    || self.form.endpoint_url.trim().trim_end_matches('/')
                                        == preset.endpoint_url);
                            let mut button = Button::new(preset.id)
                                .xsmall()
                                .label(preset.label)
                                .debug_selector(move || preset.id.to_string())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.apply_preset(preset, window, cx);
                                }));
                            if selected {
                                button = button.primary();
                            } else {
                                button = button.outline();
                            }
                            button
                        }),
                    )),
            )
            .child(
                Checkbox::new("ai-enabled")
                    .checked(self.form.enabled)
                    .label("Enable AI assistant")
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.form.enabled = *checked;
                        cx.notify();
                    })),
            )
            .child(
                Checkbox::new("ai-never-send-row-values")
                    .checked(self.form.never_send_row_values)
                    .label("Metadata-only mode (never send row values to AI)")
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.form.never_send_row_values = *checked;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("ai-never-send-row-values-help")
                    .debug_selector(|| "ai-never-send-row-values-help".to_string())
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        "On by default: Copilot only reads schema and other metadata. Uncheck to \
                         let Copilot read sample rows, documents, cache values, queue messages or \
                         object text; credentials and PII are still redacted.",
                    ),
            )
            .child(
                Checkbox::new("ai-save-history")
                    .checked(self.form.save_history)
                    .label("Save local Copilot history (redacted)")
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.form.save_history = *checked;
                        cx.notify();
                    })),
            )
            .when(self.form.provider.is_cli(), |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .w_full()
                        .min_w_0()
                        .p_3()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary.opacity(0.4))
                        .child(section_label("Local CLI binary (optional override)", cx))
                        .child(Input::new(&self.cli_path).w_full())
                        .child(div().text_xs().text_color(theme.muted_foreground).child(
                            "Uses your existing local sign-in via read-only MCP tools \
                                     (`prism --mcp-stdio`). Built-in shell/edit/web tools are \
                                     disabled. Prism never reads or stores CLI tokens. The active \
                                     model is managed by the CLI.",
                        )),
                )
            })
            .when(!self.form.provider.is_cli(), |this| {
                let loading_models = matches!(self.model_fetch_state, ModelFetchState::Loading);
                let typed_model = self.model.read(cx).value().trim().to_string();
                let picker_feedback: Option<AnyElement> = match &self.model_fetch_state {
                    ModelFetchState::Idle => None,
                    ModelFetchState::Loading => Some(
                        h_flex()
                            .id("ai-models-loading")
                            .debug_selector(|| "ai-models-loading".to_string())
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(Spinner::new().xsmall())
                            .child("Fetching models (timeout 5s)…")
                            .into_any_element(),
                    ),
                    ModelFetchState::CliManaged => Some(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Model is managed by the local CLI.")
                            .into_any_element(),
                    ),
                    ModelFetchState::UnsupportedEndpoint => Some(
                        div()
                            .id("ai-models-unsupported")
                            .debug_selector(|| "ai-models-unsupported".to_string())
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(
                                "Endpoint does not expose /models — enter a model name manually.",
                            )
                            .into_any_element(),
                    ),
                    ModelFetchState::Error(message) => Some(
                        div()
                            .id("ai-models-error")
                            .debug_selector(|| "ai-models-error".to_string())
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.danger)
                            .child(message.clone())
                            .into_any_element(),
                    ),
                    ModelFetchState::Loaded(models) if models.is_empty() => Some(
                        div()
                            .id("ai-models-empty")
                            .debug_selector(|| "ai-models-empty".to_string())
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("No chat models returned — enter a model name manually.")
                            .into_any_element(),
                    ),
                    ModelFetchState::Loaded(models) => {
                        let typed_listed = typed_model.is_empty()
                            || models.iter().any(|model| model.id == typed_model);
                        let visible: Vec<&AiModelOption> =
                            models.iter().take(MAX_VISIBLE_MODEL_CHIPS).collect();
                        let hidden_count = models.len().saturating_sub(visible.len());
                        Some(
                            v_flex()
                                .id("ai-models-list")
                                .debug_selector(|| "ai-models-list".to_string())
                                .gap_1p5()
                                .w_full()
                                .min_w_0()
                                .child(
                                    h_flex().flex_wrap().gap_1().w_full().children(
                                        visible.into_iter().enumerate().map(|(index, option)| {
                                            let is_selected = option.id == typed_model;
                                            let model_id = option.id.clone();
                                            let chip_label = option
                                                .display_name
                                                .clone()
                                                .unwrap_or_else(|| option.id.clone());
                                            let chip_id = format!("ai-model-option-{index}");
                                            let chip_selector = chip_id.clone();
                                            let mut btn = Button::new(chip_id)
                                                .xsmall()
                                                .label(chip_label)
                                                .debug_selector(move || chip_selector.clone())
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.select_model(model_id.clone(), window, cx);
                                                }));
                                            if is_selected {
                                                btn = btn.primary();
                                            } else {
                                                btn = btn.outline();
                                            }
                                            btn
                                        }),
                                    ),
                                )
                                .when(hidden_count > 0, |this| {
                                    this.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "Showing first {} of {} models — type above to specify any model.",
                                                MAX_VISIBLE_MODEL_CHIPS,
                                                models.len()
                                            )),
                                    )
                                })
                                .when(!typed_listed, |this| {
                                    this.child(
                                        div()
                                            .id("ai-model-not-listed")
                                            .debug_selector(|| "ai-model-not-listed".to_string())
                                            .text_xs()
                                            .text_color(theme.warning)
                                            .child(
                                                "Model not listed by this endpoint — it may be \
                                                 deprecated or unavailable.",
                                            ),
                                    )
                                })
                                .into_any_element(),
                        )
                    }
                };

                this.child(
                    v_flex()
                        .gap_1()
                        .w_full()
                        .min_w_0()
                        .child(section_label("Endpoint URL", cx))
                        .child(Input::new(&self.endpoint).w_full()),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .w_full()
                        .min_w_0()
                        .child(section_label("Model", cx))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(Input::new(&self.model).w_full()))
                                .when(loading_models, |row| {
                                    row.child(
                                        Button::new("ai-models-cancel")
                                            .outline()
                                            .small()
                                            .label("Cancel")
                                            .debug_selector(|| "ai-models-cancel".to_string())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_model_fetch(cx);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("ai-models-refresh")
                                        .outline()
                                        .small()
                                        .label("Refresh")
                                        .loading(loading_models)
                                        .disabled(loading_models)
                                        .debug_selector(|| "ai-models-refresh".to_string())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_models(cx);
                                        })),
                                ),
                        )
                        .when_some(picker_feedback, |col, node| col.child(node)),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .w_full()
                        .min_w_0()
                        .child(section_label("API Key", cx))
                        .child(Input::new(&self.api_key).w_full().mask_toggle())
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(
                                    "Leave blank to keep the stored key. Local endpoints such as \
                                     Ollama or LM Studio do not need a key.",
                                ),
                        ),
                )
            })
            .child(
                v_flex()
                    .gap_1()
                    .w_full()
                    .min_w_0()
                    .child(section_label("Tool calling", cx))
                    .child(
                        h_flex()
                            .id("ai-tool-calling-row")
                            .debug_selector(|| "ai-tool-calling-row".to_string())
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .id("ai-tool-calling-badge")
                                    .debug_selector(|| "ai-tool-calling-badge".to_string())
                                    .child(tool_calling_badge(self.tool_calling)),
                            )
                            .when(self.testing_tool_calling, |this| {
                                this.child(Spinner::new().xsmall())
                            })
                            .child(div().flex_1())
                            .child(
                                Button::new("ai-test-tool-calling")
                                    .outline()
                                    .small()
                                    .label("Test tool calling")
                                    .loading(self.testing_tool_calling)
                                    .disabled(self.testing_tool_calling)
                                    .debug_selector(|| "ai-test-tool-calling".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.test_tool_calling(cx);
                                    })),
                            ),
                    )
                    .when_some(self.tool_calling_error.clone(), |this, error| {
                        this.child(
                            div()
                                .id("ai-tool-calling-error")
                                .debug_selector(|| "ai-tool-calling-error".to_string())
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme.danger)
                                .child(error),
                        )
                    }),
            )
            .child(self.render_mcp_export_card(cx))
            .when_some(self.save_error.clone(), |this, error| {
                this.child(
                    div()
                        .id("ai-settings-error")
                        .debug_selector(|| "ai-settings-error".to_string())
                        .w_full()
                        .min_w_0()
                        .p_3()
                        .rounded(theme.radius)
                        .bg(theme.danger.opacity(0.1))
                        .text_sm()
                        .text_color(theme.danger)
                        .child(error),
                )
            })
    }
}

impl AiSettingsDialogView {
    fn render_mcp_export_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mcp_open = self.mcp_open;
        let snippet_result = mcp_open.then(|| self.current_mcp_snippet());

        v_flex()
            .id("ai-mcp-card")
            .debug_selector(|| "ai-mcp-card".to_string())
            .w_full()
            .min_w_0()
            .gap_2()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary.opacity(0.3))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        Button::new("ai-mcp-toggle")
                            .ghost()
                            .xsmall()
                            .label(if mcp_open {
                                "Hide External MCP Clients"
                            } else {
                                "External MCP Clients (Claude Desktop, Cursor, Codex, VS Code)"
                            })
                            .debug_selector(|| "ai-mcp-toggle".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mcp_open = !this.mcp_open;
                                cx.notify();
                            })),
                    ),
            )
            .when_some(snippet_result, |card, snippet_result| {
                card.child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .w_full()
                        .child(section_label("Env:", cx))
                        .children(Environment::ALL.into_iter().map(|env| {
                            let selected = self.mcp_env == env;
                            let id = format!("ai-mcp-env-{}", env_label(env).to_lowercase());
                            let selector = id.clone();
                            let mut btn = Button::new(id)
                                .xsmall()
                                .label(env_label(env))
                                .debug_selector(move || selector.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mcp_env = env;
                                    this.mcp_copy_feedback = None;
                                    cx.notify();
                                }));
                            if selected {
                                btn = btn.primary();
                            } else {
                                btn = btn.outline();
                            }
                            btn
                        }))
                        .child(div().flex_1())
                        .child(
                            Button::new("ai-mcp-copy")
                                .primary()
                                .xsmall()
                                .label("Copy MCP Config")
                                .debug_selector(|| "ai-mcp-copy".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_mcp_config(cx);
                                })),
                        ),
                )
                .child(h_flex().flex_wrap().gap_1().w_full().children(
                    McpClientTarget::ALL.into_iter().map(|target| {
                        let selected = self.mcp_target == target;
                        let id = match target {
                            McpClientTarget::ClaudeDesktop => "ai-mcp-client-claude-desktop",
                            McpClientTarget::ClaudeCode => "ai-mcp-client-claude-code",
                            McpClientTarget::Cursor => "ai-mcp-client-cursor",
                            McpClientTarget::CodexCli => "ai-mcp-client-codex-cli",
                            McpClientTarget::VsCode => "ai-mcp-client-vscode",
                        };
                        let mut btn = Button::new(id)
                            .xsmall()
                            .label(target.label())
                            .debug_selector(move || id.to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mcp_target = target;
                                this.mcp_copy_feedback = None;
                                cx.notify();
                            }));
                        if selected {
                            btn = btn.primary();
                        } else {
                            btn = btn.outline();
                        }
                        btn
                    }),
                ))
                .child({
                    let env_note = snippet_result
                        .as_ref()
                        .ok()
                        .and_then(|snip| snip.env_var_note.clone())
                        .or_else(|| {
                            (!self.mcp_target.supports_env_var_refs()).then(|| {
                                "Claude Desktop does not expand `${VAR}` placeholders in \
                                 claude_desktop_config.json; env references are omitted so \
                                 literal strings are never passed to Prism."
                                    .to_string()
                            })
                        });
                    v_flex()
                        .gap_0p5()
                        .w_full()
                        .child(
                            Checkbox::new("ai-mcp-session-token-ref")
                                .checked(
                                    self.mcp_include_session_token_ref
                                        && self.mcp_target.supports_env_var_refs(),
                                )
                                .disabled(!self.mcp_target.supports_env_var_refs())
                                .label(
                                    "Include PRISM_MCP_SESSION_TOKEN env reference (no secret value)",
                                )
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    this.mcp_include_session_token_ref = *checked;
                                    this.mcp_copy_feedback = None;
                                    cx.notify();
                                })),
                        )
                        .when_some(env_note, |col, note| {
                            col.child(
                                div()
                                    .id("ai-mcp-env-note")
                                    .debug_selector(|| "ai-mcp-env-note".to_string())
                                    .pl(px(22.))
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(note),
                            )
                        })
                })
                .when(self.mcp_env == Environment::Prod, |col| {
                    col.child(
                        div()
                            .id("ai-mcp-prod-warning")
                            .debug_selector(|| "ai-mcp-prod-warning".to_string())
                            .text_xs()
                            .text_color(theme.warning)
                            .child("Prod MCP is metadata-only and fails closed on row/log reads."),
                    )
                })
                .child(match snippet_result {
                    Ok(snippet) => {
                        v_flex()
                            .gap_1()
                            .w_full()
                            .min_w_0()
                            .child(div().text_xs().text_color(theme.muted_foreground).child(
                                format!("{} · {}", snippet.format.label(), snippet.file_hint),
                            ))
                            .child(
                                div()
                                    .id("ai-mcp-preview")
                                    .debug_selector(|| "ai-mcp-preview".to_string())
                                    .w_full()
                                    .min_w_0()
                                    .p_2()
                                    .rounded(px(6.))
                                    .bg(theme.background)
                                    .border_1()
                                    .border_color(theme.border)
                                    .font_family(theme.mono_font_family.clone())
                                    .text_xs()
                                    .child(snippet.content),
                            )
                            .into_any_element()
                    }
                    Err(err) => div()
                        .id("ai-mcp-error")
                        .debug_selector(|| "ai-mcp-error".to_string())
                        .text_xs()
                        .text_color(theme.danger)
                        .child(err.to_string())
                        .into_any_element(),
                })
                .when_some(
                    self.mcp_copy_feedback.clone(),
                    |col, (is_error, msg)| {
                        col.child(
                            div()
                                .id("ai-mcp-status")
                                .debug_selector(|| "ai-mcp-status".to_string())
                                .text_xs()
                                .text_color(if is_error {
                                    theme.danger
                                } else {
                                    theme.success
                                })
                                .child(msg),
                        )
                    },
                )
            })
    }
}

fn tool_calling_badge(support: ToolCallingSupport) -> AnyElement {
    match support {
        ToolCallingSupport::Native => Tag::new()
            .with_variant(TagVariant::Success)
            .small()
            .child("Native")
            .into_any_element(),
        ToolCallingSupport::Unsupported => Tag::new()
            .with_variant(TagVariant::Warning)
            .small()
            .child("Unsupported (SQL-only fallback)")
            .into_any_element(),
        ToolCallingSupport::Unknown => Tag::new()
            .with_variant(TagVariant::Secondary)
            .small()
            .outline()
            .child("Unknown")
            .into_any_element(),
    }
}

/// Opens the AI settings dialog.
pub fn open_ai_settings_dialog(window: &mut Window, cx: &mut App) {
    let ai = AppServices::global(cx).ai.clone();
    let view = cx.new(|cx| AiSettingsDialogView::new(ai, window, cx));
    let dialog_view = view.clone();

    let dialog_id = window.open_dialog(cx, move |dialog, _window, cx| {
        let save_view = dialog_view.clone();
        let saving = save_view.read(cx).saving;
        dialog
            .title("AI Settings")
            .w(px(560.))
            .child(dialog_view.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Cancel")))
                    .child(
                        Button::new("ai-settings-save")
                            .primary()
                            .label("Save")
                            .loading(saving)
                            .disabled(saving)
                            .on_click(move |_, window, cx| {
                                save_view.update(cx, |this, cx| this.save(window, cx));
                            }),
                    ),
            )
    });

    view.update(cx, |this, _| this.dialog_id = Some(dialog_id));
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
    use prism_core::{AiAssistant as _, AiConfig, AiProviderKind, ToolCallingSupport};

    use super::{AiSettingsDialogView, AiSettingsForm, build_saved_config};
    use crate::runtime::TokioRuntime;

    fn render(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        for _ in 0..3 {
            cx.update(|window, cx| window.render_frame(cx));
            cx.run_until_parked();
        }
    }

    fn settle(cx: &mut VisualTestContext, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
        for _ in 0..600 {
            cx.run_until_parked();
            if ready(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        cx.run_until_parked();
        assert!(ready(cx), "timed out waiting for the dialog condition");
    }

    #[test]
    fn form_prefills_config_without_the_secret() {
        let config = AiConfig {
            endpoint_url: "http://localhost:11434/v1".to_string(),
            model: "llama3".to_string(),
            enabled: true,
            ..AiConfig::default()
        };
        let form = AiSettingsForm::from_config(&config);
        assert!(form.enabled);
        assert_eq!(form.endpoint_url, config.endpoint_url);
        assert_eq!(form.model, config.model);
        assert!(form.api_key.is_empty());
        assert_eq!(form.never_send_row_values, config.never_send_row_values);
        assert_eq!(form.save_history, config.save_history);
    }

    #[test]
    fn never_send_row_values_round_trips_in_the_form() {
        let config = AiConfig {
            never_send_row_values: true,
            ..AiConfig::default()
        };
        let form = AiSettingsForm::from_config(&config);
        assert!(form.never_send_row_values);
        let (built, _) = form.build().expect("valid form");
        assert!(built.never_send_row_values);

        let disabled = AiSettingsForm {
            never_send_row_values: false,
            ..AiSettingsForm::from_config(&config)
        };
        let (built, _) = disabled.build().expect("valid form");
        assert!(!built.never_send_row_values);
    }

    #[test]
    fn save_history_round_trips_in_the_form() {
        let config = AiConfig {
            save_history: false,
            ..AiConfig::default()
        };
        let form = AiSettingsForm::from_config(&config);
        assert!(!form.save_history);
        let (built, _) = form.build().expect("valid form");
        assert!(!built.save_history);

        let enabled = AiSettingsForm {
            save_history: true,
            ..AiSettingsForm::from_config(&config)
        };
        let (built, _) = enabled.build().expect("valid form");
        assert!(built.save_history);
    }

    #[test]
    fn blank_api_key_is_kept_as_none() {
        let form = AiSettingsForm {
            provider: AiProviderKind::OpenAiCompatible,
            enabled: true,
            endpoint_url: " https://api.openai.com/v1/ ".to_string(),
            model: " gpt-4o-mini ".to_string(),
            cli_path: String::new(),
            api_key: "   ".to_string(),
            never_send_row_values: false,
            save_history: true,
        };
        let (config, key) = form.build().unwrap();
        assert_eq!(config.endpoint_url, "https://api.openai.com/v1");
        assert_eq!(config.model, "gpt-4o-mini");
        assert!(config.enabled);
        assert_eq!(key, None);
    }

    #[test]
    fn api_key_is_trimmed_and_returned_when_typed() {
        let form = AiSettingsForm {
            provider: AiProviderKind::OpenAiCompatible,
            enabled: false,
            endpoint_url: "https://gateway.internal/v1/".to_string(),
            model: "custom".to_string(),
            cli_path: String::new(),
            api_key: "  sk-typed  ".to_string(),
            never_send_row_values: false,
            save_history: true,
        };
        let (config, key) = form.build().unwrap();
        assert_eq!(config.endpoint_url, "https://gateway.internal/v1");
        assert_eq!(key.as_deref(), Some("sk-typed"));
    }

    #[test]
    fn debug_output_redacts_the_api_key() {
        let form = AiSettingsForm {
            provider: AiProviderKind::OpenAiCompatible,
            enabled: true,
            endpoint_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
            cli_path: String::new(),
            api_key: "sk-super-secret".to_string(),
            never_send_row_values: false,
            save_history: true,
        };
        let debug = format!("{form:?}");
        assert!(debug.contains("endpoint_url"));
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("sk-super-secret"));
    }

    #[test]
    fn invalid_endpoint_or_model_is_rejected() {
        let base = AiSettingsForm {
            provider: AiProviderKind::OpenAiCompatible,
            enabled: true,
            endpoint_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
            cli_path: String::new(),
            api_key: String::new(),
            never_send_row_values: false,
            save_history: true,
        };

        let mut empty_endpoint = base.clone();
        empty_endpoint.endpoint_url = "   ".to_string();
        assert!(empty_endpoint.build().is_err());

        let mut bad_scheme = base.clone();
        bad_scheme.endpoint_url = "ftp://example.test/v1".to_string();
        assert!(bad_scheme.build().is_err());

        let mut empty_model = base;
        empty_model.model = "  ".to_string();
        assert!(empty_model.build().is_err());
    }

    #[test]
    fn saving_preserves_tool_calling_when_unchanged_and_resets_when_target_changes() {
        let current = AiConfig {
            provider: AiProviderKind::OpenAiCompatible,
            endpoint_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
            enabled: true,
            tool_calling: ToolCallingSupport::Native,
            never_send_row_values: true,
            save_history: true,
            ..AiConfig::default()
        };
        let form = AiSettingsForm::from_config(&current);
        let (saved, _) = build_saved_config(&current, &form, ToolCallingSupport::Native).unwrap();
        assert_eq!(saved.tool_calling, ToolCallingSupport::Native);
        assert!(saved.never_send_row_values);

        let mut changed_model = AiSettingsForm::from_config(&current);
        changed_model.model = "gpt-4.1-mini".to_string();
        let (saved, _) =
            build_saved_config(&current, &changed_model, ToolCallingSupport::Native).unwrap();
        assert_eq!(saved.tool_calling, ToolCallingSupport::Unknown);

        let mut changed_endpoint = AiSettingsForm::from_config(&current);
        changed_endpoint.endpoint_url = "https://gateway.internal/v1".to_string();
        let (saved, _) =
            build_saved_config(&current, &changed_endpoint, ToolCallingSupport::Native).unwrap();
        assert_eq!(saved.tool_calling, ToolCallingSupport::Unknown);
    }

    #[gpui_kit::test]
    fn dialog_shows_privacy_checkbox_and_tests_tool_calling(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let ai = Arc::new(crate::test_support::TestAiAssistant::new());
        ai.set_tool_calling_probe(Ok(ToolCallingSupport::Unsupported));
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            cx.set_global(TokioRuntime::new().expect("test I/O runtime"));
        });
        let captured: Rc<RefCell<Option<Entity<AiSettingsDialogView>>>> = Rc::default();
        let capture = captured.clone();
        let ai_for_view = ai.clone();
        let (_, vcx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| AiSettingsDialogView::new(ai_for_view.clone(), window, cx));
            *capture.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = captured
            .borrow_mut()
            .take()
            .expect("the window builds the AI settings dialog");

        render(vcx);
        assert!(vcx.debug_bounds("ai-settings-dialog").is_some());
        assert!(vcx.debug_bounds("ai-tool-calling-badge").is_some());
        assert!(vcx.debug_bounds("ai-never-send-row-values-help").is_some());
        assert!(
            view.read_with(vcx, |view, _| view.form.never_send_row_values),
            "metadata-only mode is on by default"
        );

        vcx.update(|window, cx| {
            window.click("ai-never-send-row-values", cx);
        });
        vcx.run_until_parked();
        assert!(
            !view.read_with(vcx, |view, _| view.form.never_send_row_values),
            "the privacy checkbox can opt into row values"
        );

        vcx.update(|window, cx| {
            window.click("ai-save-history", cx);
        });
        vcx.run_until_parked();
        assert!(
            !view.read_with(vcx, |view, _| view.form.save_history),
            "the history checkbox updates the form"
        );

        vcx.update(|window, cx| {
            window.click("ai-test-tool-calling", cx);
        });
        settle(vcx, |vcx| {
            view.read_with(vcx, |view, _| {
                !view.testing_tool_calling && view.tool_calling == ToolCallingSupport::Unsupported
            })
        });
        render(vcx);
        assert!(vcx.debug_bounds("ai-tool-calling-badge").is_some());
        assert_eq!(ai.config().tool_calling, ToolCallingSupport::Unsupported);

        ai.set_tool_calling_probe(Err("endpoint rejected probe".to_string()));
        render(vcx);
        vcx.update(|window, cx| {
            window.click("ai-test-tool-calling", cx);
        });
        settle(vcx, |vcx| {
            view.read_with(vcx, |view, _| {
                !view.testing_tool_calling && view.tool_calling_error.is_some()
            })
        });
        render(vcx);
        assert!(
            vcx.debug_bounds("ai-tool-calling-error").is_some(),
            "probe failures render inline next to the badge"
        );
    }

    #[test]
    fn gemini_preset_uses_current_model_and_cli_form_drops_endpoint_and_key() {
        let gemini = super::PROVIDER_PRESETS
            .iter()
            .find(|preset| preset.id == "preset-gemini")
            .expect("Gemini preset exists");
        assert_eq!(gemini.provider, AiProviderKind::Gemini);
        assert_eq!(
            gemini.endpoint_url,
            "https://generativelanguage.googleapis.com/v1beta/openai"
        );
        assert_eq!(gemini.model, "gemini-3.5-flash-lite");

        let cli_form = AiSettingsForm {
            provider: AiProviderKind::ClaudeCli,
            enabled: true,
            endpoint_url: "https://ignored.example/v1".to_string(),
            model: "ignored".to_string(),
            cli_path: "  /usr/local/bin/claude  ".to_string(),
            api_key: "must-be-ignored".to_string(),
            never_send_row_values: true,
            save_history: true,
        };
        let (built, key) = cli_form.build().expect("CLI form builds cleanly");
        assert_eq!(built.provider, AiProviderKind::ClaudeCli);
        assert!(built.endpoint_url.is_empty());
        assert_eq!(built.cli_path.as_deref(), Some("/usr/local/bin/claude"));
        assert_eq!(key, None);
    }

    #[gpui_kit::test]
    fn test_tool_calling_blocks_when_form_has_unsaved_changes(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let ai = Arc::new(crate::test_support::TestAiAssistant::new());
        ai.set_tool_calling_probe(Ok(ToolCallingSupport::Native));
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            cx.set_global(TokioRuntime::new().expect("test I/O runtime"));
        });
        let captured: Rc<RefCell<Option<Entity<AiSettingsDialogView>>>> = Rc::default();
        let capture = captured.clone();
        let ai_for_view = ai.clone();
        let (_, vcx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| AiSettingsDialogView::new(ai_for_view.clone(), window, cx));
            *capture.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = captured.borrow_mut().take().unwrap();

        render(vcx);
        vcx.update(|window, cx| {
            window.click("preset-gemini", cx);
        });
        render(vcx);
        vcx.update(|window, cx| {
            window.click("ai-test-tool-calling", cx);
        });
        render(vcx);
        let error = view
            .read_with(vcx, |view, _| view.tool_calling_error.clone())
            .expect("dirty guard must report unsaved changes");
        assert!(error.contains("Unsaved changes"), "{error}");
        assert!(
            vcx.debug_bounds("ai-tool-calling-error").is_some(),
            "unsaved-changes guard renders inline"
        );
        assert_eq!(
            ai.config().provider,
            AiProviderKind::OpenAiCompatible,
            "dirty probe must not mutate saved config"
        );
    }

    #[gpui_kit::test]
    fn model_picker_covers_loading_cancel_success_empty_unsupported_error_and_cli(
        cx: &mut TestAppContext,
    ) {
        use std::sync::Mutex;

        use crate::state::{AiModelDiscovery, AiModelListOutcome, AiModelOption};

        cx.executor().allow_parking();
        let ai = Arc::new(crate::test_support::TestAiAssistant::new());
        let scripted: Arc<Mutex<Result<AiModelListOutcome, String>>> =
            Arc::new(Mutex::new(Ok(AiModelListOutcome::Models(vec![
                AiModelOption {
                    id: "gpt-4.1-mini".to_string(),
                    display_name: None,
                },
                AiModelOption {
                    id: "gpt-4o-mini".to_string(),
                    display_name: None,
                },
            ]))));
        let wait_for_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let scripted_cb = scripted.clone();
        let wait_cb = wait_for_cancel.clone();

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            cx.set_global(TokioRuntime::new().expect("test I/O runtime"));
            cx.set_global(AiModelDiscovery::new(Arc::new(
                move |provider, _, _, cancel| {
                    let scripted = scripted_cb.clone();
                    let wait = wait_cb.load(std::sync::atomic::Ordering::SeqCst);
                    Box::pin(async move {
                        if provider.is_cli() {
                            return Ok(AiModelListOutcome::CliManaged);
                        }
                        if wait {
                            cancel.cancelled().await;
                            return Err(prism_core::CoreError::Cancelled);
                        }
                        scripted
                            .lock()
                            .unwrap()
                            .clone()
                            .map_err(prism_core::CoreError::Auth)
                    })
                },
            )));
        });

        let captured: Rc<RefCell<Option<Entity<AiSettingsDialogView>>>> = Rc::default();
        let capture = captured.clone();
        let ai_for_view = ai.clone();
        let (_, vcx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| AiSettingsDialogView::new(ai_for_view.clone(), window, cx));
            *capture.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = captured.borrow_mut().take().unwrap();

        // Loading + cancel
        wait_for_cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        render(vcx);
        vcx.update(|window, cx| window.click("ai-models-refresh", cx));
        render(vcx);
        assert!(vcx.debug_bounds("ai-models-loading").is_some());
        assert!(vcx.debug_bounds("ai-models-cancel").is_some());
        vcx.update(|window, cx| window.click("ai-models-cancel", cx));
        render(vcx);
        assert!(matches!(
            view.read_with(vcx, |v, _| v.model_fetch_state.clone()),
            super::ModelFetchState::Idle
        ));

        // Success + select model pill
        wait_for_cancel.store(false, std::sync::atomic::Ordering::SeqCst);
        vcx.update(|window, cx| window.click("ai-models-refresh", cx));
        settle(vcx, |vcx| {
            view.read_with(vcx, |v, _| {
                matches!(v.model_fetch_state, super::ModelFetchState::Loaded(_))
            })
        });
        render(vcx);
        assert!(vcx.debug_bounds("ai-models-list").is_some());
        vcx.update(|window, cx| window.click("ai-model-option-0", cx));
        render(vcx);
        assert_eq!(
            view.read_with(vcx, |v, cx| v.model.read(cx).value().to_string()),
            "gpt-4.1-mini"
        );

        // Missing typed model shows amber warning
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.model.update(cx, |input, cx| {
                    input.set_value("legacy-deprecated-model", window, cx);
                });
                cx.notify();
            });
        });
        render(vcx);
        assert!(vcx.debug_bounds("ai-model-not-listed").is_some());

        // Empty list
        *scripted.lock().unwrap() = Ok(AiModelListOutcome::Models(Vec::new()));
        vcx.update(|window, cx| window.click("ai-models-refresh", cx));
        settle(vcx, |vcx| {
            view.read_with(vcx, |v, _| {
                matches!(
                    v.model_fetch_state,
                    super::ModelFetchState::Loaded(ref items) if items.is_empty()
                )
            })
        });
        render(vcx);
        assert!(vcx.debug_bounds("ai-models-empty").is_some());

        // Unsupported endpoint (404)
        *scripted.lock().unwrap() = Ok(AiModelListOutcome::UnsupportedEndpoint);
        vcx.update(|window, cx| window.click("ai-models-refresh", cx));
        settle(vcx, |vcx| {
            view.read_with(vcx, |v, _| {
                matches!(
                    v.model_fetch_state,
                    super::ModelFetchState::UnsupportedEndpoint
                )
            })
        });
        render(vcx);
        assert!(vcx.debug_bounds("ai-models-unsupported").is_some());

        // Error state keeps manual entry intact
        *scripted.lock().unwrap() = Err("Authentication failed (HTTP 401).".to_string());
        vcx.update(|window, cx| window.click("ai-models-refresh", cx));
        settle(vcx, |vcx| {
            view.read_with(vcx, |v, _| {
                matches!(v.model_fetch_state, super::ModelFetchState::Error(_))
            })
        });
        render(vcx);
        assert!(vcx.debug_bounds("ai-models-error").is_some());

        // CLI preset hides Refresh and reports CLI-managed
        vcx.update(|window, cx| window.click("preset-claude-cli", cx));
        render(vcx);
        assert!(vcx.debug_bounds("ai-models-refresh").is_none());
        assert!(matches!(
            view.read_with(vcx, |v, _| v.model_fetch_state.clone()),
            super::ModelFetchState::CliManaged
        ));
    }

    #[gpui_kit::test]
    fn mcp_config_card_previews_copies_and_reports_errors(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            cx.set_global(TokioRuntime::new().expect("test I/O runtime"));
        });
        let ai = Arc::new(crate::test_support::TestAiAssistant::new());
        let captured: Rc<RefCell<Option<Entity<AiSettingsDialogView>>>> = Rc::default();
        let capture = captured.clone();
        let ai_for_view = ai.clone();
        let (_, vcx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| AiSettingsDialogView::new(ai_for_view.clone(), window, cx));
            *capture.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = captured.borrow_mut().take().unwrap();

        render(vcx);
        vcx.update(|window, cx| window.click("ai-mcp-toggle", cx));
        render(vcx);
        assert!(vcx.debug_bounds("ai-mcp-preview").is_some());

        vcx.update(|window, cx| window.click("ai-mcp-env-prod", cx));
        vcx.update(|window, cx| window.click("ai-mcp-client-codex-cli", cx));
        vcx.update(|window, cx| window.click("ai-mcp-session-token-ref", cx));
        render(vcx);
        assert!(vcx.debug_bounds("ai-mcp-prod-warning").is_some());

        vcx.update(|window, cx| window.click("ai-mcp-copy", cx));
        render(vcx);
        let copied = vcx.update(|_, cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default()
        });
        assert!(copied.contains("[mcp_servers.prism_prod]"), "{copied}");
        assert!(copied.contains("PRISM_MCP_SESSION_TOKEN"), "{copied}");
        let (is_err, msg) = view
            .read_with(vcx, |v, _| v.mcp_copy_feedback.clone())
            .expect("copy feedback set");
        assert!(!is_err);
        assert!(msg.contains("Copied Codex CLI config (Prod)."), "{msg}");

        // Claude Desktop omits env-var placeholders and displays the limitation note.
        vcx.update(|window, cx| window.click("ai-mcp-client-claude-desktop", cx));
        render(vcx);
        assert!(vcx.debug_bounds("ai-mcp-env-note").is_some());
        vcx.update(|window, cx| window.click("ai-mcp-copy", cx));
        render(vcx);
        let copied_claude_desktop = vcx.update(|_, cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default()
        });
        assert!(!copied_claude_desktop.contains("PRISM_MCP_SESSION_TOKEN"));
        assert!(!copied_claude_desktop.contains("${"));

        // Cursor uses `${env:VAR}` syntax and Claude Code single-quotes `--env` before `--transport stdio`.
        vcx.update(|window, cx| window.click("ai-mcp-client-cursor", cx));
        vcx.update(|window, cx| window.click("ai-mcp-copy", cx));
        render(vcx);
        let copied_cursor = vcx.update(|_, cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default()
        });
        assert!(copied_cursor.contains("${env:PRISM_MCP_SESSION_TOKEN}"));

        vcx.update(|window, cx| window.click("ai-mcp-client-claude-code", cx));
        vcx.update(|window, cx| window.click("ai-mcp-copy", cx));
        render(vcx);
        assert!(vcx.debug_bounds("ai-mcp-env-note").is_some());
        let copied_claude_code = vcx.update(|_, cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default()
        });
        assert!(copied_claude_code.contains(
            "--env 'PRISM_MCP_SESSION_TOKEN=${PRISM_MCP_SESSION_TOKEN}' --transport stdio"
        ));

        // Invalid executable path reports inline error instead of copying.
        vcx.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.mcp_exe_path = "bad\npath.exe".to_string();
                cx.notify();
            });
        });
        render(vcx);
        assert!(vcx.debug_bounds("ai-mcp-error").is_some());
        vcx.update(|window, cx| window.click("ai-mcp-copy", cx));
        render(vcx);
        let (is_err, _) = view
            .read_with(vcx, |v, _| v.mcp_copy_feedback.clone())
            .expect("error feedback set");
        assert!(is_err);
    }
}
