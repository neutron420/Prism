//! Calm, zero-slop onboarding empty state for Prism Copilot.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{CopilotEvent, CopilotPanel};
use crate::icons::Lucide;

fn option_row(icon: Lucide, title: &'static str, subtitle: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap_2p5()
        .px_3()
        .py_2()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary.opacity(0.45))
        .child(
            Icon::from(icon)
                .size(px(14.))
                .mt(px(2.))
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
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(subtitle),
                ),
        )
        .into_any_element()
}

/// Renders the unconfigured Copilot welcome card with clear setup options.
pub(super) fn render_unconfigured(cx: &mut Context<CopilotPanel>) -> AnyElement {
    let theme = cx.theme().clone();
    v_flex()
        .id("copilot-unconfigured")
        .debug_selector(|| "copilot-unconfigured".to_string())
        .w_full()
        .min_w_0()
        .items_center()
        .gap_4()
        .px_4()
        .py_8()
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
                .child(option_row(
                    Lucide::Terminal,
                    "Claude Code or Codex CLI",
                    "Use your existing local sign-in with read-only MCP tools.",
                    cx,
                ))
                .child(option_row(
                    Lucide::Server,
                    "Ollama / LM Studio",
                    "Free offline models running on localhost.",
                    cx,
                ))
                .child(option_row(
                    Lucide::KeyRound,
                    "OpenAI · Anthropic · Gemini",
                    "Official API keys stored in the OS keyring.",
                    cx,
                )),
        )
        .child(
            Button::new("copilot-configure-ai")
                .primary()
                .small()
                .w_full()
                .label("Configure AI…")
                .debug_selector(|| "copilot-configure-ai".to_string())
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(CopilotEvent::OpenAiSettings);
                })),
        )
        .into_any_element()
}
