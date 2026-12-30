//! GitHub Copilot / assistant-ui inspired unified composer card for the Copilot island.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::CopilotPanel;
use crate::icons::Lucide;

/// Renders the fixed bottom composer card with safe bottom padding so text never clips.
pub(super) fn render(panel: &CopilotPanel, cx: &mut Context<CopilotPanel>) -> AnyElement {
    let theme = cx.theme().clone();
    let is_dark = theme.is_dark();
    let configured = panel.ai.is_configured();
    let running = panel.running.is_some();
    let metadata_only = panel.ai.config().never_send_row_values;
    let send_bg = if is_dark {
        rgb(0x38bdf8)
    } else {
        rgb(0x0284c7)
    };
    let send_fg = if is_dark {
        rgb(0x07131e)
    } else {
        rgb(0xffffff)
    };

    let action = if running {
        Button::new("copilot-stop")
            .danger()
            .outline()
            .xsmall()
            .label("Stop")
            .tooltip("Stop the current run (Esc)")
            .debug_selector(|| "copilot-stop".to_string())
            .on_click(cx.listener(|panel, _, _, cx| panel.stop(cx)))
            .into_any_element()
    } else {
        Button::new("copilot-send")
            .text()
            .xsmall()
            .rounded(px(6.))
            .h(px(26.))
            .px_2p5()
            .accessibility_label("Send")
            .disabled(!configured)
            .tooltip(if configured {
                "Send prompt (Enter)"
            } else {
                "Configure an AI backend first"
            })
            .debug_selector(|| "copilot-send".to_string())
            .bg(send_bg)
            .text_color(send_fg)
            .when(!configured, |this| this.opacity(0.45))
            .on_click(cx.listener(|panel, _, window, cx| panel.send_prompt(window, cx)))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.))
                    .child(Icon::from(Lucide::Send).size(px(12.)).text_color(send_fg))
                    .child(div().text_xs().font_semibold().child("Send")),
            )
            .into_any_element()
    };

    let card = v_flex()
        .w_full()
        .min_w_0()
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .overflow_hidden()
        .child(
            div().w_full().min_w_0().px_2p5().pt_2().pb_1().child(
                Input::new(&panel.prompt)
                    .appearance(false)
                    .small()
                    .w_full()
                    .min_w_0()
                    .aria_label("Ask Copilot"),
            ),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .px_2p5()
                .pb_2()
                .pt_1()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(5.))
                        .bg(theme.secondary)
                        .child(
                            Icon::from(Lucide::Lock)
                                .size(px(10.))
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.))
                                .text_color(theme.muted_foreground)
                                .child(if metadata_only {
                                    "Metadata-only"
                                } else {
                                    "Read-only"
                                }),
                        ),
                )
                .child(div().flex_shrink_0().child(action)),
        );

    v_flex()
        .id("copilot-composer")
        .debug_selector(|| "copilot-composer".to_string())
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap_1p5()
        .px_3()
        .pt_2p5()
        .pb_3()
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.secondary.opacity(0.25))
        .child(card)
        .child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_size(px(11.))
                .line_height(relative(1.3))
                .text_color(theme.muted_foreground)
                .child("Read-only · Enter sends · SQL never runs without you."),
        )
        .into_any_element()
}
