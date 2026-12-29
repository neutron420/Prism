//! Query history and saved queries dialog plus non-blocking execution recording helper.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use prism_core::{
    ConnectionProfile, Environment, QueryHistoryEntry, QueryHistoryStore, QueryStatus, now_epoch_ms,
};
use uuid::Uuid;

use crate::icons::service_brand_icon;

/// Records one SQL execution asynchronously (secrets are redacted by [`QueryHistoryStore`]).
pub fn record_query_execution(
    profile: &ConnectionProfile,
    database: Option<String>,
    sql: String,
    duration_ms: u64,
    row_count: Option<u64>,
    status: QueryStatus,
    cx: &App,
) {
    let entry = QueryHistoryEntry {
        id: Uuid::new_v4(),
        connection_id: profile.id,
        connection_name: profile.name.clone(),
        service_kind: profile.kind,
        environment: profile.environment,
        database,
        sql,
        ran_at_epoch_ms: now_epoch_ms(),
        duration_ms,
        row_count,
        status,
        pinned: false,
    };
    crate::runtime::spawn_io(cx, async move {
        if let Ok(store) = QueryHistoryStore::open_default() {
            let _ = store.record(entry);
        }
        Ok(())
    })
    .detach();
}

/// Callback invoked when the user inserts or re-runs a query from history.
pub type HistoryQueryCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Modal view browsing redacted query history with search, pin, delete, clear, and opt-out.
pub struct QueryHistoryDialogView {
    entries: Vec<QueryHistoryEntry>,
    filter: String,
    enabled: bool,
    only_connection: Option<Uuid>,
    search_input: Entity<InputState>,
    on_insert: HistoryQueryCallback,
    on_run: HistoryQueryCallback,
    _subscription: Subscription,
}

impl QueryHistoryDialogView {
    /// Loads current history from disk and constructs the view.
    pub fn new(
        only_connection: Option<Uuid>,
        on_insert: HistoryQueryCallback,
        on_run: HistoryQueryCallback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (entries, enabled) = QueryHistoryStore::open_default()
            .ok()
            .map(|store| {
                (
                    store.list().unwrap_or_default(),
                    store.is_enabled().unwrap_or(true),
                )
            })
            .unwrap_or_else(|| (Vec::new(), true));

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by SQL or connection…"));
        let subscription = cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter = input.read(cx).value().to_string();
                cx.notify();
            }
        });

        Self {
            entries,
            filter: String::new(),
            enabled,
            only_connection,
            search_input,
            on_insert,
            on_run,
            _subscription: subscription,
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Ok(store) = QueryHistoryStore::open_default() {
            self.entries = store.list().unwrap_or_default();
            self.enabled = store.is_enabled().unwrap_or(true);
        }
        cx.notify();
    }
}

impl Render for QueryHistoryDialogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let needle = self.filter.trim().to_ascii_lowercase();
        let filtered: Vec<QueryHistoryEntry> = self
            .entries
            .iter()
            .filter(|entry| {
                if let Some(conn_id) = self.only_connection
                    && entry.connection_id != conn_id
                {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                entry.sql.to_ascii_lowercase().contains(&needle)
                    || entry.connection_name.to_ascii_lowercase().contains(&needle)
            })
            .take(50)
            .cloned()
            .collect();

        let on_insert = self.on_insert.clone();
        let on_run = self.on_run.clone();

        v_flex()
            .id("query-history-dialog")
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.search_input).w_full()),
                    )
                    .child(
                        Button::new("history-clear-unpinned")
                            .label("Clear")
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Ok(store) = QueryHistoryStore::open_default() {
                                    let _ = store.clear_unpinned();
                                }
                                this.reload(cx);
                            })),
                    ),
            )
            .child(
                Checkbox::new("history-enabled-toggle")
                    .checked(self.enabled)
                    .label("Record executed queries locally (secrets are always redacted)")
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.enabled = *checked;
                        if let Ok(store) = QueryHistoryStore::open_default() {
                            let _ = store.set_enabled(*checked);
                        }
                        cx.notify();
                    })),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_2()
                    .max_h(px(420.))
                    .overflow_hidden()
                    .when(filtered.is_empty(), |this| {
                        this.child(
                            div()
                                .p_6()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("No matching query history yet."),
                        )
                    })
                    .children(filtered.into_iter().enumerate().map(|(index, entry)| {
                        let sql_insert = entry.sql.clone();
                        let sql_run = entry.sql.clone();
                        let on_insert = on_insert.clone();
                        let on_run = on_run.clone();
                        let entry_id = entry.id;
                        let is_pinned = entry.pinned;
                        let preview: String = entry
                            .sql
                            .lines()
                            .take(2)
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(140)
                            .collect();
                        let status_label = match &entry.status {
                            QueryStatus::Success => format!(
                                "{} ms{}",
                                entry.duration_ms,
                                entry
                                    .row_count
                                    .map(|rows| format!(" · {rows} rows"))
                                    .unwrap_or_default()
                            ),
                            QueryStatus::Error(_) => "Error".to_string(),
                            QueryStatus::Cancelled => "Cancelled".to_string(),
                        };

                        v_flex()
                            .id(("history-item", index))
                            .w_full()
                            .p_2p5()
                            .gap_1p5()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary.opacity(0.35))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .items_center()
                                    .child(service_brand_icon(entry.service_kind, px(14.)))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .child(entry.connection_name),
                                    )
                                    .when(entry.environment == Environment::Prod, |row| {
                                        row.child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(theme.danger)
                                                .child("PROD"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(status_label),
                                    )
                                    .child(
                                        Button::new(("hist-pin", index))
                                            .label(if is_pinned { "Unpin" } else { "Pin" })
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Ok(store) = QueryHistoryStore::open_default()
                                                {
                                                    let _ = store.toggle_pin(entry_id);
                                                }
                                                this.reload(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("hist-insert", index))
                                            .label("Insert")
                                            .xsmall()
                                            .outline()
                                            .on_click(move |_, window, cx| {
                                                window.close_dialog(cx);
                                                on_insert(sql_insert.clone(), window, cx);
                                            }),
                                    )
                                    .child(
                                        Button::new(("hist-run", index))
                                            .label("Run")
                                            .xsmall()
                                            .primary()
                                            .on_click(move |_, window, cx| {
                                                window.close_dialog(cx);
                                                on_run(sql_run.clone(), window, cx);
                                            }),
                                    )
                                    .child(
                                        Button::new(("hist-del", index))
                                            .label("Delete")
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Ok(store) = QueryHistoryStore::open_default()
                                                {
                                                    let _ = store.delete(entry_id);
                                                }
                                                this.reload(cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_xs()
                                    .text_color(theme.foreground)
                                    .truncate()
                                    .child(preview),
                            )
                    })),
            )
    }
}

/// Opens the Query History modal dialog.
pub fn open_query_history_dialog(
    only_connection: Option<Uuid>,
    on_insert: impl Fn(String, &mut Window, &mut App) + 'static,
    on_run: impl Fn(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_insert: HistoryQueryCallback = Rc::new(on_insert);
    let on_run: HistoryQueryCallback = Rc::new(on_run);
    let view =
        cx.new(|cx| QueryHistoryDialogView::new(only_connection, on_insert, on_run, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Query History")
            .w(px(720.))
            .footer(div())
            .child(view.clone())
    });
}
