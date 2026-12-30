//! Review-only CSV import preview and dialect-aware `CREATE TABLE` DDL dialog.
//!
//! Files are parsed off the UI thread with bounded size, row, and column limits via
//! [`prism_core::preview_csv_file`]. Opening the generated DDL in a SQL console only inserts
//! text into the editor and never executes SQL automatically.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::{DialogFooter, DialogId};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use prism_core::{CsvImportPreview, Dialect, build_create_table_ddl, preview_csv_file};

use crate::dialogs::highlight_language;
use crate::icons::Lucide;
use crate::runtime;
use crate::syntax::highlight_text;

const DIALECT_OPTIONS: [(Dialect, &str); 4] = [
    (Dialect::Postgres, "PostgreSQL"),
    (Dialect::MySql, "MySQL"),
    (Dialect::Sqlite, "SQLite"),
    (Dialect::TSql, "SQL Server"),
];

const DELIMITER_OPTIONS: [(Option<u8>, &str, &str); 4] = [
    (None, "auto", "Auto"),
    (Some(b','), "comma", ","),
    (Some(b';'), "semi", ";"),
    (Some(b'\t'), "tab", "Tab"),
];

const MAX_DISPLAY_SAMPLE_ROWS: usize = 50;

/// Callback invoked when the user sends review-only DDL text to a SQL console without executing it.
pub type OpenSqlCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;

fn delimiter_label(delimiter: u8) -> &'static str {
    match delimiter {
        b';' => ";",
        b'\t' => "Tab",
        _ => ",",
    }
}

fn dialect_id_suffix(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Postgres => "postgres",
        Dialect::MySql => "mysql",
        Dialect::Sqlite => "sqlite",
        Dialect::TSql => "tsql",
    }
}

/// Modal view for previewing a local CSV file and generating review-only `CREATE TABLE` DDL.
pub struct CsvImportDialogView {
    selected_path: Option<PathBuf>,
    table_input: Entity<InputState>,
    dialect: Dialect,
    delimiter: Option<u8>,
    loading: bool,
    error: Option<String>,
    notice: Option<String>,
    preview: Option<CsvImportPreview>,
    on_open_sql: OpenSqlCallback,
    dialog_id: Option<DialogId>,
    generation: u64,
    _subscription: Subscription,
}

impl CsvImportDialogView {
    /// Creates a new CSV import preview dialog defaulting to `initial_dialect`.
    pub fn new(
        initial_dialect: Dialect,
        on_open_sql: OpenSqlCallback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("imported_csv")
                .default_value("imported_csv")
        });
        let subscription = cx.subscribe(&table_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_ddl_in_place(cx);
            }
        });
        Self {
            selected_path: None,
            table_input,
            dialect: initial_dialect,
            delimiter: None,
            loading: false,
            error: None,
            notice: None,
            preview: None,
            on_open_sql,
            dialog_id: None,
            generation: 0,
            _subscription: subscription,
        }
    }

    /// Installs a precomputed preview immediately (used by tests and callers with sample data).
    pub fn set_preview(&mut self, preview: CsvImportPreview, cx: &mut Context<Self>) {
        self.preview = Some(preview);
        self.loading = false;
        self.error = None;
        self.notice = None;
        self.refresh_ddl_in_place(cx);
    }

    /// Currently generated review-only DDL, if a CSV preview is loaded.
    pub fn current_ddl(&self) -> Option<&str> {
        self.preview
            .as_ref()
            .map(|preview| preview.create_table_ddl.as_str())
    }

    fn current_table_name(&self, cx: &App) -> String {
        self.table_input.read(cx).value().to_string()
    }

    fn refresh_ddl_in_place(&mut self, cx: &mut Context<Self>) {
        let table_name = self.current_table_name(cx);
        if let Some(preview) = &mut self.preview {
            preview.create_table_ddl =
                build_create_table_ddl(&table_name, self.dialect, &preview.inferred_columns);
            cx.notify();
        }
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.dialog_id {
            Some(id) => window.close_dialog_by_id(id, cx),
            None => window.close_dialog(cx),
        }
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from("Select CSV file to preview")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    let _ = this.update_in(cx, |this, _window, cx| {
                        this.error = Some(format!("Could not open the file picker: {err}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.selected_path = Some(path);
                this.load_selected_file(window, cx);
            });
        })
        .detach();
    }

    fn load_selected_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_path.clone() else {
            return;
        };
        let table_name = self.current_table_name(cx);
        let dialect = self.dialect;
        let delimiter = self.delimiter;
        self.generation = self.generation.wrapping_add(1);
        let request_gen = self.generation;
        self.loading = true;
        self.error = None;
        self.notice = None;
        cx.notify();

        let task = runtime::spawn_blocking_io(cx, move || {
            preview_csv_file(&path, &table_name, dialect, delimiter)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _window, cx| {
                if this.generation != request_gen {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(preview) => {
                        this.preview = Some(preview);
                        this.error = None;
                        this.refresh_ddl_in_place(cx);
                    }
                    Err(err) => {
                        this.preview = None;
                        this.error = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn set_dialect(&mut self, dialect: Dialect, cx: &mut Context<Self>) {
        if self.dialect == dialect {
            return;
        }
        self.dialect = dialect;
        self.notice = None;
        self.refresh_ddl_in_place(cx);
        cx.notify();
    }

    fn set_delimiter(
        &mut self,
        delimiter: Option<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.delimiter == delimiter {
            return;
        }
        self.delimiter = delimiter;
        self.notice = None;
        if self.selected_path.is_some() {
            self.load_selected_file(window, cx);
        } else {
            cx.notify();
        }
    }

    fn copy_ddl(&mut self, cx: &mut Context<Self>) {
        let Some(ddl) = self.current_ddl().map(str::to_string) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(ddl));
        self.notice = Some("Copied review-only DDL to clipboard.".to_string());
        cx.notify();
    }

    fn open_in_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ddl) = self.current_ddl().map(str::to_string) else {
            return;
        };
        let callback = self.on_open_sql.clone();
        self.close(window, cx);
        callback(ddl, window, cx);
    }
}

impl Render for CsvImportDialogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let has_preview = self.preview.is_some();
        let file_label = self
            .selected_path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "No file selected".to_string());
        let language = highlight_language(self.dialect);

        let controls = v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("csv-import-choose-file")
                            .small()
                            .outline()
                            .icon(Icon::from(Lucide::Upload))
                            .label("Choose CSV File…")
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choose_file(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(file_label),
                    )
                    .when(self.loading, |row| row.child(Spinner::new().xsmall())),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(px(84.))
                            .flex_shrink_0()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child("Target table"),
                    )
                    .child(Input::new(&self.table_input).small().flex_1().min_w_0()),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        div()
                            .w(px(84.))
                            .flex_shrink_0()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child("Dialect"),
                    )
                    .children(DIALECT_OPTIONS.into_iter().map(|(dialect, label)| {
                        let active = self.dialect == dialect;
                        let button = Button::new(format!(
                            "csv-import-dialect-{}",
                            dialect_id_suffix(dialect)
                        ))
                        .xsmall()
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_dialect(dialect, cx);
                        }));
                        if active {
                            button.primary()
                        } else {
                            button.outline()
                        }
                    }))
                    .child(div().w_2())
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child("Delimiter"),
                    )
                    .children(
                        DELIMITER_OPTIONS
                            .into_iter()
                            .map(|(sep, id_suffix, label)| {
                                let active = self.delimiter == sep;
                                let button = Button::new(format!("csv-import-delim-{id_suffix}"))
                                    .xsmall()
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_delimiter(sep, window, cx);
                                    }));
                                if active {
                                    button.primary()
                                } else {
                                    button.outline()
                                }
                            }),
                    ),
            );

        let safety_banner =
            h_flex()
                .id("csv-import-safety-banner")
                .w_full()
                .px_3()
                .py_2()
                .gap_2()
                .items_center()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.secondary.opacity(0.45))
                .child(
                    Icon::from(Lucide::Lock)
                        .xsmall()
                        .text_color(theme.muted_foreground),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(
                    "Review-only preview — Prism never executes imported DDL automatically.",
                ));

        v_flex()
            .id("csv-import-dialog")
            .debug_selector(|| "csv-import-dialog".to_string())
            .w_full()
            .min_w_0()
            .gap_3()
            .child(controls)
            .child(safety_banner)
            .when_some(self.error.clone(), |this, err| {
                this.child(
                    div()
                        .id("csv-import-error")
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.danger)
                        .bg(theme.danger.opacity(0.08))
                        .text_xs()
                        .text_color(theme.danger)
                        .child(err),
                )
            })
            .when_some(self.notice.clone(), |this, notice| {
                this.child(
                    div()
                        .id("csv-import-notice")
                        .w_full()
                        .px_3()
                        .py_1p5()
                        .rounded(theme.radius)
                        .bg(theme.secondary.opacity(0.6))
                        .text_xs()
                        .text_color(theme.foreground)
                        .child(notice),
                )
            })
            .when_some(self.preview.as_ref(), |this, preview| {
                let sample_count = preview.sample_rows.len();
                let displayed_rows = preview
                    .sample_rows
                    .iter()
                    .take(MAX_DISPLAY_SAMPLE_ROWS)
                    .collect::<Vec<_>>();
                let summary = format!(
                    "{} columns · {} sample row{} · delimiter '{}' · {} bytes inspected{}",
                    preview.inferred_columns.len(),
                    sample_count,
                    if sample_count == 1 { "" } else { "s" },
                    delimiter_label(preview.delimiter),
                    preview.bytes_read,
                    if preview.truncated {
                        " (truncated to preview limit)"
                    } else {
                        ""
                    }
                );

                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(summary),
                )
                .when(!preview.warnings.is_empty(), |col| {
                    col.child(
                        v_flex()
                            .id("csv-import-warnings")
                            .w_full()
                            .max_h(px(88.))
                            .overflow_y_scroll()
                            .px_3()
                            .py_2()
                            .gap_1()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.warning)
                            .bg(theme.warning.opacity(0.08))
                            .children(preview.warnings.iter().map(|warning| {
                                h_flex()
                                    .flex_shrink_0()
                                    .gap_1p5()
                                    .items_start()
                                    .child(
                                        Icon::from(Lucide::TriangleAlert)
                                            .xsmall()
                                            .text_color(theme.warning),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.foreground)
                                            .child(warning.clone()),
                                    )
                            })),
                    )
                })
                .child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.foreground)
                                .child("Inferred Columns"),
                        )
                        .child(
                            h_flex()
                                .id("csv-import-columns")
                                .w_full()
                                .gap_1p5()
                                .flex_wrap()
                                .max_h(px(88.))
                                .overflow_y_scroll()
                                .children(preview.inferred_columns.iter().map(|col| {
                                    let null_label = if col.nullable { "NULL" } else { "NOT NULL" };
                                    Tag::secondary().outline().small().child(format!(
                                        "{}: {} ({})",
                                        col.column_name,
                                        col.sql_type.sql_type_for(self.dialect),
                                        null_label
                                    ))
                                })),
                        ),
                )
                .when(!displayed_rows.is_empty(), |col| {
                    col.child(
                        v_flex()
                            .w_full()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child(if sample_count > MAX_DISPLAY_SAMPLE_ROWS {
                                        format!(
                                            "Sample Rows (showing first {MAX_DISPLAY_SAMPLE_ROWS} of {sample_count})"
                                        )
                                    } else {
                                        "Sample Rows".to_string()
                                    }),
                            )
                            .child(
                                v_flex()
                                    .id("csv-import-sample-scroll")
                                    .w_full()
                                    .max_h(px(150.))
                                    .overflow_y_scroll()
                                    .overflow_x_scroll()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        h_flex()
                                            .flex_shrink_0()
                                            .px_2()
                                            .py_1()
                                            .gap_3()
                                            .bg(theme.secondary.opacity(0.6))
                                            .border_b_1()
                                            .border_color(theme.border)
                                            .children(preview.headers.iter().map(|header| {
                                                div()
                                                    .w(px(120.))
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .truncate()
                                                    .child(header.clone())
                                            })),
                                    )
                                    .children(displayed_rows.into_iter().enumerate().map(
                                        |(row_idx, row)| {
                                            h_flex()
                                                .flex_shrink_0()
                                                .px_2()
                                                .py_1()
                                                .gap_3()
                                                .when(row_idx > 0, |r| {
                                                    r.border_t_1().border_color(theme.border)
                                                })
                                                .children(row.iter().map(|cell| {
                                                    div()
                                                        .w(px(120.))
                                                        .flex_shrink_0()
                                                        .font_family(theme.mono_font_family.clone())
                                                        .text_xs()
                                                        .truncate()
                                                        .child(cell.clone())
                                                }))
                                        },
                                    )),
                            ),
                    )
                })
                .child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.foreground)
                                .child("Generated CREATE TABLE DDL (review only)"),
                        )
                        .child(
                            div()
                                .id("csv-import-ddl-preview")
                                .debug_selector(|| "csv-import-ddl-preview".to_string())
                                .w_full()
                                .min_w_0()
                                .max_h(px(180.))
                                .overflow_y_scroll()
                                .overflow_x_scroll()
                                .p_3()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.secondary.opacity(0.35))
                                .font_family(theme.mono_font_family.clone())
                                .text_xs()
                                .child(highlight_text(&preview.create_table_ddl, language, &theme)),
                        ),
                )
            })
            .child(
                DialogFooter::new()
                    .child(
                        Button::new("csv-import-cancel")
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .child(
                        Button::new("csv-import-copy-ddl")
                            .outline()
                            .icon(Icon::from(Lucide::Copy))
                            .label("Copy DDL")
                            .disabled(!has_preview)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_ddl(cx))),
                    )
                    .child(
                        Button::new("csv-import-open-console")
                            .primary()
                            .icon(Icon::from(Lucide::Terminal))
                            .label("Open in SQL Console")
                            .disabled(!has_preview)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_in_console(window, cx);
                            })),
                    ),
            )
    }
}

/// Opens the review-only CSV import preview dialog.
pub fn open_csv_import_dialog(
    initial_dialect: Dialect,
    on_open_sql: impl Fn(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let callback: OpenSqlCallback = Rc::new(on_open_sql);
    let view = cx.new(|cx| CsvImportDialogView::new(initial_dialect, callback, window, cx));
    let dialog_view = view.clone();
    let dialog_id = window.open_dialog(cx, move |dialog, _window, _cx| {
        dialog
            .title("CSV Import Preview (Review Only)")
            .w(px(780.))
            .footer(div())
            .child(dialog_view.clone())
    });
    view.update(cx, |this, _| this.dialog_id = Some(dialog_id));
    dialog_id
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{App, AppContext as _, Entity, TestAppContext, Window};
    use prism_core::{Dialect, preview_csv_from_reader};

    use super::CsvImportDialogView;

    #[gpui_kit::test]
    fn open_in_console_emits_review_only_ddl_without_executing(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let received: Rc<RefCell<Option<String>>> = Rc::default();
        let received_cb = received.clone();
        let captured: Rc<RefCell<Option<Entity<CsvImportDialogView>>>> = Rc::default();
        let capture = captured.clone();

        let (_, vcx) = cx.add_window_view(move |window, cx| {
            let cb = Rc::new(move |ddl: String, _: &mut Window, _: &mut App| {
                *received_cb.borrow_mut() = Some(ddl);
            });
            let view = cx.new(|cx| CsvImportDialogView::new(Dialect::Postgres, cb, window, cx));
            *capture.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = captured.borrow_mut().take().unwrap();

        let preview = preview_csv_from_reader(
            "id,email\n1,alice@example.com\n".as_bytes(),
            "imported_csv",
            Dialect::Postgres,
            None,
        )
        .expect("csv preview");
        vcx.update(|_, cx| {
            view.update(cx, |v, cx| v.set_preview(preview, cx));
        });
        vcx.update(|window, cx| {
            let _ = window.draw(cx);
            window.click("csv-import-dialect-mysql", cx);
            let _ = window.draw(cx);
            window.click("csv-import-copy-ddl", cx);
            window.click("csv-import-open-console", cx);
        });

        let ddl = received.borrow().clone().expect("callback invoked");
        assert!(ddl.contains("-- Review only"));
        assert!(ddl.contains("CREATE TABLE `imported_csv`"));
        let copied = vcx.update(|_, cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default()
        });
        assert_eq!(copied, ddl);
    }
}
