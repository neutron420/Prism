//! MySQL / MariaDB [`ConnectionProvider`] and [`SqlProvider`] implementation.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use mysql_async::prelude::*;
use mysql_async::{Conn, Params, Row, Value};
use prism_core::{
    CellValue, ColumnMeta, ConnectionProfile, ConnectionProvider, CoreError, CoreResult,
    DiagramColumn, DiagramRelation, DiagramSchema, DiagramScope, DiagramTable, Dialect, EditBatch,
    EditColumn, EditOutcome, EditTarget, EditValue, Editability, ExecutionPlan, ExplainMode,
    ExplainRequest, ForeignKey, MAX_DIAGRAM_TABLES, ObjectColumn, ObjectDetails, ObjectIndex,
    PlanFormat, ProviderFactory, QueryRequest, RoutineKind, RoutineRef, SecretStore, ServiceKind,
    SqlProvider, TableId, TableRef, TabularResult, TlsMode, TriggerInfo, ValueClass, build_update,
    ensure_explainable, ensure_writable, parse_object_name, parse_single_table_query,
    raw_only_plan, select_preview_dialect, validate_batch,
};
use tokio::sync::{Mutex, MutexGuard};
use uuid::Uuid;

use crate::config::{CONNECT_TIMEOUT, MySqlEndpoint, ensure_ring_provider};

/// Default row cap applied when a caller does not specify [`QueryRequest::max_rows`].
pub const DEFAULT_MAX_ROWS: usize = 5_000;

/// Hard upper bound on rows materialized from a single query.
pub const MAX_ROWS_LIMIT: usize = 100_000;

/// Default timeout for metadata queries.
const META_TIMEOUT: Duration = Duration::from_secs(15);

fn map_mysql_error(err: mysql_async::Error) -> CoreError {
    match err {
        mysql_async::Error::Server(server) => {
            if matches!(server.code, 1045 | 1698) {
                CoreError::Auth(server.message)
            } else if server.code == 1792 || server.code == 1290 {
                CoreError::ReadOnlyViolation(server.message)
            } else {
                CoreError::Query(format!("{} (error {})", server.message, server.code))
            }
        }
        other => CoreError::Connection(other.to_string()),
    }
}

fn value_to_cell(value: Value) -> CellValue {
    match value {
        Value::NULL => CellValue::Null,
        Value::Bytes(bytes) => match String::from_utf8(bytes) {
            Ok(text) => CellValue::text(text),
            Err(err) => CellValue::Bytes(Arc::from(err.into_bytes())),
        },
        Value::Int(number) => CellValue::Int(number),
        Value::UInt(number) => match i64::try_from(number) {
            Ok(signed) => CellValue::Int(signed),
            Err(_) => CellValue::other(number.to_string()),
        },
        Value::Float(number) => CellValue::Float(f64::from(number)),
        Value::Double(number) => CellValue::Float(number),
        Value::Date(year, month, day, hour, minute, second, micro) => {
            if hour == 0 && minute == 0 && second == 0 && micro == 0 {
                CellValue::text(format!("{year:04}-{month:02}-{day:02}"))
            } else if micro == 0 {
                CellValue::text(format!(
                    "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"
                ))
            } else {
                CellValue::text(format!(
                    "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{micro:06}"
                ))
            }
        }
        Value::Time(is_neg, days, hours, minutes, seconds, micro) => {
            let sign = if is_neg { "-" } else { "" };
            let total_hours = u64::from(days) * 24 + u64::from(hours);
            if micro == 0 {
                CellValue::text(format!("{sign}{total_hours:02}:{minutes:02}:{seconds:02}"))
            } else {
                CellValue::text(format!(
                    "{sign}{total_hours:02}:{minutes:02}:{seconds:02}.{micro:06}"
                ))
            }
        }
    }
}

fn cell_to_value(cell: &CellValue) -> Value {
    match cell {
        CellValue::Null => Value::NULL,
        CellValue::Bool(value) => Value::Int(if *value { 1 } else { 0 }),
        CellValue::Int(value) => Value::Int(*value),
        CellValue::Float(value) => Value::Double(*value),
        CellValue::Text(text) | CellValue::Other(text) => Value::Bytes(text.as_bytes().to_vec()),
        CellValue::Bytes(bytes) => Value::Bytes(bytes.to_vec()),
    }
}

fn classify_mysql_type(sql_type: &str) -> ValueClass {
    let lower = sql_type.trim().to_ascii_lowercase();
    if lower.starts_with("tinyint(1)") || lower.starts_with("bool") {
        ValueClass::Bool
    } else if lower.contains("int") {
        ValueClass::Integer
    } else if lower.starts_with("decimal") || lower.starts_with("numeric") {
        ValueClass::Decimal
    } else if lower.starts_with("float") || lower.starts_with("double") {
        ValueClass::Float
    } else if lower.contains("json") {
        ValueClass::Json
    } else if lower.contains("date") || lower.contains("time") || lower.contains("year") {
        ValueClass::Temporal
    } else if lower.contains("char") || lower.contains("text") || lower.starts_with("enum") {
        ValueClass::Text
    } else {
        ValueClass::Other
    }
}

fn table_kind_label(raw: &str) -> &'static str {
    match raw {
        "VIEW" => "view",
        "SYSTEM VIEW" => "system view",
        _ => "table",
    }
}

async fn connect_raw(opts: mysql_async::Opts) -> Result<Conn, mysql_async::Error> {
    match tokio::time::timeout(CONNECT_TIMEOUT, Conn::new(opts)).await {
        Ok(result) => result,
        Err(_) => Err(mysql_async::Error::Io(mysql_async::IoError::Io(
            std::io::Error::new(std::io::ErrorKind::TimedOut, "MySQL connection timed out"),
        ))),
    }
}

async fn connect_endpoint(endpoint: &MySqlEndpoint) -> CoreResult<Conn> {
    if endpoint.tls != TlsMode::Disable {
        ensure_ring_provider();
    }
    match endpoint.tls {
        TlsMode::Disable => connect_raw(endpoint.opts(false, false)?)
            .await
            .map_err(map_mysql_error),
        TlsMode::VerifyFull => connect_raw(endpoint.opts(true, true)?)
            .await
            .map_err(map_mysql_error),
        TlsMode::Require => connect_raw(endpoint.opts(true, false)?)
            .await
            .map_err(map_mysql_error),
        TlsMode::Prefer => match connect_raw(endpoint.opts(true, false)?).await {
            Ok(conn) => Ok(conn),
            Err(mysql_async::Error::Driver(
                mysql_async::DriverError::NoClientSslFlagFromServer,
            )) => connect_raw(endpoint.opts(false, false)?)
                .await
                .map_err(map_mysql_error),
            Err(err) => Err(map_mysql_error(err)),
        },
    }
}

struct Shared {
    id: Uuid,
    read_only: bool,
    endpoint: MySqlEndpoint,
    meta: Mutex<Option<Conn>>,
}

/// Live MySQL / MariaDB connection provider.
pub struct MySqlProvider {
    shared: Arc<Shared>,
    exec: Mutex<Option<Conn>>,
}

impl MySqlProvider {
    /// Connects to a MySQL / MariaDB endpoint eagerly to verify credentials and transport.
    pub async fn connect(id: Uuid, endpoint: MySqlEndpoint, read_only: bool) -> CoreResult<Self> {
        let conn = connect_endpoint(&endpoint).await?;
        let shared = Arc::new(Shared {
            id,
            read_only,
            endpoint,
            meta: Mutex::new(Some(conn)),
        });
        Ok(Self {
            shared,
            exec: Mutex::new(None),
        })
    }

    async fn meta_conn(&self) -> CoreResult<MutexGuard<'_, Option<Conn>>> {
        let mut guard = self.shared.meta.lock().await;
        if guard.is_none() {
            *guard = Some(connect_endpoint(&self.shared.endpoint).await?);
        }
        Ok(guard)
    }

    async fn exec_conn(&self) -> CoreResult<MutexGuard<'_, Option<Conn>>> {
        let mut guard = self.exec.lock().await;
        if guard.is_none() {
            *guard = Some(connect_endpoint(&self.shared.endpoint).await?);
        }
        Ok(guard)
    }

    fn default_schema(&self) -> Option<&str> {
        self.shared.endpoint.database.as_deref()
    }

    async fn resolve_schema_and_table(&self, raw: &str) -> CoreResult<(String, String)> {
        let parts = parse_object_name(raw, Dialect::MySql)
            .ok_or_else(|| CoreError::Query(format!("Invalid MySQL object name: {raw}")))?;
        match parts.as_slice() {
            [table] => {
                let schema = match self.default_schema() {
                    Some(db) => db.to_string(),
                    None => {
                        let mut guard = self.meta_conn().await?;
                        let conn = guard.as_mut().expect("meta connection initialized");
                        let db: Option<String> = tokio::time::timeout(
                            META_TIMEOUT,
                            conn.query_first("SELECT DATABASE()"),
                        )
                        .await
                        .map_err(|_| CoreError::Timeout)?
                        .map_err(map_mysql_error)?;
                        db.unwrap_or_default()
                    }
                };
                if schema.is_empty() {
                    return Err(CoreError::Query(
                        "No default database selected; qualify the table name as db.table"
                            .to_string(),
                    ));
                }
                Ok((schema, table.clone()))
            }
            [schema, table] => Ok((schema.clone(), table.clone())),
            _ => Err(CoreError::Query(format!(
                "Unsupported MySQL object name: {raw}"
            ))),
        }
    }
}

async fn resolve_editability(
    provider: &MySqlProvider,
    sql: &str,
    result_columns: &[ColumnMeta],
    read_only: bool,
) -> Editability {
    if read_only {
        return Editability::Unavailable("Connection is read-only".to_string());
    }
    let parsed = match parse_single_table_query(sql, Dialect::MySql) {
        Ok(parsed) => parsed,
        Err(reason) => return Editability::Unavailable(reason),
    };
    if !parsed.plain_projection {
        return Editability::Unavailable("Query contains computed expressions".to_string());
    }
    let schema = match parsed.table.schema.clone() {
        Some(schema) => schema,
        None => match provider.default_schema() {
            Some(db) => db.to_string(),
            None => return Editability::Unavailable("No default database selected".to_string()),
        },
    };
    let table = parsed.table.table.clone();

    let rows_res: CoreResult<Vec<Row>> = async {
        let mut guard = provider.meta_conn().await?;
        let conn = guard.as_mut().expect("meta connection initialized");
        tokio::time::timeout(
            META_TIMEOUT,
            conn.exec(
                "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY \
                 FROM information_schema.COLUMNS \
                 WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                 ORDER BY ORDINAL_POSITION",
                (&schema, &table),
            ),
        )
        .await
        .map_err(|_| CoreError::Timeout)?
        .map_err(map_mysql_error)
    }
    .await;

    let Ok(rows) = rows_res else {
        return Editability::Unavailable("Could not read table metadata".to_string());
    };
    let raw_cols: Vec<(String, String, bool, bool)> = rows
        .into_iter()
        .map(|row| {
            let name: String = row.get(0).unwrap_or_default();
            let col_type: String = row.get(1).unwrap_or_default();
            let nullable: String = row.get(2).unwrap_or_default();
            let key: String = row.get(3).unwrap_or_default();
            (name, col_type, nullable == "YES", key == "PRI")
        })
        .collect();

    let pk_cols: Vec<String> = raw_cols
        .iter()
        .filter(|(_, _, _, is_pk)| *is_pk)
        .map(|(name, _, _, _)| name.clone())
        .collect();
    if pk_cols.is_empty() {
        return Editability::Unavailable("Table has no primary key".to_string());
    }

    let mut columns = Vec::with_capacity(result_columns.len());
    for meta in result_columns {
        if let Some((name, sql_type, nullable, is_pk)) = raw_cols
            .iter()
            .find(|(col_name, _, _, _)| col_name.eq_ignore_ascii_case(&meta.name))
        {
            columns.push(Some(EditColumn {
                name: name.clone(),
                sql_type: sql_type.clone(),
                class: classify_mysql_type(sql_type),
                nullable: *nullable,
                editable: if *is_pk {
                    Err("Primary key columns cannot be edited inline".to_string())
                } else {
                    Ok(())
                },
                comparable: true,
            }));
        } else {
            columns.push(None);
        }
    }

    let mut key_indices = Vec::with_capacity(pk_cols.len());
    for pk_name in &pk_cols {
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
        dialect: Dialect::MySql,
        database: None,
        schema,
        table,
        columns,
        key: key_indices,
    }))
}

#[async_trait]
impl ConnectionProvider for MySqlProvider {
    fn id(&self) -> Uuid {
        self.shared.id
    }

    fn kind(&self) -> ServiceKind {
        ServiceKind::MySql
    }

    fn read_only(&self) -> bool {
        self.shared.read_only
    }

    async fn test_connection(&self) -> CoreResult<()> {
        let mut guard = self.meta_conn().await?;
        let conn = guard.as_mut().expect("meta connection initialized");
        let _: Option<i64> = tokio::time::timeout(META_TIMEOUT, conn.query_first("SELECT 1"))
            .await
            .map_err(|_| CoreError::Timeout)?
            .map_err(map_mysql_error)?;
        Ok(())
    }

    async fn disconnect(&self) -> CoreResult<()> {
        if let Some(conn) = self.exec.lock().await.take() {
            let _ = conn.disconnect().await;
        }
        if let Some(conn) = self.shared.meta.lock().await.take() {
            let _ = conn.disconnect().await;
        }
        Ok(())
    }

    fn as_sql(self: Arc<Self>) -> Option<Arc<dyn SqlProvider>> {
        Some(self)
    }
}

#[async_trait]
impl SqlProvider for MySqlProvider {
    async fn list_databases(&self) -> CoreResult<Vec<String>> {
        let mut guard = self.meta_conn().await?;
        let conn = guard.as_mut().expect("meta connection initialized");
        let dbs: Vec<String> = tokio::time::timeout(META_TIMEOUT, conn.query("SHOW DATABASES"))
            .await
            .map_err(|_| CoreError::Timeout)?
            .map_err(map_mysql_error)?;
        Ok(dbs)
    }

    fn open_session(self: Arc<Self>) -> Option<Arc<dyn SqlProvider>> {
        Some(Arc::new(Self {
            shared: Arc::clone(&self.shared),
            exec: Mutex::new(None),
        }))
    }

    async fn list_tables(&self, schema: Option<&str>) -> CoreResult<Vec<TableRef>> {
        let schema = match schema {
            Some(name) => Some(name.to_string()),
            None => self.default_schema().map(str::to_string),
        };
        let mut guard = self.meta_conn().await?;
        let conn = guard.as_mut().expect("meta connection initialized");
        let rows: Vec<Row> = tokio::time::timeout(META_TIMEOUT, async {
            match schema {
                Some(db) => {
                    conn.exec(
                        "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE, TABLE_ROWS \
                         FROM information_schema.TABLES \
                         WHERE TABLE_SCHEMA = ? \
                         ORDER BY TABLE_TYPE, TABLE_NAME",
                        (db,),
                    )
                    .await
                }
                None => {
                    conn.query(
                        "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE, TABLE_ROWS \
                         FROM information_schema.TABLES \
                         WHERE TABLE_SCHEMA NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') \
                         ORDER BY TABLE_SCHEMA, TABLE_TYPE, TABLE_NAME",
                    )
                    .await
                }
            }
        })
        .await
        .map_err(|_| CoreError::Timeout)?
        .map_err(map_mysql_error)?;

        Ok(rows
            .into_iter()
            .map(|row| TableRef {
                schema: row.get(0),
                name: row.get(1).unwrap_or_default(),
                kind: table_kind_label(&row.get::<String, _>(2).unwrap_or_default()).to_string(),
                row_estimate: row.get::<Option<u64>, _>(3).flatten(),
            })
            .collect())
    }

    async fn describe_table(&self, table: &TableRef) -> CoreResult<Vec<ColumnMeta>> {
        let schema = table
            .schema
            .clone()
            .or_else(|| self.default_schema().map(str::to_string))
            .ok_or_else(|| CoreError::Query("Table schema/database is required".into()))?;
        let name = table.name.clone();
        let mut guard = self.meta_conn().await?;
        let conn = guard.as_mut().expect("meta connection initialized");
        let rows: Vec<Row> = tokio::time::timeout(
            META_TIMEOUT,
            conn.exec(
                "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE \
                 FROM information_schema.COLUMNS \
                 WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                 ORDER BY ORDINAL_POSITION",
                (schema, name),
            ),
        )
        .await
        .map_err(|_| CoreError::Timeout)?
        .map_err(map_mysql_error)?;

        Ok(rows
            .into_iter()
            .map(|row| ColumnMeta {
                name: row.get(0).unwrap_or_default(),
                type_name: row.get(1),
                nullable: Some(row.get::<String, _>(2).unwrap_or_default() == "YES"),
            })
            .collect())
    }

    async fn describe_object(&self, name: &str) -> CoreResult<ObjectDetails> {
        let (schema, table) = self.resolve_schema_and_table(name).await?;
        let mut guard = self.meta_conn().await?;
        let conn = guard.as_mut().expect("meta connection initialized");
        let work = async {
            let header: Option<(String, Option<u64>)> = conn
                .exec_first(
                    "SELECT TABLE_TYPE, TABLE_ROWS FROM information_schema.TABLES \
                     WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
                    (&schema, &table),
                )
                .await
                .map_err(map_mysql_error)?;
            let Some((raw_kind, row_estimate)) = header else {
                return Err(CoreError::Query(format!(
                    "Object not found: {schema}.{table}"
                )));
            };

            let col_rows: Vec<Row> = conn
                .exec(
                    "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, EXTRA, COLUMN_KEY \
                     FROM information_schema.COLUMNS \
                     WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                     ORDER BY ORDINAL_POSITION",
                    (&schema, &table),
                )
                .await
                .map_err(map_mysql_error)?;
            let columns = col_rows
                .into_iter()
                .map(|row| ObjectColumn {
                    name: row.get(0).unwrap_or_default(),
                    sql_type: row.get(1).unwrap_or_default(),
                    nullable: row.get::<String, _>(2).unwrap_or_default() == "YES",
                    default: row.get::<Option<String>, _>(3).flatten(),
                    identity: row
                        .get::<String, _>(4)
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains("auto_increment"),
                    is_pk: row.get::<String, _>(5).unwrap_or_default() == "PRI",
                })
                .collect();

            let idx_rows: Vec<Row> = conn
                .exec(
                    "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, SEQ_IN_INDEX \
                     FROM information_schema.STATISTICS \
                     WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                     ORDER BY INDEX_NAME, SEQ_IN_INDEX",
                    (&schema, &table),
                )
                .await
                .map_err(map_mysql_error)?;
            let mut idx_map: BTreeMap<String, (bool, Vec<String>)> = BTreeMap::new();
            for row in idx_rows {
                let idx_name: String = row.get(0).unwrap_or_default();
                let non_unique: u64 = row.get(1).unwrap_or(1);
                let col_name: String = row.get(2).unwrap_or_default();
                let entry = idx_map
                    .entry(idx_name)
                    .or_insert((non_unique == 0, Vec::new()));
                entry.1.push(col_name);
            }
            let indexes = idx_map
                .into_iter()
                .map(|(name, (unique, columns))| ObjectIndex {
                    primary: name == "PRIMARY",
                    name,
                    unique,
                    columns,
                    included: Vec::new(),
                })
                .collect();

            let fk_rows: Vec<Row> = conn
                .exec(
                    "SELECT CONSTRAINT_NAME, TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, \
                            REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                     FROM information_schema.KEY_COLUMN_USAGE \
                     WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                       AND REFERENCED_TABLE_NAME IS NOT NULL \
                     ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
                    (&schema, &table),
                )
                .await
                .map_err(map_mysql_error)?;
            let foreign_keys = group_foreign_keys(fk_rows);

            let ref_rows: Vec<Row> = conn
                .exec(
                    "SELECT CONSTRAINT_NAME, TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, \
                            REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                     FROM information_schema.KEY_COLUMN_USAGE \
                     WHERE REFERENCED_TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME = ? \
                     ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
                    (&schema, &table),
                )
                .await
                .map_err(map_mysql_error)?;
            let referenced_by = group_foreign_keys(ref_rows);

            let trigger_rows: Vec<Row> = conn
                .exec(
                    "SELECT TRIGGER_NAME, ACTION_TIMING, EVENT_MANIPULATION \
                     FROM information_schema.TRIGGERS \
                     WHERE EVENT_OBJECT_SCHEMA = ? AND EVENT_OBJECT_TABLE = ? \
                     ORDER BY TRIGGER_NAME",
                    (&schema, &table),
                )
                .await
                .map_err(map_mysql_error)?;
            let mut trig_map: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
            for row in trigger_rows {
                let trig_name: String = row.get(0).unwrap_or_default();
                let timing: String = row.get(1).unwrap_or_default();
                let event: String = row.get(2).unwrap_or_default();
                let entry = trig_map.entry(trig_name).or_insert((timing, Vec::new()));
                if !entry.1.contains(&event) {
                    entry.1.push(event);
                }
            }
            let triggers = trig_map
                .into_iter()
                .map(|(name, (timing, events))| TriggerInfo {
                    name,
                    timing,
                    events,
                    enabled: true,
                })
                .collect();

            Ok(ObjectDetails {
                schema,
                name: table,
                kind: table_kind_label(&raw_kind).to_string(),
                columns,
                indexes,
                foreign_keys,
                referenced_by,
                row_estimate,
                triggers,
            })
        };

        tokio::time::timeout(META_TIMEOUT, work)
            .await
            .map_err(|_| CoreError::Timeout)?
    }

    async fn load_diagram(&self, scope: DiagramScope) -> CoreResult<DiagramSchema> {
        let target_schema = match &scope {
            DiagramScope::Schema(schema) => Some(schema.clone()),
            DiagramScope::Table(id) if !id.schema.is_empty() => Some(id.schema.clone()),
            _ => self.default_schema().map(str::to_string),
        };
        let Some(schema) = target_schema else {
            return Err(CoreError::Query(
                "Select a database before opening an ER diagram".to_string(),
            ));
        };

        let mut guard = self.meta_conn().await?;
        let conn = guard.as_mut().expect("meta connection initialized");
        let work = async {
            let table_names: Vec<String> = conn
                .exec(
                    "SELECT TABLE_NAME FROM information_schema.TABLES \
                     WHERE TABLE_SCHEMA = ? AND TABLE_TYPE = 'BASE TABLE' \
                     ORDER BY TABLE_NAME",
                    (&schema,),
                )
                .await
                .map_err(map_mysql_error)?;
            let fk_rows: Vec<Row> = conn
                .exec(
                    "SELECT CONSTRAINT_NAME, TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, \
                            REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                     FROM information_schema.KEY_COLUMN_USAGE \
                     WHERE TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME IS NOT NULL \
                     ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
                    (&schema,),
                )
                .await
                .map_err(map_mysql_error)?;
            let all_fks = group_foreign_keys(fk_rows);

            let mut selected: BTreeSet<TableId> = BTreeSet::new();
            match scope {
                DiagramScope::Database | DiagramScope::Schema(_) => {
                    for name in table_names {
                        selected.insert(TableId {
                            schema: schema.clone(),
                            name,
                        });
                    }
                }
                DiagramScope::Table(root) => {
                    let root = TableId {
                        schema: if root.schema.is_empty() {
                            schema.clone()
                        } else {
                            root.schema
                        },
                        name: root.name,
                    };
                    selected.insert(root.clone());
                    for fk in &all_fks {
                        let from = TableId {
                            schema: fk.schema.clone(),
                            name: fk.table.clone(),
                        };
                        let to = TableId {
                            schema: fk.ref_schema.clone(),
                            name: fk.ref_table.clone(),
                        };
                        if from == root {
                            selected.insert(to);
                        } else if to == root {
                            selected.insert(from);
                        }
                    }
                }
                DiagramScope::Tables(ids) => {
                    for id in ids {
                        selected.insert(TableId {
                            schema: if id.schema.is_empty() {
                                schema.clone()
                            } else {
                                id.schema
                            },
                            name: id.name,
                        });
                    }
                }
            }

            let truncated = selected.len() > MAX_DIAGRAM_TABLES;
            let included: BTreeSet<TableId> =
                selected.into_iter().take(MAX_DIAGRAM_TABLES).collect();
            let relations: Vec<DiagramRelation> = all_fks
                .into_iter()
                .filter_map(|fk| {
                    let from_table = TableId {
                        schema: fk.schema,
                        name: fk.table,
                    };
                    let to_table = TableId {
                        schema: fk.ref_schema,
                        name: fk.ref_table,
                    };
                    if included.contains(&from_table) && included.contains(&to_table) {
                        Some(DiagramRelation {
                            name: fk.name,
                            from_table,
                            from_columns: fk.columns,
                            to_table,
                            to_columns: fk.ref_columns,
                        })
                    } else {
                        None
                    }
                })
                .collect();

            let mut fk_cols: BTreeMap<TableId, BTreeSet<String>> = BTreeMap::new();
            for rel in &relations {
                let set = fk_cols.entry(rel.from_table.clone()).or_default();
                for col in &rel.from_columns {
                    set.insert(col.clone());
                }
            }

            let col_rows: Vec<Row> = conn
                .exec(
                    "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY \
                     FROM information_schema.COLUMNS \
                     WHERE TABLE_SCHEMA = ? \
                     ORDER BY TABLE_NAME, ORDINAL_POSITION",
                    (&schema,),
                )
                .await
                .map_err(map_mysql_error)?;
            let mut cols_by_table: BTreeMap<String, Vec<DiagramColumn>> = BTreeMap::new();
            for row in col_rows {
                let table_name: String = row.get(0).unwrap_or_default();
                let id = TableId {
                    schema: schema.clone(),
                    name: table_name.clone(),
                };
                if !included.contains(&id) {
                    continue;
                }
                let col_name: String = row.get(1).unwrap_or_default();
                let is_fk = fk_cols.get(&id).is_some_and(|set| set.contains(&col_name));
                cols_by_table
                    .entry(table_name)
                    .or_default()
                    .push(DiagramColumn {
                        name: col_name,
                        sql_type: row.get(2).unwrap_or_default(),
                        nullable: row.get::<String, _>(3).unwrap_or_default() == "YES",
                        is_pk: row.get::<String, _>(4).unwrap_or_default() == "PRI",
                        is_fk,
                    });
            }

            let tables = included
                .into_iter()
                .map(|id| {
                    let columns = cols_by_table.remove(&id.name).unwrap_or_default();
                    DiagramTable { id, columns }
                })
                .collect();

            Ok(DiagramSchema {
                tables,
                relations,
                truncated,
            })
        };

        tokio::time::timeout(META_TIMEOUT, work)
            .await
            .map_err(|_| CoreError::Timeout)?
    }

    async fn execute(&self, request: QueryRequest) -> CoreResult<TabularResult> {
        let read_only =
            prism_core::enforce_dialect(&request, self.shared.read_only, Dialect::MySql)?;
        let max_rows = request
            .max_rows
            .unwrap_or(DEFAULT_MAX_ROWS)
            .clamp(1, MAX_ROWS_LIMIT);
        let cancel = request.cancel.clone();
        let timeout = request.timeout;

        let run = async {
            let mut guard = self.exec_conn().await?;
            let conn = guard.as_mut().expect("exec connection initialized");

            if read_only {
                let _ = conn.query_drop("START TRANSACTION READ ONLY").await;
            }

            let query_result: CoreResult<TabularResult> = async {
                let params = if request.params.is_empty() {
                    Params::Empty
                } else {
                    Params::Positional(request.params.iter().map(cell_to_value).collect())
                };
                let mut result = conn
                    .exec_iter(request.sql.as_str(), params)
                    .await
                    .map_err(map_mysql_error)?;
                let columns: Vec<ColumnMeta> = result
                    .columns()
                    .as_ref()
                    .map(|cols| {
                        cols.iter()
                            .map(|col| ColumnMeta {
                                name: col.name_str().into_owned(),
                                type_name: Some(format!("{:?}", col.column_type())),
                                nullable: None,
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                if columns.is_empty() {
                    let affected = result.affected_rows();
                    result.drop_result().await.map_err(map_mysql_error)?;
                    return Ok(TabularResult {
                        rows_affected: Some(affected),
                        ..TabularResult::default()
                    });
                }

                let mut rows = Vec::new();
                let mut truncated = false;
                while let Some(row) = result.next().await.map_err(map_mysql_error)? {
                    if rows.len() >= max_rows {
                        truncated = true;
                        break;
                    }
                    let values = (0..columns.len())
                        .map(|index| {
                            value_to_cell(row.as_ref(index).cloned().unwrap_or(Value::NULL))
                        })
                        .collect();
                    rows.push(values);
                }
                result.drop_result().await.map_err(map_mysql_error)?;
                Ok(TabularResult {
                    columns,
                    rows,
                    rows_affected: None,
                    truncated,
                    editability: Editability::Unknown,
                })
            }
            .await;

            if read_only {
                let _ = conn.query_drop("ROLLBACK").await;
            }

            query_result
        };

        let mut result = match (timeout, cancel) {
            (Some(duration), Some(token)) => tokio::select! {
                _ = token.cancelled() => return Err(CoreError::Cancelled),
                res = tokio::time::timeout(duration, run) => res.map_err(|_| CoreError::Timeout)??,
            },
            (Some(duration), None) => tokio::time::timeout(duration, run)
                .await
                .map_err(|_| CoreError::Timeout)??,
            (None, Some(token)) => tokio::select! {
                _ = token.cancelled() => return Err(CoreError::Cancelled),
                res = run => res?,
            },
            (None, None) => run.await?,
        };

        if request.resolve_edit_target && !result.columns.is_empty() {
            result.editability =
                resolve_editability(self, &request.sql, &result.columns, read_only).await;
        }
        Ok(result)
    }

    async fn explain(&self, req: ExplainRequest) -> CoreResult<ExecutionPlan> {
        let effective_ro = req.effective_read_only(self.shared.read_only);
        ensure_explainable(&req.sql, req.mode, effective_ro, Dialect::MySql)?;
        let explain_sql = match req.mode {
            ExplainMode::Estimated => format!("EXPLAIN FORMAT=JSON {}", req.sql),
            ExplainMode::Actual => format!("EXPLAIN ANALYZE {}", req.sql),
        };
        let mut guard = self.exec_conn().await?;
        let conn = guard.as_mut().expect("exec connection initialized");
        let raw: Option<String> = conn
            .query_first(explain_sql)
            .await
            .map_err(map_mysql_error)?;
        Ok(raw_only_plan(
            raw.unwrap_or_default(),
            PlanFormat::Json,
            Dialect::MySql,
            req.mode,
            "MySQL / MariaDB execution plans are displayed as raw JSON/text.".to_string(),
        ))
    }

    fn preview_sql(&self, table: &TableRef, limit: usize) -> String {
        select_preview_dialect(table, limit, Dialect::MySql)
    }

    async fn apply_edits(&self, batch: EditBatch) -> CoreResult<EditOutcome> {
        ensure_writable(self.shared.read_only || batch.read_only)?;
        validate_batch(&batch)?;
        let mut guard = self.exec_conn().await?;
        let conn = guard.as_mut().expect("exec connection initialized");
        conn.query_drop("START TRANSACTION")
            .await
            .map_err(map_mysql_error)?;

        let outcome = async {
            let mut read_back = Vec::with_capacity(batch.rows.len());
            for (row_index, row) in batch.rows.iter().enumerate() {
                let statement = build_update(&batch.target, row)?;
                let (sql, params) = statement.parameterized();
                let mysql_params: Vec<Value> = params.iter().map(cell_to_value).collect();
                let result = conn
                    .exec_iter(sql, Params::Positional(mysql_params))
                    .await
                    .map_err(map_mysql_error)?;
                let matched = result.affected_rows();
                result.drop_result().await.map_err(map_mysql_error)?;
                if matched != 1 {
                    return Err(CoreError::EditConflict {
                        row: row_index + 1,
                        matched,
                    });
                }
                let values = row
                    .cells
                    .iter()
                    .map(|cell| match &cell.new {
                        EditValue::Null => CellValue::Null,
                        EditValue::Text(text) => CellValue::Text(Arc::clone(text)),
                    })
                    .collect();
                read_back.push(values);
            }
            Ok(EditOutcome { rows: read_back })
        }
        .await;

        match outcome {
            Ok(result) => {
                conn.query_drop("COMMIT").await.map_err(map_mysql_error)?;
                Ok(result)
            }
            Err(err) => {
                let _ = conn.query_drop("ROLLBACK").await;
                Err(err)
            }
        }
    }

    async fn list_routines(&self, schema: Option<&str>) -> CoreResult<Vec<RoutineRef>> {
        let schema = schema
            .map(str::to_string)
            .or_else(|| self.default_schema().map(str::to_string));
        let Some(db) = schema else {
            return Ok(Vec::new());
        };
        let mut guard = self.meta_conn().await?;
        let conn = guard.as_mut().expect("meta connection initialized");
        let rows: Vec<Row> = tokio::time::timeout(
            META_TIMEOUT,
            conn.exec(
                "SELECT ROUTINE_SCHEMA, ROUTINE_NAME, ROUTINE_TYPE, DTD_IDENTIFIER \
                 FROM information_schema.ROUTINES \
                 WHERE ROUTINE_SCHEMA = ? \
                 ORDER BY ROUTINE_TYPE, ROUTINE_NAME",
                (db,),
            ),
        )
        .await
        .map_err(|_| CoreError::Timeout)?
        .map_err(map_mysql_error)?;
        Ok(rows
            .into_iter()
            .map(|row| RoutineRef {
                schema: row.get(0),
                name: row.get(1).unwrap_or_default(),
                kind: if row
                    .get::<String, _>(2)
                    .unwrap_or_default()
                    .eq_ignore_ascii_case("PROCEDURE")
                {
                    RoutineKind::Procedure
                } else {
                    RoutineKind::Function
                },
                arguments: None,
                return_type: row.get::<Option<String>, _>(3).flatten(),
            })
            .collect())
    }
}

fn group_foreign_keys(rows: Vec<Row>) -> Vec<ForeignKey> {
    let mut grouped: BTreeMap<(String, String, String), ForeignKey> = BTreeMap::new();
    for row in rows {
        let name: String = row.get(0).unwrap_or_default();
        let schema: String = row.get(1).unwrap_or_default();
        let table: String = row.get(2).unwrap_or_default();
        let col: String = row.get(3).unwrap_or_default();
        let ref_schema: String = row.get(4).unwrap_or_default();
        let ref_table: String = row.get(5).unwrap_or_default();
        let ref_col: String = row.get(6).unwrap_or_default();

        let entry = grouped
            .entry((schema.clone(), table.clone(), name.clone()))
            .or_insert_with(|| ForeignKey {
                name,
                schema,
                table,
                columns: Vec::new(),
                ref_schema,
                ref_table,
                ref_columns: Vec::new(),
            });
        entry.columns.push(col);
        entry.ref_columns.push(ref_col);
    }
    grouped.into_values().collect()
}

/// [`ProviderFactory`] for MySQL / MariaDB.
pub struct MySqlProviderFactory;

#[async_trait]
impl ProviderFactory for MySqlProviderFactory {
    fn kind(&self) -> ServiceKind {
        ServiceKind::MySql
    }

    async fn connect(
        &self,
        profile: &ConnectionProfile,
        secrets: Arc<dyn SecretStore>,
    ) -> CoreResult<Arc<dyn ConnectionProvider>> {
        let endpoint = MySqlEndpoint::from_profile(profile, secrets.as_ref())?;
        let provider = MySqlProvider::connect(profile.id, endpoint, profile.read_only).await?;
        Ok(Arc::new(provider))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_decoding_handles_scalar_and_temporal_values() {
        assert_eq!(value_to_cell(Value::NULL), CellValue::Null);
        assert_eq!(value_to_cell(Value::Int(-7)), CellValue::Int(-7));
        assert_eq!(value_to_cell(Value::UInt(42)), CellValue::Int(42));
        assert_eq!(
            value_to_cell(Value::Date(2026, 12, 29, 0, 0, 0, 0)),
            CellValue::text("2026-12-29")
        );
        assert_eq!(
            value_to_cell(Value::Bytes(b"hello".to_vec())),
            CellValue::text("hello")
        );
        assert_eq!(
            value_to_cell(Value::Time(true, 1, 2, 3, 4, 0)),
            CellValue::text("-26:03:04")
        );
    }

    #[test]
    fn mysql_type_classification_matches_common_types() {
        assert_eq!(classify_mysql_type("tinyint(1)"), ValueClass::Bool);
        assert_eq!(classify_mysql_type("bigint unsigned"), ValueClass::Integer);
        assert_eq!(classify_mysql_type("decimal(10,2)"), ValueClass::Decimal);
        assert_eq!(classify_mysql_type("varchar(255)"), ValueClass::Text);
        assert_eq!(classify_mysql_type("datetime(6)"), ValueClass::Temporal);
        assert_eq!(classify_mysql_type("json"), ValueClass::Json);
    }
}
