//! Global `Ctrl+K` / `Ctrl+Shift+P` command palette and headless fuzzy matcher.

use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use prism_core::{Environment, ServiceKind};
use uuid::Uuid;

use crate::icons::{Lucide, service_brand_icon};

/// Logical group shown next to each palette result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteCategory {
    /// Action command (new connection, toggle sidebar, etc.).
    Action,
    /// Saved connection profile.
    Connection,
    /// Named reusable query saved in the Saved Query Library.
    SavedQuery,
    /// Recent SQL query from history.
    Query,
    /// Built-in or user theme.
    Theme,
}

impl PaletteCategory {
    /// Short label displayed on the right side of a row.
    pub fn label(self) -> &'static str {
        match self {
            Self::Action => "Action",
            Self::Connection => "Connection",
            Self::SavedQuery => "Saved Query",
            Self::Query => "Query",
            Self::Theme => "Theme",
        }
    }
}

/// Action executed when the user picks a command palette item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PalettePayload {
    /// Invoke a named built-in workspace action.
    Action(&'static str),
    /// Open or focus a connection profile by id.
    Connection(Uuid),
    /// Open a SQL query string inside a console (using `connection_id` if present).
    Query {
        /// Optional profile that originally ran the query.
        connection_id: Option<Uuid>,
        /// SQL text (already redacted in history).
        sql: String,
    },
    /// Switch to the named theme.
    Theme(String),
}

/// One searchable command palette entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    /// Primary display label.
    pub title: String,
    /// Secondary subtitle (host, SQL preview, shortcut, etc.).
    pub subtitle: String,
    /// Extra hidden search terms (e.g. full SQL body, folder, tags) not repeated in the title.
    pub search_keywords: String,
    /// Group badge shown in the row.
    pub category: PaletteCategory,
    /// Optional service icon for connection / query rows.
    pub service_kind: Option<ServiceKind>,
    /// Optional environment pill for connection / query rows.
    pub environment: Option<Environment>,
    /// Payload dispatched on Enter / click.
    pub payload: PalettePayload,
}

/// Scores how well `query` matches `candidate` using case-insensitive fuzzy subsequence matching.
///
/// Prefers prefix matches, word-boundary hits, and contiguous characters; returns `None` when any
/// non-whitespace query character is missing.
pub fn score_match(query: &str, candidate: &str) -> Option<i32> {
    let q: Vec<char> = query
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    if q.is_empty() {
        return Some(0);
    }

    let c_lower: Vec<char> = candidate.to_ascii_lowercase().chars().collect();
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;

    for (ci, &ch) in c_lower.iter().enumerate() {
        if qi < q.len() && ch == q[qi] {
            if ci == 0 {
                score += 20;
            } else if prev_match == Some(ci - 1) {
                score += 12;
            } else if matches!(c_lower[ci - 1], ' ' | '_' | '-' | '.' | ':' | '/') {
                score += 10;
            } else {
                score += 4;
            }
            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q.len() {
        // Favor shorter, tighter labels on ties.
        Some(score - (c_lower.len() as i32 / 4))
    } else {
        None
    }
}

/// Pure, headless ranker for command palette entries.
#[derive(Debug, Clone)]
pub struct PaletteMatcher {
    items: Vec<PaletteItem>,
}

impl PaletteMatcher {
    /// Builds a matcher over `items`.
    pub fn new(items: Vec<PaletteItem>) -> Self {
        Self { items }
    }

    /// Returns ranked matching indices (highest score first, stable order on ties).
    pub fn filter(&self, query: &str) -> Vec<usize> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return (0..self.items.len()).collect();
        }
        let mut scored: Vec<(i32, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                let haystack = format!(
                    "{} {} {} {}",
                    item.title,
                    item.subtitle,
                    item.search_keywords,
                    item.category.label()
                );
                let title_score = score_match(trimmed, &item.title).map(|s| s + 25);
                let full_score = score_match(trimmed, &haystack);
                title_score.or(full_score).map(|score| (score, idx))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, idx)| idx).collect()
    }

    /// Returns an item by original index.
    pub fn get(&self, index: usize) -> Option<&PaletteItem> {
        self.items.get(index)
    }
}

/// Callback invoked when the user selects a palette item.
pub type PaletteSelectCallback = Rc<dyn Fn(PalettePayload, &mut Window, &mut App)>;

/// Modal view backing the global command palette (`Ctrl+K` / `Ctrl+Shift+P`).
pub struct CommandPaletteView {
    matcher: PaletteMatcher,
    filtered: Vec<usize>,
    selected: usize,
    query_input: Entity<InputState>,
    on_select: PaletteSelectCallback,
    focus_handle: FocusHandle,
    _subscription: Subscription,
}

impl CommandPaletteView {
    /// Creates a new command palette view over `items`.
    pub fn new(
        items: Vec<PaletteItem>,
        on_select: PaletteSelectCallback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let matcher = PaletteMatcher::new(items);
        let filtered = matcher.filter("");
        let query_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Jump to connection, query, action, or theme…")
        });
        query_input.read(cx).focus_handle(cx).focus(window, cx);
        let subscription = cx.subscribe(&query_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                this.filtered = this.matcher.filter(&text);
                this.selected = 0;
                cx.notify();
            }
        });
        Self {
            matcher,
            filtered,
            selected: 0,
            query_input,
            on_select,
            focus_handle: cx.focus_handle(),
            _subscription: subscription,
        }
    }

    fn activate_selected(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(&idx) = self.filtered.get(self.selected)
            && let Some(item) = self.matcher.get(idx)
        {
            let payload = item.payload.clone();
            window.close_dialog(cx);
            (self.on_select)(payload, window, cx);
        }
    }
}

impl Focusable for CommandPaletteView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CommandPaletteView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let on_select = self.on_select.clone();
        let visible_rows: Vec<(usize, usize, PaletteItem)> = self
            .filtered
            .iter()
            .enumerate()
            .take(12)
            .filter_map(|(pos, &idx)| self.matcher.get(idx).cloned().map(|item| (pos, idx, item)))
            .collect();

        v_flex()
            .id("command-palette")
            .track_focus(&self.focus_handle)
            .w_full()
            .gap_2()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "down" => {
                        if !this.filtered.is_empty() {
                            this.selected = (this.selected + 1) % this.filtered.len();
                            cx.notify();
                        }
                    }
                    "up" => {
                        if !this.filtered.is_empty() {
                            this.selected = this
                                .selected
                                .checked_sub(1)
                                .unwrap_or(this.filtered.len() - 1);
                            cx.notify();
                        }
                    }
                    "enter" => this.activate_selected(window, cx),
                    "escape" => window.close_dialog(cx),
                    _ => {}
                }
            }))
            .child(Input::new(&self.query_input).w_full())
            .child(
                v_flex()
                    .w_full()
                    .gap_0p5()
                    .max_h(px(360.))
                    .overflow_hidden()
                    .when(visible_rows.is_empty(), |this| {
                        this.child(
                            div()
                                .p_4()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("No matching connections, actions, queries, or themes."),
                        )
                    })
                    .children(visible_rows.into_iter().map(|(pos, _idx, item)| {
                        let is_selected = pos == self.selected;
                        let payload = item.payload.clone();
                        let on_select = on_select.clone();
                        h_flex()
                            .id(("palette-row", pos))
                            .w_full()
                            .px_3()
                            .py_2()
                            .gap_2p5()
                            .items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(is_selected, |el| el.bg(theme.accent))
                            .hover(|el| el.bg(theme.secondary))
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                on_select(payload.clone(), window, cx);
                            })
                            .child(match item.service_kind {
                                Some(kind) => service_brand_icon(kind, px(16.)).into_any_element(),
                                None => gpui_kit::component::Icon::new(match item.category {
                                    PaletteCategory::Action => Lucide::Terminal,
                                    PaletteCategory::Connection => Lucide::Database,
                                    PaletteCategory::SavedQuery => Lucide::FileCode,
                                    PaletteCategory::Query => Lucide::Clock,
                                    PaletteCategory::Theme => Lucide::Contrast,
                                })
                                .size(px(15.))
                                .text_color(theme.muted_foreground)
                                .into_any_element(),
                            })
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div().text_sm().font_medium().truncate().child(item.title),
                                    )
                                    .when(!item.subtitle.is_empty(), |col| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(item.subtitle),
                                        )
                                    }),
                            )
                            .when_some(item.environment, |row, env| {
                                row.child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.))
                                        .text_xs()
                                        .text_color(if env == Environment::Prod {
                                            theme.danger
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .child(env.label()),
                                )
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(item.category.label()),
                            )
                    })),
            )
            .child(
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("↑/↓ to navigate · Enter to run · Esc to close"),
            )
    }
}

/// Opens the global command palette dialog.
pub fn open_command_palette(
    items: Vec<PaletteItem>,
    on_select: impl Fn(PalettePayload, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let cb: PaletteSelectCallback = Rc::new(on_select);
    let view = cx.new(|cx| CommandPaletteView::new(items, cb, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Command Palette")
            .w(px(620.))
            .footer(div())
            .child(view.clone())
    });
}

#[cfg(test)]
mod tests {
    use prism_core::{Environment, ServiceKind};
    use uuid::Uuid;

    use super::{PaletteCategory, PaletteItem, PaletteMatcher, PalettePayload};

    fn sample_items() -> Vec<PaletteItem> {
        vec![
            PaletteItem {
                title: "New Connection".to_string(),
                subtitle: "Ctrl+N".to_string(),
                search_keywords: String::new(),
                category: PaletteCategory::Action,
                service_kind: None,
                environment: None,
                payload: PalettePayload::Action("new_connection"),
            },
            PaletteItem {
                title: "billing-prod".to_string(),
                subtitle: "PostgreSQL · db.prod.internal".to_string(),
                search_keywords: String::new(),
                category: PaletteCategory::Connection,
                service_kind: Some(ServiceKind::Postgres),
                environment: Some(Environment::Prod),
                payload: PalettePayload::Connection(Uuid::nil()),
            },
            PaletteItem {
                title: "Tokyo Night".to_string(),
                subtitle: "Built-in theme".to_string(),
                search_keywords: String::new(),
                category: PaletteCategory::Theme,
                service_kind: None,
                environment: None,
                payload: PalettePayload::Theme("Tokyo Night".to_string()),
            },
            PaletteItem {
                title: "Active Invoices".to_string(),
                subtitle: "Finance · #billing #monthly · SELECT id FROM invoices".to_string(),
                search_keywords:
                    "Finance billing monthly SELECT id FROM invoices WHERE status = 'open'"
                        .to_string(),
                category: PaletteCategory::SavedQuery,
                service_kind: Some(ServiceKind::Postgres),
                environment: Some(Environment::Prod),
                payload: PalettePayload::Query {
                    connection_id: Some(Uuid::nil()),
                    sql: "SELECT id FROM invoices WHERE status = 'open'".to_string(),
                },
            },
        ]
    }

    #[test]
    fn fuzzy_matcher_ranks_prefix_and_word_matches() {
        let matcher = PaletteMatcher::new(sample_items());
        assert_eq!(matcher.filter("").len(), 4);

        let billing = matcher.filter("bprod");
        assert_eq!(billing.first().copied(), Some(1));

        let theme = matcher.filter("tokyo");
        assert_eq!(theme.first().copied(), Some(2));

        assert!(matcher.filter("zzzz-nope").is_empty());
    }

    #[test]
    fn fuzzy_matcher_finds_saved_queries_by_name_folder_tag_and_sql() {
        let matcher = PaletteMatcher::new(sample_items());
        assert_eq!(matcher.filter("active invoices").first().copied(), Some(3));
        assert_eq!(matcher.filter("finance").first().copied(), Some(3));
        assert_eq!(matcher.filter("monthly").first().copied(), Some(3));
        assert_eq!(matcher.filter("status = 'open'").first().copied(), Some(3));
        assert_eq!(
            matcher.get(3).map(|item| item.category.label()),
            Some("Saved Query")
        );
    }
}
