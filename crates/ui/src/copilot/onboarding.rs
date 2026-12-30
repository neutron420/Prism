//! Calm, zero-slop onboarding empty state for Prism Copilot.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use prism_core::{AiConfig, AiProviderKind};

use super::{CopilotEvent, CopilotPanel};
use crate::icons::Lucide;
use crate::runtime;

fn quick_connect(
    panel: &mut CopilotPanel,
    provider: AiProviderKind,
    endpoint_url: &'static str,
    model: &'static str,
    cx: &mut Context<CopilotPanel>,
) {
    let current = panel.ai.config();
    let config = AiConfig {
        provider,
        endpoint_url: endpoint_url.to_string(),
        model: model.to_string(),
        enabled: true,
        never_send_row_values: current.never_send_row_values,
        save_history: current.save_history,
        allow_prod_metadata: current.allow_prod_metadata,
        max_rows_to_model: current.max_rows_to_model,
        ..AiConfig::default()
    };
    let ai = panel.ai.clone();
    let task = runtime::spawn_io(cx, async move { ai.update_config(config, None).await });
    cx.spawn(async move |this, cx| {
        let _ = task.await;
        let _ = this.update(cx, |_, cx| {
            cx.notify();
        });
    })
    .detach();
}

struct QuickOption {
    id: &'static str,
    icon: Lucide,
    title: &'static str,
    subtitle: &'static str,
    action_label: &'static str,
    provider: AiProviderKind,
    endpoint_url: &'static str,
    model: &'static str,
}

fn quick_option_row(option: QuickOption, cx: &mut Context<CopilotPanel>) -> AnyElement {
    let theme = cx.theme().clone();
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2p5()
        .px_3()
        .py_2()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary.opacity(0.45))
        .child(
            Icon::from(option.icon)
                .size(px(14.))
                .text_color(theme.muted_foreground)
                .flex_shrink_0(),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.foreground)
                        .child(option.title),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(option.subtitle),
                ),
        )
        .child(
            Button::new(option.id)
                .outline()
                .xsmall()
                .flex_shrink_0()
                .label(option.action_label)
                .debug_selector(move || option.id.to_string())
                .on_click(cx.listener(move |panel, _, _, cx| {
                    quick_connect(
                        panel,
                        option.provider,
                        option.endpoint_url,
                        option.model,
                        cx,
                    );
                })),
        )
        .into_any_element()
}

/// Renders the unconfigured Copilot welcome card with 1-click local options and API key setup.
pub(super) fn render_unconfigured(cx: &mut Context<CopilotPanel>) -> AnyElement {
    let theme = cx.theme().clone();
    v_flex()
        .id("copilot-unconfigured")
        .debug_selector(|| "copilot-unconfigured".to_string())
        .w_full()
        .min_w_0()
        .items_center()
        .gap_3p5()
        .px_4()
        .py_6()
        .child(
            v_flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .w(px(36.))
                        .h(px(36.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::from(Lucide::Sparkles)
                                .size(px(18.))
                                .text_color(theme.foreground),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground)
                        .child("Set up Prism Copilot"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child("Read-only by default. Metadata-only unless you opt in."),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(quick_option_row(
                    QuickOption {
                        id: "copilot-connect-claude-cli",
                        icon: Lucide::Terminal,
                        title: "Claude Code CLI",
                        subtitle: "Local sign-in with read-only MCP.",
                        action_label: "Connect",
                        provider: AiProviderKind::ClaudeCli,
                        endpoint_url: "",
                        model: "default",
                    },
                    cx,
                ))
                .child(quick_option_row(
                    QuickOption {
                        id: "copilot-connect-codex-cli",
                        icon: Lucide::Terminal,
                        title: "Codex CLI",
                        subtitle: "Local sign-in, read-only sandbox.",
                        action_label: "Connect",
                        provider: AiProviderKind::CodexCli,
                        endpoint_url: "",
                        model: "default",
                    },
                    cx,
                ))
                .child(quick_option_row(
                    QuickOption {
                        id: "copilot-connect-ollama",
                        icon: Lucide::Server,
                        title: "Local Ollama",
                        subtitle: "Free offline model on 127.0.0.1:11434.",
                        action_label: "Use",
                        provider: AiProviderKind::OpenAiCompatible,
                        endpoint_url: "http://127.0.0.1:11434/v1",
                        model: "llama3.2",
                    },
                    cx,
                )),
        )
        .child(
            Button::new("copilot-configure-ai")
                .primary()
                .small()
                .w_full()
                .label("Configure AI / API Key…")
                .debug_selector(|| "copilot-configure-ai".to_string())
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(CopilotEvent::OpenAiSettings);
                })),
        )
        .into_any_element()
}
