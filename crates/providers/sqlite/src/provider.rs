//! SQLite [`ConnectionProvider`] and [`SqlProvider`] implementation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use prism_core::{
    AuthMethod, CellValue, ColumnMeta, ConnectionProfile, ConnectionProvider, CoreError,
    CoreResult, DiagramColumn, DiagramRelation, DiagramSchema, DiagramScope, DiagramTable, Dialect,
    EditBatch, EditColumn, EditOutcome, EditTarget, Editability, ExecutionPlan, ExplainMode,
    ExplainRequest, ForeignKey, MAX_DIAGRAM_TABLES, ObjectColumn, ObjectDetails, ObjectIndex,
    PlanFormat, ProviderFactory, QueryRequest, SecretStore, ServiceKind, SqlProvider, TableId,
    TableRef, TabularResult, TriggerInfo, ValueClass, build_update, ensure_explainable,
    ensure_writable, parse_object_name, parse_single_table_query, quote_ident, raw_only_plan,
    select_preview_dialect, validate_batch,
};
use rusqlite::types::{ToSql, Value as SqlValue, ValueRef};
use rusqlite::{Connection, InterruptHandle, OpenFlags};
use uuid::Uuid;

/// Default row cap applied when a caller does not specify [`QueryRequest::max_rows`].
pub const DEFAULT_MAX_ROWS: usize = 5_000;

/// Hard upper bound on rows materialized from a single query.
pub const MAX_ROWS_LIMIT: usize = 100_000;

/// Busy timeout configured on every SQLite connection.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolved location of a SQLite database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SqliteTarget {
    /// Transient in-memory database (`:memory:`).
    Memory,
    /// Local filesystem database file.
    File(PathBuf),
}

/// Extracts and validates the [`SqliteTarget`] from a [`ConnectionProfile`].
///
/// Rejects empty paths, NUL bytes, and missing files when `read_only` is enabled so typos never
/// silently create blank databases.
pub fn resolve_target(profile: &ConnectionProfile) -> CoreResult<SqliteTarget> {
    if profile.kind != ServiceKind::Sqlite {
        return Err(CoreError::InvalidProfile(format!(
            "expected SQLite profile, got {}",
            profile.kind.label()
        )));
    }
    let raw_path = match &profile.auth {
        AuthMethod::LocalFile { path } => path.trim(),
        other => {
            return Err(CoreError::InvalidProfile(format!(
                "SQLite does not support {} authentication",
                other.kind().label()
            )));
        }
    };
    if raw_path.is_empty() {
        return Err(CoreError::InvalidProfile(
            "database file path must not be empty".to_string(),
        ));
    }
    if raw_path.contains('\0') {
        return Err(CoreError::InvalidProfile(
            "database file path must not contain NUL bytes".to_string(),
        ));
    }
    if raw_path == ":memory:" {
        return Ok(SqliteTarget::Memory);
    }
    let path = PathBuf::from(raw_path);
    if profile.read_only && !path.exists() {
        return Err(CoreError::Connection(format!(
            "SQLite database file not found: {}",
            path.display()
        )));
    }
    if path.exists() && path.is_dir() {
        return Err(CoreError::InvalidProfile(format!(
            "SQLite path is a directory, not a file: {}",
            path.display()
        )));
    }
    Ok(SqliteTarget::File(path))
}

fn open_connection(target: &SqliteTarget, read_only: bool) -> CoreResult<Connection> {
    let conn = match target {
        SqliteTarget::Memory => Connection::open_in_memory().map_err(map_sqlite_error)?,
        SqliteTarget::File(path) => {
            let flags = if read_only {
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
            } else {
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_CREATE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
            };
            Connection::open_with_flags(path, flags).map_err(map_sqlite_error)?
        }
    };
    conn.busy_timeout(BUSY_TIMEOUT).map_err(map_sqlite_error)?;
    if read_only {
        conn.pragma_update(None, "query_only", true)
            .map_err(map_sqlite_error)?;
    } else {
        conn.pragma_update(None, "foreign_keys", true)
            .map_err(map_sqlite_error)?;
    }
    Ok(conn)
}

fn map_sqlite_error(err: rusqlite::Error) -> CoreError {
    match err {
        rusqlite::Error::SqliteFailure(inner, _)
            if inner.code == rusqlite::ErrorCode::OperationInterrupted =>
        {
            CoreError::Cancelled
        }
        rusqlite::Error::SqliteFailure(inner, message)
            if inner.code == rusqlite::ErrorCode::ReadOnly =>
        {
            CoreError::ReadOnlyViolation(message.unwrap_or_else(|| "database is read-only".into()))
        }
        other => CoreError::Query(other.to_string()),
    }
}

fn cell_to_sql(cell: &CellValue) -> SqlValue {
    match cell {
        CellValue::Null => SqlValue::Null,
        CellValue::Bool(value) => SqlValue::Integer(if *value { 1 } else { 0 }),
        CellValue::Int(value) => SqlValue::Integer(*value),
        CellValue::Float(value) => SqlValue::Real(*value),
        CellValue::Text(value) | CellValue::Other(value) => SqlValue::Text(value.to_string()),
        CellValue::Bytes(value) => SqlValue::Blob(value.to_vec()),
    }
}

fn value_ref_to_cell(value: ValueRef<'_>) -> CellValue {
    match value {
        ValueRef::Null => CellValue::Null,
        ValueRef::Integer(number) => CellValue::Int(number),
        ValueRef::Real(number) => CellValue::Float(number),
        ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => CellValue::text(text),
            Err(_) => CellValue::Bytes(Arc::from(bytes)),
        },
        ValueRef::Blob(bytes) => CellValue::Bytes(Arc::from(bytes)),
    }
}

fn classify_sqlite_type(sql_type: &str) -> ValueClass {
    let upper = sql_type.trim().to_ascii_uppercase();
    if upper.contains("INT") {
        ValueClass::Integer
    } else if upper.contains("BOOL") {
        ValueClass::Bool
    } else if upper.contains("REAL") || upper.contains("FLOA") || upper.contains("DOUB") {
        ValueClass::Float
    } else if upper.contains("NUM") || upper.contains("DEC") {
        ValueClass::Decimal
    } else if upper.contains("JSON") {
        ValueClass::Json
    } else if upper.contains("DATE") || upper.contains("TIME") {
        ValueClass::Temporal
    } else if upper.contains("CHAR") || upper.contains("CLOB") || upper.contains("TEXT") {
        ValueClass::Text
    } else if upper.contains("BLOB") {
        ValueClass::Other
    } else {
        ValueClass::Text
    }
}

fn master_table_for(schema: &str) -> String {
    if schema.is_empty() || schema.eq_ignore_ascii_case("main") {
        "sqlite_master".to_string()
    } else if schema.eq_ignore_ascii_case("temp") {
        "sqlite_temp_master".to_string()
    } else {
        format!("{}.sqlite_master", quote_ident(schema))
    }
}

fn list_databases_sync(conn: &Connection) -> CoreResult<Vec<String>> {
    let mut stmt = conn
        .prepare("PRAGMA database_list")
        .map_err(map_sqlite_error)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(map_sqlite_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_error)
}

fn list_tables_sync(conn: &Connection, schema: Option<&str>) -> CoreResult<Vec<TableRef>> {
    let target_schema = schema.unwrap_or("main");
    let master = master_table_for(target_schema);
    let sql = format!(
        "SELECT name, type FROM {master} \
         WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
         ORDER BY type, name"
    );
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(TableRef {
                schema: Some(target_schema.to_string()),
                name: row.get::<_, String>(0)?,
                kind: row.get::<_, String>(1)?,
                row_estimate: None,
            })
        })
        .map_err(map_sqlite_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_error)
}

struct RawColumn {
    name: String,
    sql_type: String,
    notnull: bool,
    default: Option<String>,
    pk_order: i64,
}

fn table_columns_sync(conn: &Connection, schema: &str, table: &str) -> CoreResult<Vec<RawColumn>> {
    let sql = format!(
        "PRAGMA {}.table_info({})",
        quote_ident(schema),
        quote_ident(table)
    );
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(RawColumn {
                name: row.get::<_, String>(1)?,
                sql_type: row.get::<_, String>(2)?,
                notnull: row.get::<_, i64>(3)? != 0,
                default: row.get::<_, Option<String>>(4)?,
                pk_order: row.get::<_, i64>(5)?,
            })
        })
        .map_err(map_sqlite_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_error)
}

fn foreign_keys_sync(conn: &Connection, schema: &str, table: &str) -> CoreResult<Vec<ForeignKey>> {
    let sql = format!(
        "PRAGMA {}.foreign_key_list({})",
        quote_ident(schema),
        quote_ident(table)
    );
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
    let mut grouped: BTreeMap<i64, Vec<(i64, String, String, String)>> = BTreeMap::new();
    let mut rows = stmt.query([]).map_err(map_sqlite_error)?;
    while let Some(row) = rows.next().map_err(map_sqlite_error)? {
        let id: i64 = row.get(0).map_err(map_sqlite_error)?;
        let seq: i64 = row.get(1).map_err(map_sqlite_error)?;
        let ref_table: String = row.get(2).map_err(map_sqlite_error)?;
        let from_col: String = row.get(3).map_err(map_sqlite_error)?;
        let to_col: Option<String> = row.get(4).map_err(map_sqlite_error)?;
        grouped
            .entry(id)
            .or_default()
            .push((seq, ref_table, from_col, to_col.unwrap_or_default()));
    }

    let mut out = Vec::with_capacity(grouped.len());
    for (id, mut parts) in grouped {
        parts.sort_by_key(|(seq, _, _, _)| *seq);
        let ref_table = parts[0].1.clone();
        let columns = parts.iter().map(|(_, _, from, _)| from.clone()).collect();
        let ref_columns = parts.iter().map(|(_, _, _, to)| to.clone()).collect();
        out.push(ForeignKey {
            name: format!("fk_{table}_{id}"),
            schema: schema.to_string(),
            table: table.to_string(),
            columns,
            ref_schema: schema.to_string(),
            ref_table,
            ref_columns,
        });
    }
    Ok(out)
}

fn indexes_sync(
    conn: &Connection,
    schema: &str,
    table: &str,
    pk_cols: &BTreeSet<String>,
) -> CoreResult<Vec<ObjectIndex>> {
    let sql = format!(
        "PRAGMA {}.index_list({})",
        quote_ident(schema),
        quote_ident(table)
    );
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
    let list: Vec<(String, bool, String)> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(map_sqlite_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_error)?;

    let mut out = Vec::with_capacity(list.len());
    for (name, unique, origin) in list {
        let info_sql = format!(
            "PRAGMA {}.index_info({})",
            quote_ident(schema),
            quote_ident(&name)
        );
        let mut info_stmt = conn.prepare(&info_sql).map_err(map_sqlite_error)?;
        let cols: Vec<(i64, String)> = info_stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                ))
            })
            .map_err(map_sqlite_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_error)?;
        let mut cols = cols;
        cols.sort_by_key(|(seq, _)| *seq);
        let columns: Vec<String> = cols.into_iter().map(|(_, col)| col).collect();
        let primary = origin == "pk"
            || (!pk_cols.is_empty()
                && columns.len() == pk_cols.len()
                && columns.iter().all(|col| pk_cols.contains(col)));
        out.push(ObjectIndex {
            name,
            unique,
            primary,
            columns,
            included: Vec::new(),
        });
    }
    Ok(out)
}

fn parse_trigger_meta(sql: &str) -> (String, Vec<String>) {
    let upper = sql.to_ascii_uppercase();
    let timing = if upper.contains("INSTEAD OF") {
        "INSTEAD OF"
    } else if upper.contains("BEFORE") {
        "BEFORE"
    } else {
        "AFTER"
    };
    let mut events = Vec::new();
    for event in ["INSERT", "UPDATE", "DELETE"] {
        if upper.contains(&format!(" {event} ")) {
            events.push(event.to_string());
        }
    }
    (timing.to_string(), events)
}

fn triggers_sync(conn: &Connection, schema: &str, table: &str) -> CoreResult<Vec<TriggerInfo>> {
    let master = master_table_for(schema);
    let sql = format!(
        "SELECT name, COALESCE(sql, '') FROM {master} \
         WHERE type = 'trigger' AND tbl_name = ?1 ORDER BY name"
    );
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
    let rows = stmt
        .query_map([table], |row| {
            let name = row.get::<_, String>(0)?;
            let ddl = row.get::<_, String>(1)?;
            let (timing, events) = parse_trigger_meta(&ddl);
            Ok(TriggerInfo {
                name,
                timing,
                events,
                enabled: true,
            })
        })
        .map_err(map_sqlite_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_error)
}

fn resolve_schema_and_table(raw: &str) -> CoreResult<(String, String)> {
    let parts = parse_object_name(raw, Dialect::Sqlite)
        .ok_or_else(|| CoreError::Query(format!("Invalid SQLite object name: {raw}")))?;
    match parts.as_slice() {
        [table] => Ok(("main".to_string(), table.clone())),
        [schema, table] => Ok((schema.clone(), table.clone())),
        _ => Err(CoreError::Query(format!(
            "Unsupported SQLite object name: {raw}"
        ))),
    }
}

fn describe_object_sync(conn: &Connection, raw_name: &str) -> CoreResult<ObjectDetails> {
    let (schema, table) = resolve_schema_and_table(raw_name)?;
    let master = master_table_for(&schema);
    let kind: String = conn
        .query_row(
            &format!("SELECT type FROM {master} WHERE type IN ('table', 'view') AND name = ?1"),
            [&table],
            |row| row.get(0),
        )
        .map_err(|_| CoreError::Query(format!("Object not found: {raw_name}")))?;

    let raw_cols = table_columns_sync(conn, &schema, &table)?;
    let pk_cols: BTreeSet<String> = raw_cols
        .iter()
        .filter(|col| col.pk_order > 0)
        .map(|col| col.name.clone())
        .collect();
    let columns = raw_cols
        .into_iter()
        .map(|col| ObjectColumn {
            name: col.name,
            sql_type: if col.sql_type.is_empty() {
                "ANY".to_string()
            } else {
                col.sql_type.clone()
            },
            nullable: !col.notnull,
            default: col.default,
            identity: col.pk_order > 0 && col.sql_type.eq_ignore_ascii_case("INTEGER"),
            is_pk: col.pk_order > 0,
        })
        .collect();

    let indexes = indexes_sync(conn, &schema, &table, &pk_cols)?;
    let foreign_keys = foreign_keys_sync(conn, &schema, &table)?;
    let triggers = triggers_sync(conn, &schema, &table)?;

    let mut referenced_by = Vec::new();
    for other in list_tables_sync(conn, Some(&schema))? {
        if other.kind != "table" || other.name == table {
            continue;
        }
        for fk in foreign_keys_sync(conn, &schema, &other.name)? {
            if fk.ref_table.eq_ignore_ascii_case(&table) {
                referenced_by.push(fk);
            }
        }
    }

    Ok(ObjectDetails {
        schema,
        name: table,
        kind,
        columns,
        indexes,
        foreign_keys,
        referenced_by,
        row_estimate: None,
        triggers,
    })
}

fn load_diagram_sync(conn: &Connection, scope: DiagramScope) -> CoreResult<DiagramSchema> {
    let target_schema = match &scope {
        DiagramScope::Schema(schema) => schema.clone(),
        DiagramScope::Table(id) if !id.schema.is_empty() => id.schema.clone(),
        _ => "main".to_string(),
    };
    let all_tables: Vec<TableRef> = list_tables_sync(conn, Some(&target_schema))?
        .into_iter()
        .filter(|item| item.kind == "table")
        .collect();

    let mut selected_ids: BTreeSet<TableId> = BTreeSet::new();
    let mut relations_all = Vec::new();
    for table in &all_tables {
        let schema = table
            .schema
            .clone()
            .unwrap_or_else(|| target_schema.clone());
        for fk in foreign_keys_sync(conn, &schema, &table.name)? {
            relations_all.push(DiagramRelation {
                name: fk.name,
                from_table: TableId {
                    schema: fk.schema,
                    name: fk.table,
                },
                from_columns: fk.columns,
                to_table: TableId {
                    schema: fk.ref_schema,
                    name: fk.ref_table,
                },
                to_columns: fk.ref_columns,
            });
        }
    }

    match scope {
        DiagramScope::Database | DiagramScope::Schema(_) => {
            for table in all_tables {
                selected_ids.insert(TableId {
                    schema: table.schema.unwrap_or_else(|| target_schema.clone()),
                    name: table.name,
                });
            }
        }
        DiagramScope::Table(id) => {
            let root = TableId {
                schema: if id.schema.is_empty() {
                    "main".to_string()
                } else {
                    id.schema
                },
                name: id.name,
            };
            selected_ids.insert(root.clone());
            for rel in &relations_all {
                if rel.from_table == root {
                    selected_ids.insert(rel.to_table.clone());
                } else if rel.to_table == root {
                    selected_ids.insert(rel.from_table.clone());
                }
            }
        }
        DiagramScope::Tables(ids) => {
            for id in ids {
                selected_ids.insert(TableId {
                    schema: if id.schema.is_empty() {
                        "main".to_string()
                    } else {
                        id.schema
                    },
                    name: id.name,
                });
            }
        }
    }

    let truncated = selected_ids.len() > MAX_DIAGRAM_TABLES;
    let included: BTreeSet<TableId> = selected_ids.into_iter().take(MAX_DIAGRAM_TABLES).collect();
    let relations: Vec<DiagramRelation> = relations_all
        .into_iter()
        .filter(|rel| included.contains(&rel.from_table) && included.contains(&rel.to_table))
        .collect();

    let mut fk_cols_by_table: BTreeMap<TableId, BTreeSet<String>> = BTreeMap::new();
    for rel in &relations {
        let entry = fk_cols_by_table.entry(rel.from_table.clone()).or_default();
        for col in &rel.from_columns {
            entry.insert(col.clone());
        }
    }

    let mut tables = Vec::with_capacity(included.len());
    for id in included {
        let cols = table_columns_sync(conn, &id.schema, &id.name).unwrap_or_default();
        let fk_cols = fk_cols_by_table.get(&id);
        let columns = cols
            .into_iter()
            .map(|col| DiagramColumn {
                is_fk: fk_cols.is_some_and(|set| set.contains(&col.name)),
                name: col.name,
                sql_type: if col.sql_type.is_empty() {
                    "ANY".to_string()
                } else {
                    col.sql_type
                },
                is_pk: col.pk_order > 0,
                nullable: !col.notnull,
            })
            .collect();
        tables.push(DiagramTable { id, columns });
    }

    Ok(DiagramSchema {
        tables,
        relations,
        truncated,
    })
}

fn resolve_editability_sync(
    conn: &Connection,
    sql: &str,
    result_columns: &[ColumnMeta],
    read_only: bool,
) -> Editability {
    if read_only {
        return Editability::Unavailable("Connection is read-only".to_string());
    }
    let parsed = match parse_single_table_query(sql, Dialect::Sqlite) {
        Ok(parsed) => parsed,
        Err(reason) => return Editability::Unavailable(reason),
    };
    if !parsed.plain_projection {
        return Editability::Unavailable("Query contains computed expressions".to_string());
    }
    let schema = parsed
        .table
        .schema
        .clone()
        .unwrap_or_else(|| "main".to_string());
    let table = parsed.table.table.clone();
    let Ok(raw_cols) = table_columns_sync(conn, &schema, &table) else {
        return Editability::Unavailable("Could not read table metadata".to_string());
    };
    if raw_cols.is_empty() {
        return Editability::Unavailable("Table has no columns".to_string());
    }

    let mut pk_cols: Vec<(i64, String)> = raw_cols
        .iter()
        .filter(|col| col.pk_order > 0)
        .map(|col| (col.pk_order, col.name.clone()))
        .collect();
    pk_cols.sort_by_key(|(order, _)| *order);
    if pk_cols.is_empty() {
        return Editability::Unavailable("Table has no primary key".to_string());
    }

    let mut columns = Vec::with_capacity(result_columns.len());
    for meta in result_columns {
        if let Some(raw) = raw_cols
            .iter()
            .find(|col| col.name.eq_ignore_ascii_case(&meta.name))
        {
            let class = classify_sqlite_type(&raw.sql_type);
            let editable = if raw.pk_order > 0 {
                Err("Primary key columns cannot be edited inline".to_string())
            } else {
                Ok(())
            };
            columns.push(Some(EditColumn {
                name: raw.name.clone(),
                sql_type: if raw.sql_type.is_empty() {
                    "TEXT".to_string()
                } else {
                    raw.sql_type.clone()
                },
                class,
                nullable: !raw.notnull,
                editable,
                comparable: true,
            }));
        } else {
            columns.push(None);
        }
    }

    let mut key_indices = Vec::with_capacity(pk_cols.len());
    for (_, pk_name) in &pk_cols {
        let Some(index) = columns.iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|col| col.name.eq_ignore_ascii_case(pk_name))
        }) else {
            return Editability::Unavailable(format!(
                "Primary key column '{pk_name}' must be selected for inline editing"
            ));
        };
        key_indices.push(index);
    }

    Editability::Editable(Arc::new(EditTarget {
        dialect: Dialect::Sqlite,
        database: None,
        schema,
        table,
        columns,
        key: key_indices,
    }))
}

fn execute_sync(
    conn: &Connection,
    request: &QueryRequest,
    read_only: bool,
) -> CoreResult<TabularResult> {
    let trimmed = request.sql.trim();
    if trimmed.is_empty() {
        return Ok(TabularResult::empty());
    }
    let max_rows = request
        .max_rows
        .unwrap_or(DEFAULT_MAX_ROWS)
        .clamp(1, MAX_ROWS_LIMIT);

    // If the script has multiple statements (writable mode only; read-only allows safe batches
    // checked by sql_guard), execute earlier statements via execute_batch when there are no params.
    let statements: Vec<&str> = if request.params.is_empty() {
        trimmed
            .split(';')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect()
    } else {
        vec![trimmed]
    };

    if statements.len() > 1 && !read_only {
        conn.execute_batch(trimmed).map_err(map_sqlite_error)?;
        return Ok(TabularResult {
            rows_affected: Some(conn.changes()),
            ..TabularResult::default()
        });
    }

    let mut last_result = TabularResult::empty();
    for statement_sql in statements {
        let mut stmt = conn.prepare(statement_sql).map_err(map_sqlite_error)?;
        let column_count = stmt.column_count();
        let params: Vec<SqlValue> = request.params.iter().map(cell_to_sql).collect();
        let param_refs: Vec<&dyn ToSql> = params.iter().map(|v| v as &dyn ToSql).collect();

        if column_count == 0 {
            let affected = stmt
                .execute(param_refs.as_slice())
                .map_err(map_sqlite_error)?;
            last_result = TabularResult {
                rows_affected: Some(affected as u64),
                ..TabularResult::default()
            };
        } else {
            let columns: Vec<ColumnMeta> = stmt.column_names().map(ColumnMeta::new).collect();
            let mut rows = Vec::new();
            let mut truncated = false;
            {
                let mut cursor = stmt
                    .query(param_refs.as_slice())
                    .map_err(map_sqlite_error)?;
                while let Some(row) = cursor.next().map_err(map_sqlite_error)? {
                    if rows.len() >= max_rows {
                        truncated = true;
                        break;
                    }
                    let mut values = Vec::with_capacity(column_count);
                    for index in 0..column_count {
                        let cell = value_ref_to_cell(row.get_ref(index).map_err(map_sqlite_error)?);
                        values.push(cell);
                    }
                    rows.push(values);
                }
            }
            let editability = if request.resolve_edit_target {
                resolve_editability_sync(conn, statement_sql, &columns, read_only)
            } else {
                Editability::Unknown
            };
            last_result = TabularResult {
                columns,
                rows,
                rows_affected: None,
                truncated,
                editability,
            };
        }
    }

    Ok(last_result)
}

fn explain_sync(conn: &Connection, sql: &str, mode: ExplainMode) -> CoreResult<ExecutionPlan> {
    let query = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn.prepare(&query).map_err(map_sqlite_error)?;
    let mut rows = stmt.query([]).map_err(map_sqlite_error)?;
    let mut lines = Vec::new();
    while let Some(row) = rows.next().map_err(map_sqlite_error)? {
        let id: i64 = row.get(0).map_err(map_sqlite_error)?;
        let parent: i64 = row.get(1).map_err(map_sqlite_error)?;
        let detail: String = row.get(3).map_err(map_sqlite_error)?;
        lines.push(format!("id={id} parent={parent}  {detail}"));
    }
    let raw = lines.join("\n");
    Ok(raw_only_plan(
        raw,
        PlanFormat::Json,
        Dialect::Sqlite,
        mode,
        "SQLite returns text query plans (EXPLAIN QUERY PLAN); shown as raw text.".to_string(),
    ))
}

fn apply_edits_sync(conn: &mut Connection, batch: &EditBatch) -> CoreResult<EditOutcome> {
    let tx = conn.transaction().map_err(map_sqlite_error)?;
    let mut read_back = Vec::with_capacity(batch.rows.len());
    for (row_index, row) in batch.rows.iter().enumerate() {
        let statement = build_update(&batch.target, row)?;
        let (sql, params) = statement.parameterized();
        let sql_params: Vec<SqlValue> = params.iter().map(cell_to_sql).collect();
        let refs: Vec<&dyn ToSql> = sql_params.iter().map(|v| v as &dyn ToSql).collect();
        let matched = tx
            .execute(&sql, refs.as_slice())
            .map_err(map_sqlite_error)? as u64;
        if matched != 1 {
            return Err(CoreError::EditConflict {
                row: row_index + 1,
                matched,
            });
        }
        // Read back the newly written values aligned with `row.cells`.
        let mut values = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            let value = match &cell.new {
                prism_core::EditValue::Null => CellValue::Null,
                prism_core::EditValue::Text(text) => CellValue::Text(Arc::clone(text)),
            };
            values.push(value);
        }
        read_back.push(values);
    }
    tx.commit().map_err(map_sqlite_error)?;
    Ok(EditOutcome { rows: read_back })
}

struct SqliteState {
    conn: Option<Connection>,
}

/// Live SQLite connection provider.
pub struct SqliteProvider {
    id: Uuid,
    read_only: bool,
    target: SqliteTarget,
    state: Arc<Mutex<SqliteState>>,
    interrupt: Arc<InterruptHandle>,
}

impl SqliteProvider {
    /// Opens a SQLite database at `target`.
    pub fn open(id: Uuid, target: SqliteTarget, read_only: bool) -> CoreResult<Self> {
        let conn = open_connection(&target, read_only)?;
        let interrupt = Arc::new(conn.get_interrupt_handle());
        Ok(Self {
            id,
            read_only,
            target,
            state: Arc::new(Mutex::new(SqliteState { conn: Some(conn) })),
            interrupt,
        })
    }

    /// Returns the resolved [`SqliteTarget`].
    pub fn target(&self) -> &SqliteTarget {
        &self.target
    }

    /// Returns the file path when backed by a file on disk.
    pub fn path(&self) -> Option<&Path> {
        match &self.target {
            SqliteTarget::Memory => None,
            SqliteTarget::File(path) => Some(path.as_path()),
        }
    }

    async fn run_blocking<T, F>(
        &self,
        cancel: Option<prism_core::CancellationToken>,
        timeout: Option<Duration>,
        work: F,
    ) -> CoreResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> CoreResult<T> + Send + 'static,
    {
        if cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
            return Err(CoreError::Cancelled);
        }
        let state = Arc::clone(&self.state);
        let interrupt = Arc::clone(&self.interrupt);
        let cancel_guard = cancel.clone().map(|token| {
            let handle = Arc::clone(&interrupt);
            tokio::spawn(async move {
                token.cancelled().await;
                handle.interrupt();
            })
        });

        let join = tokio::task::spawn_blocking(move || {
            let mut guard = state
                .lock()
                .map_err(|_| CoreError::Internal("SQLite lock poisoned".to_string()))?;
            let Some(conn) = guard.conn.as_mut() else {
                return Err(CoreError::Connection("connection is closed".to_string()));
            };
            work(conn)
        });

        let result = match timeout {
            Some(duration) => match tokio::time::timeout(duration, join).await {
                Ok(joined) => joined
                    .map_err(|err| CoreError::Internal(format!("SQLite task failed: {err}")))?,
                Err(_) => {
                    interrupt.interrupt();
                    return Err(CoreError::Timeout);
                }
            },
            None => join
                .await
                .map_err(|err| CoreError::Internal(format!("SQLite task failed: {err}")))?,
        };

        if let Some(guard) = cancel_guard {
            guard.abort();
        }
        result
    }
}

#[async_trait]
impl ConnectionProvider for SqliteProvider {
    fn id(&self) -> Uuid {
        self.id
    }

    fn kind(&self) -> ServiceKind {
        ServiceKind::Sqlite
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    async fn test_connection(&self) -> CoreResult<()> {
        self.run_blocking(None, Some(BUSY_TIMEOUT), |conn| {
            let value: i64 = conn
                .query_row("SELECT 1", [], |row| row.get(0))
                .map_err(map_sqlite_error)?;
            if value != 1 {
                return Err(CoreError::Connection(
                    "unexpected health-check result".into(),
                ));
            }
            Ok(())
        })
        .await
    }

    async fn disconnect(&self) -> CoreResult<()> {
        self.interrupt.interrupt();
        let state = Arc::clone(&self.state);
        tokio::task::spawn_blocking(move || {
            if let Ok(mut guard) = state.lock() {
                guard.conn.take();
            }
        })
        .await
        .map_err(|err| CoreError::Internal(format!("SQLite disconnect failed: {err}")))?;
        Ok(())
    }

    fn as_sql(self: Arc<Self>) -> Option<Arc<dyn SqlProvider>> {
        Some(self)
    }
}

#[async_trait]
impl SqlProvider for SqliteProvider {
    async fn list_databases(&self) -> CoreResult<Vec<String>> {
        self.run_blocking(None, Some(BUSY_TIMEOUT), |conn| list_databases_sync(conn))
            .await
    }

    async fn list_tables(&self, schema: Option<&str>) -> CoreResult<Vec<TableRef>> {
        let schema = schema.map(str::to_string);
        self.run_blocking(None, Some(BUSY_TIMEOUT), move |conn| {
            list_tables_sync(conn, schema.as_deref())
        })
        .await
    }

    async fn describe_table(&self, table: &TableRef) -> CoreResult<Vec<ColumnMeta>> {
        let schema = table.schema.clone().unwrap_or_else(|| "main".to_string());
        let name = table.name.clone();
        self.run_blocking(None, Some(BUSY_TIMEOUT), move |conn| {
            let cols = table_columns_sync(conn, &schema, &name)?;
            Ok(cols
                .into_iter()
                .map(|col| ColumnMeta {
                    name: col.name,
                    type_name: if col.sql_type.is_empty() {
                        Some("ANY".to_string())
                    } else {
                        Some(col.sql_type)
                    },
                    nullable: Some(!col.notnull),
                })
                .collect())
        })
        .await
    }

    async fn describe_object(&self, name: &str) -> CoreResult<ObjectDetails> {
        let name = name.to_string();
        self.run_blocking(None, Some(BUSY_TIMEOUT), move |conn| {
            describe_object_sync(conn, &name)
        })
        .await
    }

    async fn load_diagram(&self, scope: DiagramScope) -> CoreResult<DiagramSchema> {
        self.run_blocking(None, Some(BUSY_TIMEOUT), move |conn| {
            load_diagram_sync(conn, scope)
        })
        .await
    }

    async fn execute(&self, request: QueryRequest) -> CoreResult<TabularResult> {
        let read_only = prism_core::enforce_dialect(&request, self.read_only, Dialect::Sqlite)?;
        let cancel = request.cancel.clone();
        let timeout = request.timeout;
        self.run_blocking(cancel, timeout, move |conn| {
            execute_sync(conn, &request, read_only)
        })
        .await
    }

    async fn explain(&self, req: ExplainRequest) -> CoreResult<ExecutionPlan> {
        let effective_ro = req.effective_read_only(self.read_only);
        ensure_explainable(&req.sql, req.mode, effective_ro, Dialect::Sqlite)?;
        let cancel = req.cancel.clone();
        let timeout = req.timeout;
        let sql = req.sql;
        let mode = req.mode;
        self.run_blocking(cancel, timeout, move |conn| explain_sync(conn, &sql, mode))
            .await
    }

    fn preview_sql(&self, table: &TableRef, limit: usize) -> String {
        select_preview_dialect(table, limit, Dialect::Sqlite)
    }

    async fn apply_edits(&self, batch: EditBatch) -> CoreResult<EditOutcome> {
        ensure_writable(self.read_only || batch.read_only)?;
        validate_batch(&batch)?;
        self.run_blocking(None, Some(BUSY_TIMEOUT), move |conn| {
            apply_edits_sync(conn, &batch)
        })
        .await
    }
}

/// [`ProviderFactory`] for SQLite local files.
pub struct SqliteProviderFactory;

#[async_trait]
impl ProviderFactory for SqliteProviderFactory {
    fn kind(&self) -> ServiceKind {
        ServiceKind::Sqlite
    }

    async fn connect(
        &self,
        profile: &ConnectionProfile,
        _secrets: Arc<dyn SecretStore>,
    ) -> CoreResult<Arc<dyn ConnectionProvider>> {
        let target = resolve_target(profile)?;
        let id = profile.id;
        let read_only = profile.read_only;
        let provider =
            tokio::task::spawn_blocking(move || SqliteProvider::open(id, target, read_only))
                .await
                .map_err(|err| {
                    CoreError::Internal(format!("SQLite connect task failed: {err}"))
                })??;
        Ok(Arc::new(provider))
    }
}

#[cfg(test)]
mod tests {
    use prism_core::{CellEdit, EditValue, Environment, RowEdit};

    use super::*;

    fn profile_for(path: &str, read_only: bool) -> ConnectionProfile {
        let mut profile = ConnectionProfile::new(
            "local sqlite",
            ServiceKind::Sqlite,
            if read_only {
                Environment::Prod
            } else {
                Environment::Dev
            },
            path,
            AuthMethod::LocalFile {
                path: path.to_string(),
            },
        );
        profile.read_only = read_only;
        profile
    }

    #[test]
    fn resolve_target_rejects_missing_file_when_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist.db");
        let ro = profile_for(missing.to_str().unwrap(), true);
        assert!(matches!(resolve_target(&ro), Err(CoreError::Connection(_))));

        let rw = profile_for(missing.to_str().unwrap(), false);
        assert!(matches!(resolve_target(&rw), Ok(SqliteTarget::File(_))));
    }

    #[test]
    fn resolve_target_rejects_nul_and_empty_paths() {
        assert!(resolve_target(&profile_for("", false)).is_err());
        assert!(resolve_target(&profile_for("bad\0.db", false)).is_err());
    }

    #[tokio::test]
    async fn read_only_file_blocks_writes_at_guard_and_driver_levels() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");

        {
            let writer =
                SqliteProvider::open(Uuid::new_v4(), SqliteTarget::File(db_path.clone()), false)
                    .unwrap();
            writer
                .execute(QueryRequest::new(
                    "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL); \
                     INSERT INTO users (id, name) VALUES (1, 'Ada');",
                ))
                .await
                .unwrap();
            writer.disconnect().await.unwrap();
        }

        let reader =
            SqliteProvider::open(Uuid::new_v4(), SqliteTarget::File(db_path), true).unwrap();
        reader.test_connection().await.unwrap();

        let tables = reader.list_tables(None).await.unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "users");

        let rows = reader
            .execute(QueryRequest::new("SELECT id, name FROM users"))
            .await
            .unwrap();
        assert_eq!(rows.row_count(), 1);
        assert_eq!(rows.rows[0][1], CellValue::text("Ada"));

        // Write blocked by sql_guard.
        assert!(matches!(
            reader
                .execute(QueryRequest::new("DELETE FROM users WHERE id = 1"))
                .await,
            Err(CoreError::ReadOnlyViolation(_))
        ));

        // Write PRAGMA blocked by sql_guard.
        assert!(matches!(
            reader
                .execute(QueryRequest::new("PRAGMA query_only = OFF"))
                .await,
            Err(CoreError::ReadOnlyViolation(_))
        ));

        // Safe introspection PRAGMA succeeds.
        let pragma = reader
            .execute(QueryRequest::new("PRAGMA table_info('users')"))
            .await
            .unwrap();
        assert_eq!(pragma.row_count(), 2);

        // Even bypassing guard via direct driver call is blocked by SQLITE_OPEN_READ_ONLY + query_only.
        let direct_err = reader
            .run_blocking(None, Some(BUSY_TIMEOUT), |conn| {
                conn.execute("DELETE FROM users", [])
                    .map_err(map_sqlite_error)
            })
            .await;
        assert!(matches!(direct_err, Err(CoreError::ReadOnlyViolation(_))));

        reader.disconnect().await.unwrap();
    }

    #[tokio::test]
    async fn diagram_object_info_explain_and_inline_edit_work() {
        let provider = SqliteProvider::open(Uuid::new_v4(), SqliteTarget::Memory, false).unwrap();
        provider
            .execute(QueryRequest::new(
                "CREATE TABLE parents (id INTEGER PRIMARY KEY, label TEXT NOT NULL); \
                 CREATE TABLE children (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parents(id)); \
                 INSERT INTO parents (id, label) VALUES (1, 'alpha'); \
                 INSERT INTO children (id, parent_id) VALUES (10, 1);",
            ))
            .await
            .unwrap();

        let diagram = provider.load_diagram(DiagramScope::Database).await.unwrap();
        assert_eq!(diagram.tables.len(), 2);
        assert_eq!(diagram.relations.len(), 1);
        assert_eq!(diagram.relations[0].from_table.name, "children");
        assert_eq!(diagram.relations[0].to_table.name, "parents");

        let details = provider.describe_object("parents").await.unwrap();
        assert_eq!(details.columns.len(), 2);
        assert_eq!(details.referenced_by.len(), 1);

        let plan = provider
            .explain(ExplainRequest::new(
                "SELECT * FROM parents WHERE id = 1",
                ExplainMode::Estimated,
            ))
            .await
            .unwrap();
        assert!(!plan.raw_plan.is_empty());

        let result = provider
            .execute(
                QueryRequest::new("SELECT id, label FROM parents").with_resolve_edit_target(true),
            )
            .await
            .unwrap();
        let Editability::Editable(target) = result.editability else {
            panic!("expected editable result, got {:?}", result.editability);
        };
        let batch = EditBatch {
            target,
            rows: vec![RowEdit {
                key: vec![CellValue::Int(1)],
                cells: vec![CellEdit {
                    col: 1,
                    old: CellValue::text("alpha"),
                    new: EditValue::Text(Arc::from("beta")),
                }],
            }],
            read_only: false,
        };
        let outcome = provider.apply_edits(batch).await.unwrap();
        assert_eq!(outcome.rows[0][0], CellValue::text("beta"));

        let check = provider
            .execute(QueryRequest::new("SELECT label FROM parents WHERE id = 1"))
            .await
            .unwrap();
        assert_eq!(check.rows[0][0], CellValue::text("beta"));

        provider.disconnect().await.unwrap();
    }
}
