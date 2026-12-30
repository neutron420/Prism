//! Entity-relationship diagram model.

use std::fmt;

/// Maximum number of tables included in a single diagram before it is truncated.
pub const MAX_DIAGRAM_TABLES: usize = 150;

/// Renders `schema` as deterministic Mermaid `erDiagram` syntax.
///
/// Tables and relations are sorted before emission, entity identifiers are sanitized and
/// deduplicated, and PK/FK markers plus nullable annotations are preserved without external
/// dependencies.
pub fn to_mermaid(schema: &DiagramSchema) -> String {
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    let mut tables: Vec<&DiagramTable> = schema.tables.iter().collect();
    tables.sort_by(|a, b| a.id.cmp(&b.id));

    let mut entity_ids: BTreeMap<&TableId, String> = BTreeMap::new();
    let mut used_ids = std::collections::HashSet::new();
    for table in &tables {
        let base_raw = if table.id.schema.is_empty() {
            table.id.name.clone()
        } else {
            format!("{}_{}", table.id.schema, table.id.name)
        };
        let base = sanitize_mermaid_ident(&base_raw);
        let mut candidate = base.clone();
        let mut suffix = 2usize;
        while !used_ids.insert(candidate.clone()) {
            candidate = format!("{base}_{suffix}");
            suffix += 1;
        }
        entity_ids.insert(&table.id, candidate);
    }

    let mut out = String::from("erDiagram\n");
    if schema.truncated {
        let _ = writeln!(
            out,
            "    %% Truncated: showing first {MAX_DIAGRAM_TABLES} tables"
        );
    }

    for table in &tables {
        let entity = &entity_ids[&table.id];
        let _ = writeln!(out, "    {entity} {{");
        for column in &table.columns {
            let col_type = sanitize_mermaid_type(&column.sql_type);
            let col_name = sanitize_mermaid_ident(&column.name);
            let key_tag = match (column.is_pk, column.is_fk) {
                (true, true) => " PK, FK",
                (true, false) => " PK",
                (false, true) => " FK",
                (false, false) => "",
            };
            let mut notes = Vec::new();
            if column.nullable {
                notes.push("nullable".to_string());
            }
            if col_name != column.name {
                notes.push(escape_mermaid_comment(&column.name));
            }
            if notes.is_empty() {
                let _ = writeln!(out, "        {col_type} {col_name}{key_tag}");
            } else {
                let comment = escape_mermaid_comment(&notes.join(", "));
                let _ = writeln!(out, "        {col_type} {col_name}{key_tag} \"{comment}\"");
            }
        }
        out.push_str("    }\n");
    }

    let mut relations: Vec<&DiagramRelation> = schema.relations.iter().collect();
    relations.sort_by(|a, b| {
        a.from_table
            .cmp(&b.from_table)
            .then_with(|| a.to_table.cmp(&b.to_table))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.from_columns.cmp(&b.from_columns))
            .then_with(|| a.to_columns.cmp(&b.to_columns))
    });

    for relation in relations {
        let (Some(from_id), Some(to_id)) = (
            entity_ids.get(&relation.from_table),
            entity_ids.get(&relation.to_table),
        ) else {
            continue;
        };
        let label = if !relation.name.trim().is_empty() {
            relation.name.trim().to_string()
        } else if !relation.from_columns.is_empty() {
            relation.from_columns.join(",")
        } else {
            "fk".to_string()
        };
        let escaped = escape_mermaid_comment(&label);
        let _ = writeln!(out, "    {from_id} }}o--|| {to_id} : \"{escaped}\"");
    }

    out
}

fn sanitize_mermaid_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().max(1));
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    let clean = if trimmed.is_empty() {
        "entity"
    } else {
        trimmed
    };
    if clean.starts_with(|ch: char| ch.is_ascii_digit()) {
        format!("t_{clean}")
    } else {
        clean.to_string()
    }
}

fn sanitize_mermaid_type(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().max(1));
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let clean = out.trim_matches('_');
    if clean.is_empty() {
        "unknown".to_string()
    } else {
        clean.to_string()
    }
}

fn escape_mermaid_comment(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ")
        .replace('"', "'")
        .trim()
        .to_string()
}

/// Qualified identifier of a table in a diagram.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TableId {
    /// Schema/namespace, or an empty string when the table has none.
    pub schema: String,
    /// Table name.
    pub name: String,
}

impl fmt::Display for TableId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.schema.is_empty() {
            f.write_str(&self.name)
        } else {
            write!(f, "{}.{}", self.schema, self.name)
        }
    }
}

/// A column shown inside a diagram table box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramColumn {
    /// Column name.
    pub name: String,
    /// Formatted SQL type.
    pub sql_type: String,
    /// Whether the column is part of the primary key.
    pub is_pk: bool,
    /// Whether the column is part of a foreign key.
    pub is_fk: bool,
    /// Whether the column accepts `NULL`.
    pub nullable: bool,
}

/// A table node in a diagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramTable {
    /// Qualified table identifier.
    pub id: TableId,
    /// Columns in definition order.
    pub columns: Vec<DiagramColumn>,
}

/// A relationship (foreign key) between two diagram tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramRelation {
    /// Constraint name.
    pub name: String,
    /// Referencing table.
    pub from_table: TableId,
    /// Referencing columns.
    pub from_columns: Vec<String>,
    /// Referenced table.
    pub to_table: TableId,
    /// Referenced columns.
    pub to_columns: Vec<String>,
}

/// Complete diagram payload produced by a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramSchema {
    /// Tables included in the diagram.
    pub tables: Vec<DiagramTable>,
    /// Relationships between the included tables.
    pub relations: Vec<DiagramRelation>,
    /// Whether some tables were omitted because the scope exceeded [`MAX_DIAGRAM_TABLES`].
    pub truncated: bool,
}

/// Which portion of the database a diagram should cover.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiagramScope {
    /// All tables in the active database.
    Database,
    /// Tables in a single schema.
    Schema(String),
    /// A single table plus the tables it relates to.
    Table(TableId),
    /// An explicit selection of tables to diagram together.
    Tables(Vec<TableId>),
}

impl DiagramScope {
    /// Builds a selected-tables scope with a sorted, duplicate-free table list.
    pub fn tables(mut ids: Vec<TableId>) -> Self {
        ids.sort();
        ids.dedup();
        Self::Tables(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(schema: &str, name: &str) -> TableId {
        TableId {
            schema: schema.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn tables_scope_sorts_and_deduplicates_ids() {
        let scope = DiagramScope::tables(vec![
            table("public", "users"),
            table("sales", "orders"),
            table("public", "users"),
            table("public", "accounts"),
        ]);
        assert_eq!(
            scope,
            DiagramScope::Tables(vec![
                table("public", "accounts"),
                table("public", "users"),
                table("sales", "orders"),
            ])
        );
    }

    #[test]
    fn tables_scope_is_order_independent() {
        let a = DiagramScope::tables(vec![table("public", "a"), table("public", "b")]);
        let b = DiagramScope::tables(vec![table("public", "b"), table("public", "a")]);
        assert_eq!(a, b);
    }

    #[test]
    fn to_mermaid_handles_empty_schema_and_deterministic_relationships() {
        let empty = DiagramSchema {
            tables: Vec::new(),
            relations: Vec::new(),
            truncated: false,
        };
        assert_eq!(to_mermaid(&empty), "erDiagram\n");

        let users = DiagramTable {
            id: table("public", "users"),
            columns: vec![
                DiagramColumn {
                    name: "id".to_string(),
                    sql_type: "bigint".to_string(),
                    is_pk: true,
                    is_fk: false,
                    nullable: false,
                },
                DiagramColumn {
                    name: "display name".to_string(),
                    sql_type: "character varying(120)".to_string(),
                    is_pk: false,
                    is_fk: false,
                    nullable: true,
                },
            ],
        };
        let orders = DiagramTable {
            id: table("public", "orders"),
            columns: vec![
                DiagramColumn {
                    name: "id".to_string(),
                    sql_type: "bigint".to_string(),
                    is_pk: true,
                    is_fk: false,
                    nullable: false,
                },
                DiagramColumn {
                    name: "user_id".to_string(),
                    sql_type: "bigint".to_string(),
                    is_pk: false,
                    is_fk: true,
                    nullable: false,
                },
            ],
        };
        let rel = DiagramRelation {
            name: "fk \"orders\"\nuser".to_string(),
            from_table: table("public", "orders"),
            from_columns: vec!["user_id".to_string()],
            to_table: table("public", "users"),
            to_columns: vec!["id".to_string()],
        };
        let schema_a = DiagramSchema {
            tables: vec![users.clone(), orders.clone()],
            relations: vec![rel.clone()],
            truncated: true,
        };
        let schema_b = DiagramSchema {
            tables: vec![orders, users],
            relations: vec![rel],
            truncated: true,
        };
        let out_a = to_mermaid(&schema_a);
        let out_b = to_mermaid(&schema_b);
        assert_eq!(out_a, out_b, "Mermaid output must be order-independent");
        assert!(out_a.contains("%% Truncated: showing first 150 tables"));
        assert!(out_a.contains("public_orders {"));
        assert!(out_a.contains("public_users {"));
        assert!(out_a.contains("bigint id PK"));
        assert!(out_a.contains("bigint user_id FK"));
        assert!(out_a.contains("\"nullable, display name\""));
        assert!(out_a.contains("public_orders }o--|| public_users : \"fk 'orders' user\""));
    }

    #[test]
    fn to_mermaid_deduplicates_sanitized_entity_ids_and_handles_no_relations() {
        let schema = DiagramSchema {
            tables: vec![
                DiagramTable {
                    id: table("", "order-items"),
                    columns: Vec::new(),
                },
                DiagramTable {
                    id: table("", "order_items"),
                    columns: Vec::new(),
                },
                DiagramTable {
                    id: table("", "123table"),
                    columns: Vec::new(),
                },
            ],
            relations: Vec::new(),
            truncated: false,
        };
        let mermaid = to_mermaid(&schema);
        assert!(mermaid.contains("order_items {"));
        assert!(mermaid.contains("order_items_2 {"));
        assert!(mermaid.contains("t_123table {"));
        assert!(!mermaid.contains("}o--||"));
    }
}
