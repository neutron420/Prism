//! Query history and Saved Query Library dialog plus non-blocking execution recording helper.

use std::path::PathBuf;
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
    ConnectionProfile, Environment, QueryHistoryEntry, QueryHistoryStore, QueryStatus, SavedQuery,
    SavedQueryFilter, ServiceKind, collect_folders, collect_tags, filter_saved_queries,
    now_epoch_ms, parse_tags_input,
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

/// Active tab shown inside [`QueryHistoryDialogView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryTab {
    /// Chronological execution history.
    History,
    /// User-named reusable saved queries with folders and tags.
    Saved,
}

#[derive(Debug, Clone)]
struct FeedbackNotice {
    text: String,
    is_error: bool,
}

struct SavedQueryDraft {
    id: Uuid,
    is_edit: bool,
    service_kind: ServiceKind,
    connection_id: Option<Uuid>,
    name_input: Entity<InputState>,
    folder_input: Entity<InputState>,
    tags_input: Entity<InputState>,
    sql_input: Entity<InputState>,
    error: Option<String>,
}

/// Modal view browsing redacted query history and the Saved Query Library.
pub struct QueryHistoryDialogView {
    store_path: Option<PathBuf>,
    tab: HistoryTab,
    entries: Vec<QueryHistoryEntry>,
    saved: Vec<SavedQuery>,
    filter: String,
    selected_folder: Option<String>,
    selected_tag: Option<String>,
    enabled: bool,
    only_connection: Option<Uuid>,
    search_input: Entity<InputState>,
    draft: Option<SavedQueryDraft>,
    confirm_delete: Option<Uuid>,
    feedback: Option<FeedbackNotice>,
    on_insert: HistoryQueryCallback,
    on_run: HistoryQueryCallback,
    _subscription: Subscription,
}

impl QueryHistoryDialogView {
    /// Loads current history and saved queries from the default store.
    pub fn new(
        only_connection: Option<Uuid>,
        on_insert: HistoryQueryCallback,
        on_run: HistoryQueryCallback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store_path = QueryHistoryStore::open_default()
            .ok()
            .map(|store| store.path().to_path_buf());
        Self::new_with_store(store_path, only_connection, on_insert, on_run, window, cx)
    }

    /// Loads current history and saved queries from an explicit JSON path (used by tests).
    pub fn new_with_store(
        store_path: Option<PathBuf>,
        only_connection: Option<Uuid>,
        on_insert: HistoryQueryCallback,
        on_run: HistoryQueryCallback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (entries, saved, enabled) = store_path
            .as_ref()
            .map(QueryHistoryStore::with_path)
            .map(|store| {
                (
                    store.list().unwrap_or_default(),
                    store.saved_queries().unwrap_or_default(),
                    store.is_enabled().unwrap_or(true),
                )
            })
            .unwrap_or_else(|| (Vec::new(), Vec::new(), true));

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter by SQL, name, folder, or tag…")
        });
        let subscription = cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter = input.read(cx).value().to_string();
                cx.notify();
            }
        });

        Self {
            store_path,
            tab: HistoryTab::History,
            entries,
            saved,
            filter: String::new(),
            selected_folder: None,
            selected_tag: None,
            enabled,
            only_connection,
            search_input,
            draft: None,
            confirm_delete: None,
            feedback: None,
            on_insert,
            on_run,
            _subscription: subscription,
        }
    }

    fn open_store(&self) -> Option<QueryHistoryStore> {
        self.store_path.as_ref().map(QueryHistoryStore::with_path)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(store) = self.open_store() {
            match store.list() {
                Ok(entries) => self.entries = entries,
                Err(err) => {
                    self.feedback = Some(FeedbackNotice {
                        text: format!("Could not reload query history: {err}"),
                        is_error: true,
                    });
                }
            }
            match store.saved_queries() {
                Ok(saved) => self.saved = saved,
                Err(err) => {
                    self.feedback = Some(FeedbackNotice {
                        text: format!("Could not reload saved queries: {err}"),
                        is_error: true,
                    });
                }
            }
            self.enabled = store.is_enabled().unwrap_or(true);
        }
        // Clear stale folder/tag filters if the last matching query was edited or deleted.
        if let Some(folder) = self.selected_folder.as_deref()
            && !collect_folders(&self.saved)
                .iter()
                .any(|item| item.eq_ignore_ascii_case(folder))
        {
            self.selected_folder = None;
        }
        if let Some(tag) = self.selected_tag.as_deref()
            && !collect_tags(&self.saved)
                .iter()
                .any(|item| item.eq_ignore_ascii_case(tag))
        {
            self.selected_tag = None;
        }
        cx.notify();
    }

    fn set_tab(&mut self, tab: HistoryTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.confirm_delete = None;
        self.feedback = None;
        cx.notify();
    }

    fn open_save_from_history(
        &mut self,
        entry: &QueryHistoryEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial_sql = entry.sql.clone();
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Query name"));
        let folder_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional folder (e.g. Finance)"));
        let tags_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional tags (comma-separated)"));
        let sql_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("SQL query");
            input.set_value(initial_sql, window, cx);
            input
        });
        self.draft = Some(SavedQueryDraft {
            id: Uuid::new_v4(),
            is_edit: false,
            service_kind: entry.service_kind,
            connection_id: Some(entry.connection_id),
            name_input,
            folder_input,
            tags_input,
            sql_input,
            error: None,
        });
        self.confirm_delete = None;
        self.feedback = None;
        cx.notify();
    }

    fn open_edit_saved(&mut self, query: &SavedQuery, window: &mut Window, cx: &mut Context<Self>) {
        let name_val = query.name.clone();
        let folder_val = query.folder.clone().unwrap_or_default();
        let tags_val = query.tags.join(", ");
        let sql_val = query.sql.clone();

        let name_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Query name");
            input.set_value(name_val, window, cx);
            input
        });
        let folder_input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder("Optional folder (e.g. Finance)");
            input.set_value(folder_val, window, cx);
            input
        });
        let tags_input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder("Optional tags (comma-separated)");
            input.set_value(tags_val, window, cx);
            input
        });
        let sql_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("SQL query");
            input.set_value(sql_val, window, cx);
            input
        });
        self.draft = Some(SavedQueryDraft {
            id: query.id,
            is_edit: true,
            service_kind: query.service_kind,
            connection_id: query.connection_id,
            name_input,
            folder_input,
            tags_input,
            sql_input,
            error: None,
        });
        self.confirm_delete = None;
        self.feedback = None;
        cx.notify();
    }

    fn commit_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref() else {
            return;
        };
        let Some(store) = self.open_store() else {
            if let Some(draft) = self.draft.as_mut() {
                draft.error = Some("Saved query storage is unavailable.".to_string());
            }
            cx.notify();
            return;
        };

        let name = draft.name_input.read(cx).value().to_string();
        let folder_raw = draft.folder_input.read(cx).value().to_string();
        let tags_raw = draft.tags_input.read(cx).value().to_string();
        let sql = draft.sql_input.read(cx).value().to_string();
        let is_edit = draft.is_edit;

        let query = SavedQuery {
            id: draft.id,
            name,
            sql,
            service_kind: draft.service_kind,
            connection_id: draft.connection_id,
            folder: (!folder_raw.trim().is_empty()).then_some(folder_raw),
            tags: parse_tags_input(&tags_raw),
            updated_at_epoch_ms: now_epoch_ms(),
        };

        match store.save_query(query) {
            Ok(()) => {
                self.draft = None;
                self.tab = HistoryTab::Saved;
                self.feedback = Some(FeedbackNotice {
                    text: if is_edit {
                        "Saved query updated.".to_string()
                    } else {
                        "Saved to Query Library (secrets redacted).".to_string()
                    },
                    is_error: false,
                });
                self.reload(cx);
            }
            Err(err) => {
                if let Some(draft) = self.draft.as_mut() {
                    draft.error = Some(err.to_string());
                }
                cx.notify();
            }
        }
    }

    fn confirm_delete_saved(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(store) = self.open_store() else {
            self.feedback = Some(FeedbackNotice {
                text: "Saved query storage is unavailable.".to_string(),
                is_error: true,
            });
            cx.notify();
            return;
        };
        match store.delete_saved(id) {
            Ok(()) => {
                self.confirm_delete = None;
                self.feedback = Some(FeedbackNotice {
                    text: "Saved query deleted.".to_string(),
                    is_error: false,
                });
                self.reload(cx);
            }
            Err(err) => {
                self.feedback = Some(FeedbackNotice {
                    text: format!("Could not delete saved query: {err}"),
                    is_error: true,
                });
                cx.notify();
            }
        }
    }

    fn render_draft_editor(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(draft) = &self.draft else {
            return div().into_any_element();
        };
        let heading = if draft.is_edit {
            "Edit Saved Query"
        } else {
            "Save to Library"
        };
        let error = draft.error.clone();
        let name_input = draft.name_input.clone();
        let folder_input = draft.folder_input.clone();
        let tags_input = draft.tags_input.clone();
        let sql_input = draft.sql_input.clone();

        v_flex()
            .id("saved-query-draft-form")
            .w_full()
            .gap_2p5()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary.opacity(0.35))
            .child(div().text_sm().font_semibold().child(heading))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Name"),
                    )
                    .child(Input::new(&name_input).w_full()),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Folder (optional)"),
                            )
                            .child(Input::new(&folder_input).w_full()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Tags (comma-separated)"),
                            )
                            .child(Input::new(&tags_input).w_full()),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("SQL (secrets are redacted on save; never executed)"),
                    )
                    .child(Input::new(&sql_input).w_full()),
            )
            .when_some(error, |el, msg| {
                el.child(div().text_xs().text_color(theme.danger).child(msg))
            })
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("saved-draft-cancel")
                            .label("Cancel")
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.draft = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("saved-draft-save")
                            .label("Save Query")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.commit_draft(cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_history_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
            .w_full()
            .gap_2()
            .child(
                Checkbox::new("history-enabled-toggle")
                    .checked(self.enabled)
                    .label("Record executed queries locally (secrets are always redacted)")
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.enabled = *checked;
                        if let Some(store) = this.open_store() {
                            let _ = store.set_enabled(*checked);
                        }
                        cx.notify();
                    })),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_2()
                    .max_h(px(400.))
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
                        let entry_for_save = entry.clone();
                        let on_insert = on_insert.clone();
                        let on_run = on_run.clone();
                        let entry_id = entry.id;
                        let is_pinned = entry.pinned;
                        let preview = sql_preview(&entry.sql);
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
                                        Button::new(("hist-save", index))
                                            .label("Save to Library…")
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_save_from_history(
                                                    &entry_for_save,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(("hist-pin", index))
                                            .label(if is_pinned { "Unpin" } else { "Pin" })
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(store) = this.open_store() {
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
                                                if let Some(store) = this.open_store() {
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
            .into_any_element()
    }

    fn render_saved_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let folders = collect_folders(&self.saved);
        let tags = collect_tags(&self.saved);
        let filter = SavedQueryFilter {
            folder: self.selected_folder.clone(),
            tag: self.selected_tag.clone(),
            text: self.filter.clone(),
        };
        let filtered: Vec<SavedQuery> = filter_saved_queries(&self.saved, &filter)
            .into_iter()
            .cloned()
            .collect();
        let on_insert = self.on_insert.clone();
        let confirm_delete = self.confirm_delete;

        v_flex()
            .w_full()
            .gap_2()
            .when(!folders.is_empty(), |col| {
                let all_active = self.selected_folder.is_none();
                col.child(
                    h_flex()
                        .w_full()
                        .gap_1p5()
                        .flex_wrap()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Folders:"),
                        )
                        .child({
                            let btn = Button::new("saved-folder-all").label("All").xsmall();
                            let btn = if all_active {
                                btn.primary()
                            } else {
                                btn.outline()
                            };
                            btn.on_click(cx.listener(|this, _, _, cx| {
                                this.selected_folder = None;
                                cx.notify();
                            }))
                        })
                        .children(folders.into_iter().enumerate().map(|(ix, folder)| {
                            let is_active = self
                                .selected_folder
                                .as_deref()
                                .is_some_and(|sel| sel.eq_ignore_ascii_case(&folder));
                            let target = folder.clone();
                            let btn = Button::new(("saved-folder-chip", ix))
                                .label(folder)
                                .xsmall();
                            let btn = if is_active {
                                btn.primary()
                            } else {
                                btn.outline()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_folder = if is_active {
                                    None
                                } else {
                                    Some(target.clone())
                                };
                                cx.notify();
                            }))
                        })),
                )
            })
            .when(!tags.is_empty(), |col| {
                let all_active = self.selected_tag.is_none();
                col.child(
                    h_flex()
                        .w_full()
                        .gap_1p5()
                        .flex_wrap()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Tags:"),
                        )
                        .child({
                            let btn = Button::new("saved-tag-all").label("All tags").xsmall();
                            let btn = if all_active {
                                btn.primary()
                            } else {
                                btn.outline()
                            };
                            btn.on_click(cx.listener(|this, _, _, cx| {
                                this.selected_tag = None;
                                cx.notify();
                            }))
                        })
                        .children(tags.into_iter().enumerate().map(|(ix, tag)| {
                            let is_active = self
                                .selected_tag
                                .as_deref()
                                .is_some_and(|sel| sel.eq_ignore_ascii_case(&tag));
                            let target = tag.clone();
                            let btn = Button::new(("saved-tag-chip", ix))
                                .label(format!("#{tag}"))
                                .xsmall();
                            let btn = if is_active {
                                btn.primary()
                            } else {
                                btn.outline()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_tag = if is_active {
                                    None
                                } else {
                                    Some(target.clone())
                                };
                                cx.notify();
                            }))
                        })),
                )
            })
            .child(
                v_flex()
                    .id("saved-queries-scroll-list")
                    .debug_selector(|| "saved-queries-scroll-list".to_string())
                    .w_full()
                    .gap_2()
                    .max_h(px(380.))
                    .overflow_y_scroll()
                    .when(filtered.is_empty(), |this| {
                        this.child(
                            div()
                                .p_6()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(if self.saved.is_empty() {
                                    "No saved queries yet. Use \"Save to Library…\" from History."
                                } else {
                                    "No saved queries match the current filters."
                                }),
                        )
                    })
                    .children(filtered.into_iter().enumerate().map(|(index, query)| {
                        let query_id = query.id;
                        let sql_open = query.sql.clone();
                        let query_for_edit = query.clone();
                        let on_insert = on_insert.clone();
                        let preview = sql_preview(&query.sql);
                        let is_confirming = confirm_delete == Some(query_id);

                        v_flex()
                            .id(("saved-item", index))
                            .debug_selector(move || format!("saved-item-{index}"))
                            .w_full()
                            .flex_shrink_0()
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
                                    .child(service_brand_icon(query.service_kind, px(14.)))
                                    .child(div().text_xs().font_semibold().child(query.name))
                                    .when_some(query.folder, |row, folder| {
                                        row.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(px(4.))
                                                .border_1()
                                                .border_color(theme.border)
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(folder),
                                        )
                                    })
                                    .child(div().flex_1())
                                    .child(
                                        Button::new(("saved-open", index))
                                            .label("Open")
                                            .xsmall()
                                            .primary()
                                            .on_click(move |_, window, cx| {
                                                window.close_dialog(cx);
                                                // Opens SQL in the console without executing it.
                                                on_insert(sql_open.clone(), window, cx);
                                            }),
                                    )
                                    .child(
                                        Button::new(("saved-edit", index))
                                            .label("Edit")
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_edit_saved(&query_for_edit, window, cx);
                                            })),
                                    )
                                    .when(!is_confirming, |row| {
                                        row.child(
                                            Button::new(("saved-del", index))
                                                .label("Delete")
                                                .xsmall()
                                                .outline()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.confirm_delete = Some(query_id);
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .when(is_confirming, |row| {
                                        row.child(
                                            Button::new(("saved-del-cancel", index))
                                                .label("Cancel")
                                                .xsmall()
                                                .outline()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.confirm_delete = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new(("saved-del-confirm", index))
                                                .label("Confirm Delete")
                                                .xsmall()
                                                .danger()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.confirm_delete_saved(query_id, cx);
                                                })),
                                        )
                                    }),
                            )
                            .when(!query.tags.is_empty(), |col| {
                                col.child(h_flex().gap_1p5().flex_wrap().children(
                                    query.tags.into_iter().map(|tag| {
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("#{tag}"))
                                    }),
                                ))
                            })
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
            .into_any_element()
    }
}

fn sql_preview(sql: &str) -> String {
    sql.lines()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(140)
        .collect()
}

impl Render for QueryHistoryDialogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let history_count = self.entries.len();
        let saved_count = self.saved.len();
        let active_tab = self.tab;
        let feedback = self.feedback.clone();
        let editing = self.draft.is_some();

        let body = if editing {
            self.render_draft_editor(cx)
        } else {
            match active_tab {
                HistoryTab::History => self.render_history_list(cx),
                HistoryTab::Saved => self.render_saved_list(cx),
            }
        };
        let theme = cx.theme();

        v_flex()
            .id("query-history-dialog")
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child({
                        let btn = Button::new("history-tab-btn")
                            .label(format!("History ({history_count})"))
                            .small();
                        let btn = if active_tab == HistoryTab::History {
                            btn.primary()
                        } else {
                            btn.outline()
                        };
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.set_tab(HistoryTab::History, cx);
                        }))
                    })
                    .child({
                        let btn = Button::new("saved-tab-btn")
                            .label(format!("Saved Queries ({saved_count})"))
                            .small();
                        let btn = if active_tab == HistoryTab::Saved {
                            btn.primary()
                        } else {
                            btn.outline()
                        };
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.set_tab(HistoryTab::Saved, cx);
                        }))
                    })
                    .child(div().flex_1())
                    .when(active_tab == HistoryTab::History && !editing, |row| {
                        row.child(
                            Button::new("history-clear-unpinned")
                                .label("Clear")
                                .small()
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(store) = this.open_store() {
                                        let _ = store.clear_unpinned();
                                    }
                                    this.reload(cx);
                                })),
                        )
                    }),
            )
            .when(!editing, |col| {
                col.child(Input::new(&self.search_input).w_full())
            })
            .when_some(feedback, |col, notice| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(if notice.is_error {
                            theme.danger
                        } else {
                            theme.muted_foreground
                        })
                        .child(notice.text),
                )
            })
            .child(body)
    }
}

/// Opens the Query History and Saved Query Library modal dialog.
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
            .title("Query History & Saved Queries")
            .w(px(760.))
            .footer(div())
            .child(view.clone())
    });
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use prism_core::{
        Environment, QueryHistoryEntry, QueryHistoryStore, QueryStatus, ServiceKind, now_epoch_ms,
    };
    use uuid::Uuid;

    use super::{HistoryTab, QueryHistoryDialogView};

    #[gpui_kit::test]
    fn save_from_history_filter_edit_open_and_delete_saved_query(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("query_history.json");
        let store = QueryHistoryStore::with_path(path.clone());
        let hist_entry = QueryHistoryEntry {
            id: Uuid::new_v4(),
            connection_id: Uuid::new_v4(),
            connection_name: "dev".to_string(),
            service_kind: ServiceKind::Postgres,
            environment: Environment::Dev,
            database: Some("app".to_string()),
            sql: "SELECT * FROM invoices WHERE token='secret-123'".to_string(),
            ran_at_epoch_ms: now_epoch_ms(),
            duration_ms: 9,
            row_count: Some(3),
            status: QueryStatus::Success,
            pinned: false,
        };
        store.record(hist_entry.clone()).expect("record history");
        let loaded_entry = store.list().expect("list")[0].clone();

        let inserted = Rc::new(RefCell::new(Vec::<String>::new()));
        let executed = Rc::new(RefCell::new(Vec::<String>::new()));
        let inserted_cb = inserted.clone();
        let executed_cb = executed.clone();
        let store_path_for_view = path.clone();

        let captured: Rc<RefCell<Option<Entity<QueryHistoryDialogView>>>> = Rc::default();
        let capture = captured.clone();
        let (_, vcx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                QueryHistoryDialogView::new_with_store(
                    Some(store_path_for_view),
                    None,
                    Rc::new(move |sql, _, _| inserted_cb.borrow_mut().push(sql)),
                    Rc::new(move |sql, _, _| executed_cb.borrow_mut().push(sql)),
                    window,
                    cx,
                )
            });
            capture.borrow_mut().replace(view.clone());
            gpui_kit::component::Root::new(view, window, cx)
        });
        let view = captured.borrow_mut().take().expect("dialog view");

        // Save from history without executing SQL.
        vcx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.open_save_from_history(&loaded_entry, window, cx);
                let draft = this.draft.as_ref().expect("draft opened");
                draft
                    .name_input
                    .update(cx, |input, cx| input.set_value("Invoices", window, cx));
                draft
                    .folder_input
                    .update(cx, |input, cx| input.set_value("  Finance  ", window, cx));
                draft
                    .tags_input
                    .update(cx, |input, cx| input.set_value("#Ops, ops", window, cx));
                this.commit_draft(cx);
            });
        });
        assert!(
            executed.borrow().is_empty(),
            "saving must never execute SQL"
        );
        assert_eq!(view.read_with(vcx, |this, _| this.tab), HistoryTab::Saved);
        assert_eq!(view.read_with(vcx, |this, _| this.saved.len()), 1);
        let saved = view.read_with(vcx, |this, _| this.saved[0].clone());
        assert_eq!(saved.name, "Invoices");
        assert_eq!(saved.folder.as_deref(), Some("Finance"));
        assert_eq!(saved.tags, vec!["Ops".to_string()]);
        assert!(!saved.sql.contains("secret-123"));

        // Edit preserves the ID and updates metadata.
        vcx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.open_edit_saved(&saved, window, cx);
                let draft = this.draft.as_ref().expect("edit draft opened");
                draft.name_input.update(cx, |input, cx| {
                    input.set_value("Monthly Invoices", window, cx)
                });
                draft.sql_input.update(cx, |input, cx| {
                    input.set_value("SELECT id FROM invoices", window, cx)
                });
                this.commit_draft(cx);
            });
        });
        let updated = view.read_with(vcx, |this, _| this.saved[0].clone());
        assert_eq!(updated.id, saved.id);
        assert_eq!(updated.name, "Monthly Invoices");
        assert_eq!(updated.sql, "SELECT id FROM invoices");

        // Folder and tag filters toggle cleanly.
        vcx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.selected_folder = Some("Finance".to_string());
                this.selected_tag = Some("Ops".to_string());
                cx.notify();
            });
        });
        assert_eq!(
            prism_core::filter_saved_queries(
                &view.read_with(vcx, |this, _| this.saved.clone()),
                &prism_core::SavedQueryFilter {
                    folder: view.read_with(vcx, |this, _| this.selected_folder.clone()),
                    tag: view.read_with(vcx, |this, _| this.selected_tag.clone()),
                    text: String::new(),
                },
            )
            .len(),
            1
        );

        // Opening invokes on_insert only (never on_run).
        vcx.update(|window, cx| {
            let cb = view.read(cx).on_insert.clone();
            cb(updated.sql.clone(), window, cx);
        });
        assert_eq!(
            *inserted.borrow(),
            vec!["SELECT id FROM invoices".to_string()]
        );
        assert!(executed.borrow().is_empty());

        // Delete removes the entry and clears stale folder/tag filters.
        vcx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.confirm_delete_saved(updated.id, cx);
            });
        });
        assert!(view.read_with(vcx, |this, _| this.saved.is_empty()));
        assert_eq!(
            view.read_with(vcx, |this, _| (
                this.selected_folder.clone(),
                this.selected_tag.clone()
            )),
            (None, None)
        );
        assert!(store.saved_queries().unwrap().is_empty());
    }

    #[gpui_kit::test]
    fn saved_queries_list_scrolls_vertically_without_shrinking_rows(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("query_history.json");
        let store = QueryHistoryStore::with_path(path.clone());
        for i in 0..20 {
            store
                .save_query(prism_core::SavedQuery {
                    id: Uuid::new_v4(),
                    name: format!("Query {i}"),
                    sql: format!("SELECT {i}"),
                    service_kind: ServiceKind::Postgres,
                    connection_id: None,
                    folder: Some("Library".to_string()),
                    tags: vec!["tag".to_string()],
                    updated_at_epoch_ms: now_epoch_ms() + i,
                })
                .expect("save query");
        }

        let captured: Rc<RefCell<Option<Entity<QueryHistoryDialogView>>>> = Rc::default();
        let capture = captured.clone();
        let (_, vcx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                QueryHistoryDialogView::new_with_store(
                    Some(path),
                    None,
                    Rc::new(|_, _, _| {}),
                    Rc::new(|_, _, _| {}),
                    window,
                    cx,
                )
            });
            capture.borrow_mut().replace(view.clone());
            gpui_kit::component::Root::new(view, window, cx)
        });
        let view = captured.borrow_mut().take().expect("dialog view");
        vcx.update(|_, cx| {
            view.update(cx, |this, cx| this.set_tab(HistoryTab::Saved, cx));
        });
        vcx.run_until_parked();
        vcx.update(|window, _| {
            window.refresh();
        });
        vcx.run_until_parked();

        let list = vcx
            .debug_bounds("saved-queries-scroll-list")
            .expect("saved-queries-scroll-list bounds present");
        let last = vcx
            .debug_bounds("saved-item-19")
            .expect("saved-item-19 bounds present");
        assert!(
            f32::from(list.size.height) <= 380.5,
            "list must keep its 380px max height, got {}",
            f32::from(list.size.height)
        );
        assert!(
            f32::from(last.bottom()) > f32::from(list.bottom()),
            "20th row must lay out past the 380px viewport so vertical scroll exposes it"
        );
    }
}
