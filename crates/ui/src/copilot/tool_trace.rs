//! GitHub Copilot-inspired compact, collapsible tool-call trace.

use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::CopilotPanel;
use super::model::{ToolStepState, ToolStepView};

/// Renders the tool trace of one assistant turn as compact neutral rows (no giant red walls).
pub(super) fn render(
    turn_ix: usize,
    steps: &[ToolStepView],
    cx: &mut Context<CopilotPanel>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let is_dark = theme.is_dark();
    let row_bg: Hsla = if is_dark {
        rgba(0xffffff05).into()
    } else {
        rgba(0x00000003).into()
    };
    let row_border: Hsla = if is_dark {
        rgba(0xffffff10).into()
    } else {
        theme.border
    };
    let row_hover: Hsla = if is_dark {
        rgba(0xffffff0b).into()
    } else {
        rgba(0x00000008).into()
    };
    let success_color: Hsla = if is_dark {
        rgb(0x34d399).into()
    } else {
        rgb(0x059669).into()
    };
    let running_color: Hsla = if is_dark {
        rgb(0x38bdf8).into()
    } else {
        rgb(0x0284c7).into()
    };
    let issue_color: Hsla = if is_dark {
        rgb(0xfbbf24).into()
    } else {
        rgb(0xb45309).into()
    };
    let evidence_bg: Hsla = if is_dark {
        rgba(0xffffff08).into()
    } else {
        rgba(0x00000005).into()
    };

    let mut list = v_flex()
        .id(("copilot-tool-trace", turn_ix))
        .debug_selector(|| "copilot-tool-trace".to_string())
        .w_full()
        .min_w_0()
        .gap_1();

    for (step_ix, step) in steps.iter().enumerate() {
        let expanded = step.expanded;
        let selector = format!("copilot-tool-step-{turn_ix}-{step_ix}");
        let chevron = if expanded { "▾" } else { "▸" };

        if let ToolStepState::Failed(message) = &step.state {
            let selector_for_debug = selector.clone();
            let detail_selector = format!("copilot-tool-evidence-{turn_ix}-{step_ix}");
            let mut failed_row = h_flex()
                .id(selector)
                .test_support()
                .debug_selector(move || selector_for_debug.clone())
                .w_full()
                .min_w_0()
                .gap_1p5()
                .items_center()
                .px(px(9.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(row_border)
                .bg(row_bg)
                .cursor_pointer()
                .hover(|this| this.bg(row_hover))
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.toggle_tool_step(turn_ix, step_ix, cx);
                }))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.))
                        .text_color(theme.muted_foreground)
                        .child(chevron),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.))
                        .font_bold()
                        .line_height(relative(1.))
                        .text_color(issue_color)
                        .child("•"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(step.label.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(evidence_bg)
                        .text_size(px(10.))
                        .text_color(issue_color)
                        .child(if expanded { "hide" } else { "details" }),
                );
            failed_row = failed_row.overflow_hidden();
            list = list.child(failed_row);
            if expanded {
                list = list.child(
                    div()
                        .id(detail_selector.clone())
                        .debug_selector(move || detail_selector.clone())
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(row_border)
                        .bg(row_bg)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(message.clone()),
                );
            }
            continue;
        }

        let mut row = h_flex()
            .id(selector)
            .test_support()
            .debug_selector({
                let selector = format!("copilot-tool-step-{turn_ix}-{step_ix}");
                move || selector.clone()
            })
            .w_full()
            .min_w_0()
            .gap_1p5()
            .items_center()
            .px(px(9.))
            .py(px(4.))
            .rounded(px(6.))
            .border_1()
            .border_color(row_border)
            .bg(row_bg)
            .when(
                matches!(step.state, ToolStepState::Finished { .. }),
                |this| this.cursor_pointer().hover(|this| this.bg(row_hover)),
            )
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.toggle_tool_step(turn_ix, step_ix, cx);
            }));

        match &step.state {
            ToolStepState::Running => {
                row = row
                    .child(Spinner::new().xsmall().color(running_color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(step.label.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .child("running…"),
                    );
            }
            ToolStepState::Finished {
                evidence,
                elapsed_ms,
            } => {
                row = row
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .child(chevron),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .font_bold()
                            .line_height(relative(1.))
                            .text_color(success_color)
                            .child("✓"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(step.label.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .child(format!("{elapsed_ms} ms")),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(row_border)
                            .bg(evidence_bg)
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .child(format!("[{}]", evidence.id)),
                    );
            }
            ToolStepState::Failed(_) => unreachable!("failed steps are rendered above"),
        }

        list = list.child(row);

        if expanded && let ToolStepState::Finished { evidence, .. } = &step.state {
            let evidence_selector = format!("copilot-tool-evidence-{turn_ix}-{step_ix}");
            list = list.child(
                v_flex()
                    .id(evidence_selector.clone())
                    .debug_selector(move || evidence_selector.clone())
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_1()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(row_border)
                    .bg(row_bg)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child(evidence.title.clone()),
                            )
                            .when(evidence.truncated, |this| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme.warning)
                                        .child("truncated"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id(format!("copilot-tool-evidence-body-{turn_ix}-{step_ix}"))
                            .w_full()
                            .min_w_0()
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .overflow_x_scroll()
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(evidence.body.clone()),
                    ),
            );
        }
    }

    list.into_any_element()
}
