//! Pure-Rust standalone SVG and PNG exporters for ER diagrams.
//!
//! SVG generation reuses the deterministic layout coordinates and card dimensions from
//! [`super::er_layout`], escapes all XML text strictly, and never emits scripts or external
//! resource references. PNG rasterization uses the workspace's locked `usvg`/`resvg`/`tiny-skia`
//! crates with a hard `2800 px` maximum edge.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use prism_core::{DiagramRelation, DiagramSchema, TableId};

use super::er_layout::{
    ER_CARD_W, ER_COLLAPSED_COLS, ER_HEADER_H, ER_ROW_H, card_height, layout_er_diagram,
};

/// Maximum pixel dimension (width or height) produced by [`rasterize_svg_to_png`].
pub const MAX_PNG_EXPORT_DIMENSION: u32 = 2800;

/// Padding surrounding the diagram cards inside exported SVG/PNG canvases.
const SVG_PADDING: f32 = 40.0;
const CARD_RADIUS: f32 = 6.0;
const HEADER_FONT_SIZE: f32 = 12.5;
const ROW_FONT_SIZE: f32 = 11.0;

/// Escapes untrusted text for safe inclusion inside XML element bodies and quoted attributes.
pub fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Renders `schema` as a standalone, self-contained SVG document.
///
/// Any table missing from `positions` falls back to [`layout_er_diagram`], preserving user-dragged
/// positions for every table already laid out on the canvas.
pub fn render_er_svg(
    schema: &DiagramSchema,
    positions: &HashMap<TableId, (f32, f32)>,
    expanded: &HashSet<TableId>,
) -> String {
    if schema.tables.is_empty() {
        return concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120" viewBox="0 0 320 120">"#,
            r##"<rect width="320" height="120" fill="#ffffff"/>"##,
            r##"<text x="160" y="64" text-anchor="middle" font-family="sans-serif" font-size="13" fill="#64748b">No tables in diagram</text>"##,
            r#"</svg>"#,
        )
        .to_string();
    }

    let fallback = if schema.tables.iter().any(|t| !positions.contains_key(&t.id)) {
        Some(layout_er_diagram(schema, expanded))
    } else {
        None
    };

    let mut tables: Vec<_> = schema.tables.iter().collect();
    tables.sort_by(|a, b| a.id.cmp(&b.id));

    let mut resolved_positions: HashMap<&TableId, (f32, f32, f32)> = HashMap::new();
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for table in &tables {
        let (x, y) = positions
            .get(&table.id)
            .copied()
            .or_else(|| {
                fallback
                    .as_ref()
                    .and_then(|map| map.get(&table.id).copied())
            })
            .unwrap_or((0.0, 0.0));
        let h = card_height(table.columns.len(), expanded.contains(&table.id));
        resolved_positions.insert(&table.id, (x, y, h));
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + ER_CARD_W);
        max_y = max_y.max(y + h);
    }

    let vb_x = min_x - SVG_PADDING;
    let vb_y = min_y - SVG_PADDING;
    let width = (max_x - min_x + SVG_PADDING * 2.0).max(1.0);
    let height = (max_y - min_y + SVG_PADDING * 2.0).max(1.0);

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width:.1}" height="{height:.1}" viewBox="{vb_x:.1} {vb_y:.1} {width:.1} {height:.1}">"#
    );
    let _ = writeln!(
        svg,
        r##"  <rect x="{vb_x:.1}" y="{vb_y:.1}" width="{width:.1}" height="{height:.1}" fill="#f8fafc"/>"##
    );

    // Relationships (drawn beneath table cards).
    let mut relations: Vec<&DiagramRelation> = schema.relations.iter().collect();
    relations.sort_by(|a, b| {
        a.from_table
            .cmp(&b.from_table)
            .then_with(|| a.to_table.cmp(&b.to_table))
            .then_with(|| a.name.cmp(&b.name))
    });
    for relation in relations {
        let (Some(&(fx, fy, fh)), Some(&(tx, ty, th))) = (
            resolved_positions.get(&relation.from_table),
            resolved_positions.get(&relation.to_table),
        ) else {
            continue;
        };
        let from_center_x = fx + ER_CARD_W * 0.5;
        let to_center_x = tx + ER_CARD_W * 0.5;
        let y1 = fy + (ER_HEADER_H * 0.5).min(fh * 0.5);
        let y2 = ty + (ER_HEADER_H * 0.5).min(th * 0.5);

        if relation.from_table == relation.to_table {
            let x_edge = fx + ER_CARD_W;
            let loop_x = x_edge + 28.0;
            let y_top = fy + ER_HEADER_H * 0.5;
            let y_bot = (fy + fh - 12.0).max(y_top + 18.0);
            let _ = writeln!(
                svg,
                r##"  <path d="M {x_edge:.1} {y_top:.1} L {loop_x:.1} {y_top:.1} L {loop_x:.1} {y_bot:.1} L {x_edge:.1} {y_bot:.1}" fill="none" stroke="#64748b" stroke-width="1.4"/>"##
            );
            continue;
        }

        let (x1, x2, from_dir, to_dir) = if from_center_x <= to_center_x {
            (fx + ER_CARD_W, tx, 1.0_f32, -1.0_f32)
        } else {
            (fx, tx + ER_CARD_W, -1.0_f32, 1.0_f32)
        };
        let mid_x = (x1 + x2) * 0.5;
        let _ = writeln!(
            svg,
            r##"  <path d="M {x1:.1} {y1:.1} L {mid_x:.1} {y1:.1} L {mid_x:.1} {y2:.1} L {x2:.1} {y2:.1}" fill="none" stroke="#64748b" stroke-width="1.4"/>"##
        );
        // Crow's-foot on the referencing ("many") side.
        let cf_x = x1 + from_dir * 8.0;
        let _ = writeln!(
            svg,
            r##"  <path d="M {x1:.1} {y1:.1} L {cf_x:.1} {:.1} M {x1:.1} {y1:.1} L {cf_x:.1} {:.1}" fill="none" stroke="#64748b" stroke-width="1.4"/>"##,
            y1 - 5.0,
            y1 + 5.0
        );
        // Single bar on the referenced ("one") side.
        let bar_x = x2 + to_dir * 6.0;
        let _ = writeln!(
            svg,
            r##"  <line x1="{bar_x:.1}" y1="{:.1}" x2="{bar_x:.1}" y2="{:.1}" stroke="#64748b" stroke-width="1.5"/>"##,
            y2 - 6.0,
            y2 + 6.0
        );
    }

    // Table cards.
    for table in tables {
        let (x, y, h) = resolved_positions[&table.id];
        let is_expanded = expanded.contains(&table.id);
        let title = xml_escape(&table.id.to_string());
        let _ = writeln!(
            svg,
            r##"  <g><rect x="{x:.1}" y="{y:.1}" width="{ER_CARD_W:.1}" height="{h:.1}" rx="{CARD_RADIUS:.1}" fill="#ffffff" stroke="#cbd5e1" stroke-width="1"/>"##
        );
        let _ = writeln!(
            svg,
            r##"  <rect x="{x:.1}" y="{y:.1}" width="{ER_CARD_W:.1}" height="{ER_HEADER_H:.1}" rx="{CARD_RADIUS:.1}" fill="#e2e8f0"/>"##
        );
        let _ = writeln!(
            svg,
            r##"  <line x1="{x:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#cbd5e1" stroke-width="1"/>"##,
            y + ER_HEADER_H,
            x + ER_CARD_W,
            y + ER_HEADER_H
        );
        let _ = writeln!(
            svg,
            r##"  <text x="{:.1}" y="{:.1}" font-family="sans-serif" font-size="{HEADER_FONT_SIZE:.1}" font-weight="600" fill="#0f172a">{title}</text>"##,
            x + 10.0,
            y + ER_HEADER_H * 0.65
        );

        let show_count = if is_expanded || table.columns.len() <= ER_COLLAPSED_COLS {
            table.columns.len()
        } else {
            ER_COLLAPSED_COLS
        };
        for (idx, col) in table.columns.iter().take(show_count).enumerate() {
            let row_y = y + ER_HEADER_H + idx as f32 * ER_ROW_H + ER_ROW_H * 0.68;
            let marker = match (col.is_pk, col.is_fk) {
                (true, true) => "PK,FK ",
                (true, false) => "PK ",
                (false, true) => "FK ",
                (false, false) => "",
            };
            let name_label = xml_escape(&format!("{marker}{}", col.name));
            let type_label = xml_escape(&col.sql_type);
            let name_color = if col.is_pk { "#b45309" } else { "#1e293b" };
            let _ = writeln!(
                svg,
                r##"  <text x="{:.1}" y="{row_y:.1}" font-family="monospace" font-size="{ROW_FONT_SIZE:.1}" fill="{name_color}">{name_label}</text>"##,
                x + 10.0
            );
            let _ = writeln!(
                svg,
                r##"  <text x="{:.1}" y="{row_y:.1}" text-anchor="end" font-family="monospace" font-size="10.0" fill="#64748b">{type_label}</text>"##,
                x + ER_CARD_W - 10.0
            );
        }
        if table.columns.len() > show_count {
            let hidden = table.columns.len() - show_count;
            let more_y = y + ER_HEADER_H + show_count as f32 * ER_ROW_H + ER_ROW_H * 0.68;
            let _ = writeln!(
                svg,
                r##"  <text x="{:.1}" y="{more_y:.1}" font-family="sans-serif" font-size="10.5" fill="#64748b">+{hidden} more columns</text>"##,
                x + 10.0
            );
        }
        svg.push_str("  </g>\n");
    }

    svg.push_str("</svg>\n");
    svg
}

/// Rasterizes a standalone SVG document into PNG bytes with its largest edge capped.
///
/// The output width and height never exceed `max_dimension.min(MAX_PNG_EXPORT_DIMENSION)`.
pub fn rasterize_svg_to_png(svg: &str, max_dimension: u32) -> Result<Vec<u8>, String> {
    if svg.trim().is_empty() {
        return Err("SVG input is empty".to_string());
    }
    let cap = max_dimension.clamp(1, MAX_PNG_EXPORT_DIMENSION) as f32;

    let mut options = usvg::Options {
        resources_dir: None,
        ..usvg::Options::default()
    };
    options.fontdb_mut().load_system_fonts();

    let tree = usvg::Tree::from_str(svg, &options)
        .map_err(|err| format!("Could not parse SVG for PNG export: {err}"))?;
    let size = tree.size();
    let src_w = size.width();
    let src_h = size.height();
    if !src_w.is_finite() || !src_h.is_finite() || src_w <= 0.0 || src_h <= 0.0 {
        return Err("SVG has invalid dimensions".to_string());
    }

    let max_edge = src_w.max(src_h);
    let scale = if max_edge > cap { cap / max_edge } else { 1.0 };
    let out_w = ((src_w * scale).round() as u32).clamp(1, MAX_PNG_EXPORT_DIMENSION);
    let out_h = ((src_h * scale).round() as u32).clamp(1, MAX_PNG_EXPORT_DIMENSION);

    let mut pixmap = tiny_skia::Pixmap::new(out_w, out_h)
        .ok_or_else(|| format!("Could not allocate {out_w}x{out_h} pixel buffer for PNG export"))?;
    pixmap.fill(tiny_skia::Color::WHITE);

    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    pixmap
        .encode_png()
        .map_err(|err| format!("Could not encode PNG output: {err}"))
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use prism_core::{DiagramColumn, DiagramRelation, DiagramSchema, DiagramTable, TableId};

    use super::{MAX_PNG_EXPORT_DIMENSION, rasterize_svg_to_png, render_er_svg, xml_escape};

    fn table(schema: &str, name: &str) -> TableId {
        TableId {
            schema: schema.to_string(),
            name: name.to_string(),
        }
    }

    fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        (w, h)
    }

    #[test]
    fn xml_escape_neutralizes_markup_and_control_chars() {
        assert_eq!(
            xml_escape("<script>&\"'a\nb"),
            "&lt;script&gt;&amp;&quot;&apos;a b"
        );
    }

    #[test]
    fn empty_schema_renders_valid_svg_and_png() {
        let schema = DiagramSchema {
            tables: Vec::new(),
            relations: Vec::new(),
            truncated: false,
        };
        let svg = render_er_svg(&schema, &HashMap::new(), &HashSet::new());
        usvg::Tree::from_str(&svg, &usvg::Options::default()).expect("valid SVG XML");
        assert!(!svg.contains("<script"));

        let png = rasterize_svg_to_png(&svg, MAX_PNG_EXPORT_DIMENSION).expect("png bytes");
        assert_eq!(png_dimensions(&png), (320, 120));
    }

    #[test]
    fn svg_escapes_untrusted_names_and_is_deterministic() {
        let t1 = DiagramTable {
            id: table("public", "users<script>"),
            columns: vec![DiagramColumn {
                name: "id&key".to_string(),
                sql_type: "bigint".to_string(),
                is_pk: true,
                is_fk: false,
                nullable: false,
            }],
        };
        let t2 = DiagramTable {
            id: table("public", "orders"),
            columns: vec![DiagramColumn {
                name: "user_id".to_string(),
                sql_type: "bigint".to_string(),
                is_pk: false,
                is_fk: true,
                nullable: false,
            }],
        };
        let rel = DiagramRelation {
            name: "fk_user".to_string(),
            from_table: t2.id.clone(),
            from_columns: vec!["user_id".to_string()],
            to_table: t1.id.clone(),
            to_columns: vec!["id&key".to_string()],
        };
        let schema = DiagramSchema {
            tables: vec![t1, t2],
            relations: vec![rel],
            truncated: false,
        };

        let svg1 = render_er_svg(&schema, &HashMap::new(), &HashSet::new());
        let svg2 = render_er_svg(&schema, &HashMap::new(), &HashSet::new());
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("users&lt;script&gt;"));
        assert!(svg1.contains("id&amp;key"));
        assert!(!svg1.contains("<script>"));
        usvg::Tree::from_str(&svg1, &usvg::Options::default())
            .expect("escaped SVG parses as valid XML");
    }

    #[test]
    fn png_export_enforces_2800px_cap_and_rejects_invalid_svg() {
        let huge_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8000" height="4000" viewBox="0 0 8000 4000"><rect width="8000" height="4000" fill="#fff"/></svg>"##;
        let png = rasterize_svg_to_png(huge_svg, MAX_PNG_EXPORT_DIMENSION).expect("scaled png");
        let (w, h) = png_dimensions(&png);
        assert_eq!(w, MAX_PNG_EXPORT_DIMENSION);
        assert_eq!(h, 1400);

        assert!(rasterize_svg_to_png("", MAX_PNG_EXPORT_DIMENSION).is_err());
        assert!(rasterize_svg_to_png("<svg broken", MAX_PNG_EXPORT_DIMENSION).is_err());
    }
}
