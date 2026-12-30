//! Bounded pure-Rust CSV import preview, conservative type inference, and review-only DDL builder.
//!
//! Previews never execute SQL and never read an unbounded CSV file into memory: at most
//! [`MAX_CSV_PREVIEW_BYTES`], [`MAX_CSV_SAMPLE_ROWS`] data rows, and [`MAX_CSV_COLUMNS`] columns
//! are inspected.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::error::{CoreError, CoreResult};
use crate::sql_guard::Dialect;
use crate::sql_util::{quote_ident, quote_mysql_ident, quote_tsql_ident};

/// Maximum UTF-8 bytes read from a CSV input during preview (`2 MiB`).
pub const MAX_CSV_PREVIEW_BYTES: usize = 2 * 1024 * 1024;

/// Maximum number of sample data rows parsed during preview.
pub const MAX_CSV_SAMPLE_ROWS: usize = 200;

/// Maximum number of columns parsed during preview.
pub const MAX_CSV_COLUMNS: usize = 256;

/// Conservative SQL column type inferred from CSV sample values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InferredSqlType {
    /// Strict `true`/`false` boolean values.
    Boolean,
    /// Signed 64-bit integer without leading zeros.
    BigInt,
    /// Floating-point value using scientific notation.
    Double,
    /// Exact base-10 decimal value (or mixed `BigInt` + `Decimal`).
    Decimal,
    /// Strict ISO-8601 date (`YYYY-MM-DD`).
    Date,
    /// Strict ISO-8601 timestamp (`YYYY-MM-DD[T ]HH:MM...`).
    Timestamp,
    /// Safe text fallback.
    Text,
}

impl InferredSqlType {
    /// Human-readable label shown in the preview UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::Boolean => "BOOLEAN",
            Self::BigInt => "BIGINT",
            Self::Double => "DOUBLE",
            Self::Decimal => "DECIMAL",
            Self::Date => "DATE",
            Self::Timestamp => "TIMESTAMP",
            Self::Text => "TEXT",
        }
    }

    /// Maps the inferred type to a dialect-appropriate SQL column type definition.
    pub fn sql_type_for(self, dialect: Dialect) -> &'static str {
        match (dialect, self) {
            (Dialect::Postgres, Self::Boolean) => "BOOLEAN",
            (Dialect::Postgres, Self::BigInt) => "BIGINT",
            (Dialect::Postgres, Self::Double) => "DOUBLE PRECISION",
            (Dialect::Postgres, Self::Decimal) => "NUMERIC",
            (Dialect::Postgres, Self::Date) => "DATE",
            (Dialect::Postgres, Self::Timestamp) => "TIMESTAMPTZ",
            (Dialect::Postgres, Self::Text) => "TEXT",

            (Dialect::MySql, Self::Boolean) => "BOOLEAN",
            (Dialect::MySql, Self::BigInt) => "BIGINT",
            (Dialect::MySql, Self::Double) => "DOUBLE",
            (Dialect::MySql, Self::Decimal) => "DECIMAL(38, 10)",
            (Dialect::MySql, Self::Date) => "DATE",
            (Dialect::MySql, Self::Timestamp) => "DATETIME",
            (Dialect::MySql, Self::Text) => "TEXT",

            (Dialect::Sqlite, Self::Boolean) => "INTEGER",
            (Dialect::Sqlite, Self::BigInt) => "INTEGER",
            (Dialect::Sqlite, Self::Double) => "REAL",
            (Dialect::Sqlite, Self::Decimal) => "NUMERIC",
            (Dialect::Sqlite, Self::Date) => "TEXT",
            (Dialect::Sqlite, Self::Timestamp) => "TEXT",
            (Dialect::Sqlite, Self::Text) => "TEXT",

            (Dialect::TSql, Self::Boolean) => "BIT",
            (Dialect::TSql, Self::BigInt) => "BIGINT",
            (Dialect::TSql, Self::Double) => "FLOAT",
            (Dialect::TSql, Self::Decimal) => "DECIMAL(38, 10)",
            (Dialect::TSql, Self::Date) => "DATE",
            (Dialect::TSql, Self::Timestamp) => "DATETIME2",
            (Dialect::TSql, Self::Text) => "NVARCHAR(MAX)",
        }
    }
}

/// Column metadata inferred from the CSV header and sample rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferredColumn {
    /// Header text from the CSV file (with control characters stripped).
    pub original_header: String,
    /// Normalized, unique SQL column identifier.
    pub column_name: String,
    /// Conservative inferred SQL type.
    pub sql_type: InferredSqlType,
    /// Whether any empty cell (or zero sample rows) was observed.
    pub nullable: bool,
    /// Optional inference warning (mixed types, duplicate/empty header, etc.).
    pub warning: Option<String>,
}

/// Structured, review-only preview returned for a CSV import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvImportPreview {
    /// Normalized unique headers aligned with each sample row.
    pub headers: Vec<String>,
    /// Sample data rows parsed within the preview limits.
    pub sample_rows: Vec<Vec<String>>,
    /// Inferred column definitions.
    pub inferred_columns: Vec<InferredColumn>,
    /// Dialect-quoted `CREATE TABLE` DDL (review-only; never auto-executed).
    pub create_table_ddl: String,
    /// Non-fatal warnings encountered while parsing or inferring types.
    pub warnings: Vec<String>,
    /// Whether input bytes, rows, or columns exceeded preview limits.
    pub truncated: bool,
    /// Number of bytes inspected from the input.
    pub bytes_read: usize,
    /// Delimiter byte used for parsing (`,`, `;`, or `\t`).
    pub delimiter: u8,
}

/// Reads at most [`MAX_CSV_PREVIEW_BYTES`] from `path` and produces a review-only preview.
pub fn preview_csv_file(
    path: &Path,
    table_name: &str,
    dialect: Dialect,
    delimiter: Option<u8>,
) -> CoreResult<CsvImportPreview> {
    let file = File::open(path).map_err(|err| {
        CoreError::InvalidConfig(format!("could not open CSV file {}: {err}", path.display()))
    })?;
    preview_csv_from_reader(file, table_name, dialect, delimiter)
}

/// Reads at most [`MAX_CSV_PREVIEW_BYTES`] from `reader` and produces a review-only preview.
pub fn preview_csv_from_reader<R: Read>(
    reader: R,
    table_name: &str,
    dialect: Dialect,
    delimiter: Option<u8>,
) -> CoreResult<CsvImportPreview> {
    let mut raw = Vec::new();
    reader
        .take((MAX_CSV_PREVIEW_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|err| CoreError::InvalidConfig(format!("could not read CSV input: {err}")))?;

    let mut truncated = false;
    let mut warnings = Vec::new();
    if raw.len() > MAX_CSV_PREVIEW_BYTES {
        raw.truncate(MAX_CSV_PREVIEW_BYTES);
        truncated = true;
        warnings.push(format!(
            "Preview truncated to first {} MiB of input.",
            MAX_CSV_PREVIEW_BYTES / (1024 * 1024)
        ));
    }

    let bytes_read = raw.len();
    let content = match String::from_utf8(raw) {
        Ok(text) => text,
        Err(err) if truncated => {
            // Truncation at MAX_CSV_PREVIEW_BYTES may split a trailing multibyte UTF-8 sequence.
            let valid_up_to = err.utf8_error().valid_up_to();
            let mut bytes = err.into_bytes();
            bytes.truncate(valid_up_to);
            String::from_utf8(bytes)
                .map_err(|_| CoreError::InvalidConfig("CSV input is not valid UTF-8".to_string()))?
        }
        Err(_) => {
            return Err(CoreError::InvalidConfig(
                "CSV input is not valid UTF-8".to_string(),
            ));
        }
    };

    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    let delimiter = match delimiter {
        Some(sep @ (b',' | b';' | b'\t')) => sep,
        Some(_) => {
            warnings.push("Unsupported delimiter requested; fell back to comma.".to_string());
            b','
        }
        None => detect_delimiter(content),
    };

    let (records, row_truncated, col_truncated, parse_warning) =
        parse_rfc4180_bounded(content, delimiter, MAX_CSV_SAMPLE_ROWS + 1, MAX_CSV_COLUMNS);
    if row_truncated {
        truncated = true;
        warnings.push(format!(
            "Preview limited to first {MAX_CSV_SAMPLE_ROWS} data rows."
        ));
    }
    if col_truncated {
        truncated = true;
        warnings.push(format!(
            "Preview limited to first {MAX_CSV_COLUMNS} columns."
        ));
    }
    if let Some(msg) = parse_warning {
        warnings.push(msg);
    }

    if records.is_empty() {
        return Err(CoreError::InvalidConfig(
            "CSV input contains no header row".to_string(),
        ));
    }

    let raw_headers = &records[0];
    let col_count = raw_headers.len();
    if col_count == 0 {
        return Err(CoreError::InvalidConfig(
            "CSV header row contains no columns".to_string(),
        ));
    }

    let (headers, original_headers, header_warnings) = normalize_headers(raw_headers);
    warnings.extend(header_warnings);

    let mut ragged_seen = false;
    let mut sample_rows = Vec::with_capacity(records.len().saturating_sub(1));
    for row in records.iter().skip(1) {
        if row.len() != col_count && !ragged_seen {
            ragged_seen = true;
            warnings.push(
                "One or more rows had a different column count than the header; short rows were \
                 padded with empty values."
                    .to_string(),
            );
        }
        let mut normalized_row = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            normalized_row.push(row.get(idx).cloned().unwrap_or_default());
        }
        sample_rows.push(normalized_row);
    }

    let mut inferred_columns = Vec::with_capacity(col_count);
    for col_idx in 0..col_count {
        let col_values = sample_rows
            .iter()
            .map(|row| row[col_idx].as_str())
            .collect::<Vec<_>>();
        let (sql_type, nullable, col_warning) = infer_column_type(&col_values);
        if let Some(msg) = &col_warning {
            warnings.push(format!("Column `{}`: {msg}", headers[col_idx]));
        }
        inferred_columns.push(InferredColumn {
            original_header: original_headers[col_idx].clone(),
            column_name: headers[col_idx].clone(),
            sql_type,
            nullable,
            warning: col_warning,
        });
    }

    let create_table_ddl = build_create_table_ddl(table_name, dialect, &inferred_columns);

    Ok(CsvImportPreview {
        headers,
        sample_rows,
        inferred_columns,
        create_table_ddl,
        warnings,
        truncated,
        bytes_read,
        delimiter,
    })
}

/// Auto-detects `,`, `;`, or `\t` from the first unquoted line.
pub fn detect_delimiter(content: &str) -> u8 {
    let mut in_quotes = false;
    let mut commas = 0usize;
    let mut semis = 0usize;
    let mut tabs = 0usize;
    let mut chars = content.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    in_quotes = false;
                }
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            ',' => commas += 1,
            ';' => semis += 1,
            '\t' => tabs += 1,
            '\n' | '\r' => break,
            _ => {}
        }
    }
    if tabs > commas && tabs >= semis {
        b'\t'
    } else if semis > commas {
        b';'
    } else {
        b','
    }
}

fn parse_rfc4180_bounded(
    input: &str,
    delimiter: u8,
    max_records: usize,
    max_columns: usize,
) -> (Vec<Vec<String>>, bool, bool, Option<String>) {
    let delim = delimiter as char;
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut row_truncated = false;
    let mut col_truncated = false;
    let mut parse_warning = None;
    let mut chars = input.chars().peekable();

    let push_field = |row: &mut Vec<String>, field: &mut String, col_truncated: &mut bool| {
        if row.len() < max_columns {
            row.push(std::mem::take(field));
        } else {
            field.clear();
            *col_truncated = true;
        }
    };

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }

        if ch == '"' && !field_started {
            in_quotes = true;
            field_started = true;
        } else if ch == delim {
            push_field(&mut row, &mut field, &mut col_truncated);
            field_started = false;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            push_field(&mut row, &mut field, &mut col_truncated);
            field_started = false;
            if !(row.len() == 1 && row[0].is_empty() && records.is_empty()) {
                records.push(std::mem::take(&mut row));
                if records.len() >= max_records {
                    if chars.peek().is_some() {
                        row_truncated = true;
                    }
                    break;
                }
            } else {
                row.clear();
            }
        } else {
            field_started = true;
            field.push(ch);
        }
    }

    if in_quotes {
        parse_warning = Some(
            "Input ended inside a quoted field (possibly due to preview truncation or malformed CSV)."
                .to_string(),
        );
    }

    if (!row.is_empty() || !field.is_empty()) && records.len() < max_records {
        push_field(&mut row, &mut field, &mut col_truncated);
        // Ignore a single trailing blank line after the last record.
        if !(row.len() == 1 && row[0].is_empty() && !records.is_empty()) {
            records.push(row);
        }
    }

    (records, row_truncated, col_truncated, parse_warning)
}

fn sanitize_identifier_text(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    cleaned.trim().to_string()
}

fn normalize_headers(raw_headers: &[String]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut used = HashSet::new();
    let mut headers = Vec::with_capacity(raw_headers.len());
    let mut originals = Vec::with_capacity(raw_headers.len());
    let mut warnings = Vec::new();

    for (idx, raw) in raw_headers.iter().enumerate() {
        let cleaned = sanitize_identifier_text(raw);
        let original = cleaned.clone();
        let base = if cleaned.is_empty() {
            warnings.push(format!(
                "Empty header at column {} renamed to `col_{}`.",
                idx + 1,
                idx + 1
            ));
            format!("col_{}", idx + 1)
        } else {
            cleaned
        };
        let mut candidate = base.clone();
        let mut suffix = 2usize;
        while !used.insert(candidate.to_ascii_lowercase()) {
            candidate = format!("{base}_{suffix}");
            suffix += 1;
        }
        if candidate != base {
            warnings.push(format!(
                "Duplicate header `{base}` disambiguated as `{candidate}`."
            ));
        }
        headers.push(candidate);
        originals.push(original);
    }

    (headers, originals, warnings)
}

fn infer_column_type(values: &[&str]) -> (InferredSqlType, bool, Option<String>) {
    let mut nullable = false;
    let mut current: Option<InferredSqlType> = None;
    let mut saw_non_empty = false;

    for raw in values {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            nullable = true;
            continue;
        }
        saw_non_empty = true;
        let sample_type = classify_value(trimmed);
        current = Some(match current {
            None => sample_type,
            Some(prev) if prev == sample_type => prev,
            Some(prev) => widen_type(prev, sample_type),
        });
        if current == Some(InferredSqlType::Text) {
            // Check remaining rows only for nullability.
            for rest in values {
                if rest.trim().is_empty() {
                    nullable = true;
                    break;
                }
            }
            return (
                InferredSqlType::Text,
                nullable,
                Some("Mixed or non-scalar values detected; fell back to TEXT.".to_string()),
            );
        }
    }

    if !saw_non_empty {
        return (
            InferredSqlType::Text,
            true,
            Some("No non-empty sample values; defaulted to TEXT.".to_string()),
        );
    }

    let inferred = current.unwrap_or(InferredSqlType::Text);
    (inferred, nullable, None)
}

fn widen_type(a: InferredSqlType, b: InferredSqlType) -> InferredSqlType {
    use InferredSqlType::{BigInt, Date, Decimal, Double, Text, Timestamp};
    match (a, b) {
        (BigInt, Decimal) | (Decimal, BigInt) => Decimal,
        (BigInt, Double) | (Double, BigInt) | (Decimal, Double) | (Double, Decimal) => Double,
        (Date, Timestamp) | (Timestamp, Date) => Timestamp,
        _ => Text,
    }
}

fn classify_value(value: &str) -> InferredSqlType {
    if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
        return InferredSqlType::Boolean;
    }
    if is_strict_bigint(value) {
        return InferredSqlType::BigInt;
    }
    if is_strict_decimal(value) {
        return InferredSqlType::Decimal;
    }
    if is_strict_scientific_float(value) {
        return InferredSqlType::Double;
    }
    if is_strict_iso_date(value) {
        return InferredSqlType::Date;
    }
    if is_strict_iso_timestamp(value) {
        return InferredSqlType::Timestamp;
    }
    InferredSqlType::Text
}

fn is_strict_bigint(value: &str) -> bool {
    let digits = value
        .strip_prefix('-')
        .or_else(|| value.strip_prefix('+'))
        .unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    // Preserve leading-zero identifiers (ZIP codes, account codes) as TEXT.
    if digits.len() > 1 && digits.starts_with('0') {
        return false;
    }
    value.parse::<i64>().is_ok()
}

fn is_strict_decimal(value: &str) -> bool {
    let body = value
        .strip_prefix('-')
        .or_else(|| value.strip_prefix('+'))
        .unwrap_or(value);
    let Some((int_part, frac_part)) = body.split_once('.') else {
        return false;
    };
    if int_part.is_empty()
        || frac_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    if int_part.len() > 1 && int_part.starts_with('0') {
        return false;
    }
    int_part.len() + frac_part.len() <= 38
}

fn is_strict_scientific_float(value: &str) -> bool {
    let Some((mantissa, exp)) = value.split_once(['e', 'E']) else {
        return false;
    };
    let exp_digits = exp
        .strip_prefix('-')
        .or_else(|| exp.strip_prefix('+'))
        .unwrap_or(exp);
    if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    (is_strict_bigint(mantissa) || is_strict_decimal(mantissa))
        && value.parse::<f64>().is_ok_and(f64::is_finite)
}

fn is_strict_iso_date(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let Ok(year) = value[0..4].parse::<u32>() else {
        return false;
    };
    let Ok(month) = value[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = value[8..10].parse::<u32>() else {
        return false;
    };
    year >= 1 && (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn is_strict_iso_timestamp(value: &str) -> bool {
    if value.len() < 16 {
        return false;
    }
    let sep = value.as_bytes()[10];
    if sep != b'T' && sep != b' ' {
        return false;
    }
    if !is_strict_iso_date(&value[0..10]) {
        return false;
    }
    let rest = &value[11..];
    let bytes = rest.as_bytes();
    if bytes.len() < 5 || bytes[2] != b':' {
        return false;
    }
    let (Ok(hour), Ok(min)) = (rest[0..2].parse::<u32>(), rest[3..5].parse::<u32>()) else {
        return false;
    };
    if hour > 23 || min > 59 {
        return false;
    }
    let mut tail = &rest[5..];
    if let Some(after_colon) = tail.strip_prefix(':') {
        if after_colon.len() < 2 {
            return false;
        }
        let Ok(sec) = after_colon[0..2].parse::<u32>() else {
            return false;
        };
        if sec > 59 {
            return false;
        }
        tail = &after_colon[2..];
        if let Some(after_dot) = tail.strip_prefix('.') {
            let frac_len = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
            if frac_len == 0 {
                return false;
            }
            tail = &after_dot[frac_len..];
        }
    }
    if tail.is_empty() || tail == "Z" || tail == "z" {
        return true;
    }
    if let Some(offset) = tail.strip_prefix(['+', '-']) {
        return offset.len() == 5
            && offset.as_bytes()[2] == b':'
            && offset[0..2].parse::<u32>().is_ok_and(|h| h <= 23)
            && offset[3..5].parse::<u32>().is_ok_and(|m| m <= 59);
    }
    false
}

fn quote_for_dialect(ident: &str, dialect: Dialect) -> String {
    match dialect {
        Dialect::Postgres | Dialect::Sqlite => quote_ident(ident),
        Dialect::MySql => quote_mysql_ident(ident),
        Dialect::TSql => quote_tsql_ident(ident),
    }
}

fn quote_table_name(raw_name: &str, dialect: Dialect) -> String {
    let cleaned = sanitize_identifier_text(raw_name);
    let effective = if cleaned.is_empty() {
        "imported_csv"
    } else {
        cleaned.as_str()
    };
    if let Some((schema, table)) = effective.split_once('.')
        && !schema.trim().is_empty()
        && !table.trim().is_empty()
        && dialect != Dialect::Sqlite
    {
        format!(
            "{}.{}",
            quote_for_dialect(schema.trim(), dialect),
            quote_for_dialect(table.trim(), dialect)
        )
    } else {
        quote_for_dialect(effective, dialect)
    }
}

/// Generates review-only dialect-aware `CREATE TABLE` DDL from inferred CSV columns.
pub fn build_create_table_ddl(
    table_name: &str,
    dialect: Dialect,
    columns: &[InferredColumn],
) -> String {
    let mut ddl = String::from(
        "-- Review only: Prism never executes imported DDL automatically.\nCREATE TABLE ",
    );
    ddl.push_str(&quote_table_name(table_name, dialect));
    ddl.push_str(" (\n");
    for (idx, col) in columns.iter().enumerate() {
        let quoted = quote_for_dialect(&col.column_name, dialect);
        let sql_type = col.sql_type.sql_type_for(dialect);
        let null_clause = if col.nullable { "NULL" } else { "NOT NULL" };
        let comma = if idx + 1 < columns.len() { "," } else { "" };
        let _ = writeln!(ddl, "    {quoted} {sql_type} {null_clause}{comma}");
    }
    ddl.push_str(");\n");
    ddl
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc4180_bom_quotes_multiline_and_delimiters() {
        let csv = "\u{feff}\"id\",\"name\",\"note\"\r\n1,\"Doe, \"\"Jane\"\"\",\"line1\nline2\"\r\n2,Bob,\r\n";
        let preview = preview_csv_from_reader(csv.as_bytes(), "users", Dialect::Postgres, None)
            .expect("preview parses");
        assert_eq!(preview.delimiter, b',');
        assert_eq!(preview.headers, vec!["id", "name", "note"]);
        assert_eq!(preview.sample_rows.len(), 2);
        assert_eq!(
            preview.sample_rows[0],
            vec!["1", "Doe, \"Jane\"", "line1\nline2"]
        );
        assert_eq!(preview.sample_rows[1], vec!["2", "Bob", ""]);
        assert_eq!(
            preview.inferred_columns[0].sql_type,
            InferredSqlType::BigInt
        );
        assert!(!preview.inferred_columns[0].nullable);
        assert!(preview.inferred_columns[2].nullable);

        let semi = "a;b\n1;2\n";
        let semi_preview =
            preview_csv_from_reader(semi.as_bytes(), "t", Dialect::MySql, None).unwrap();
        assert_eq!(semi_preview.delimiter, b';');

        let tsv = "a\tb\n1\t2\n";
        let tsv_preview =
            preview_csv_from_reader(tsv.as_bytes(), "t", Dialect::Sqlite, None).unwrap();
        assert_eq!(tsv_preview.delimiter, b'\t');
    }

    #[test]
    fn infers_types_conservatively_and_preserves_leading_zeros() {
        let csv = "flag,zip,price,sci,mixed,dt,ts,empty\n\
                   true,00123,10,1e5,42,2026-01-15,2026-01-15T09:30:00Z,\n\
                   false,00456,12.50,2.5e-2,abc,2026-02-20,2026-02-20 10:15:30,\n";
        let preview = preview_csv_from_reader(csv.as_bytes(), "items", Dialect::Postgres, None)
            .expect("preview parses");
        let types: Vec<InferredSqlType> = preview
            .inferred_columns
            .iter()
            .map(|c| c.sql_type)
            .collect();
        assert_eq!(
            types,
            vec![
                InferredSqlType::Boolean,
                InferredSqlType::Text,
                InferredSqlType::Decimal,
                InferredSqlType::Double,
                InferredSqlType::Text,
                InferredSqlType::Date,
                InferredSqlType::Timestamp,
                InferredSqlType::Text,
            ]
        );
        assert!(preview.warnings.iter().any(|w| w.contains("mixed")));
        assert!(preview.warnings.iter().any(|w| w.contains("empty")));
    }

    #[test]
    fn enforces_row_column_and_byte_limits() {
        let mut many_rows = String::from("id\n");
        for i in 0..(MAX_CSV_SAMPLE_ROWS + 15) {
            let _ = writeln!(many_rows, "{i}");
        }
        let preview =
            preview_csv_from_reader(many_rows.as_bytes(), "rows", Dialect::Postgres, None).unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.sample_rows.len(), MAX_CSV_SAMPLE_ROWS);

        let headers = (0..(MAX_CSV_COLUMNS + 10))
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let wide = format!("{headers}\n");
        let wide_preview =
            preview_csv_from_reader(wide.as_bytes(), "wide", Dialect::Postgres, None).unwrap();
        assert!(wide_preview.truncated);
        assert_eq!(wide_preview.headers.len(), MAX_CSV_COLUMNS);

        let mut huge = String::from("a\n");
        huge.push_str(&"x".repeat(MAX_CSV_PREVIEW_BYTES + 1024));
        let byte_preview =
            preview_csv_from_reader(huge.as_bytes(), "huge", Dialect::Postgres, None).unwrap();
        assert!(byte_preview.truncated);
        assert_eq!(byte_preview.bytes_read, MAX_CSV_PREVIEW_BYTES);
    }

    #[test]
    fn disambiguates_headers_and_quotes_identifiers_across_all_dialects() {
        let csv = "select,select,,\"evil\"\"; DROP TABLE users; --\"\n1,2,3,4\n";
        let pg =
            preview_csv_from_reader(csv.as_bytes(), "public.bad\"tbl", Dialect::Postgres, None)
                .unwrap();
        assert_eq!(pg.headers[0], "select");
        assert_eq!(pg.headers[1], "select_2");
        assert_eq!(pg.headers[2], "col_3");
        assert!(pg.create_table_ddl.contains("-- Review only"));
        assert!(pg.create_table_ddl.contains(r#""public"."bad""tbl""#));
        assert!(pg.create_table_ddl.contains(r#""select" BIGINT NOT NULL"#));
        assert!(
            pg.create_table_ddl
                .contains(r#""evil""; DROP TABLE users; --" BIGINT NOT NULL"#)
        );

        let mysql =
            preview_csv_from_reader(csv.as_bytes(), "db.t`1", Dialect::MySql, None).unwrap();
        assert!(mysql.create_table_ddl.contains("`db`.`t``1`"));

        let tsql = preview_csv_from_reader(csv.as_bytes(), "dbo.t]1", Dialect::TSql, None).unwrap();
        assert!(tsql.create_table_ddl.contains("[dbo].[t]]1]"));

        let sqlite =
            preview_csv_from_reader(csv.as_bytes(), "items", Dialect::Sqlite, None).unwrap();
        assert!(sqlite.create_table_ddl.contains(r#""items""#));
        assert!(sqlite.create_table_ddl.contains("INTEGER NOT NULL"));
    }
}
