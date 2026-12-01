use crate::model::{CellValue, ColumnSummary};
use crate::utils::column_number_to_name;
use crate::workbook::cell_to_value;
use std::collections::{BTreeMap, HashSet};
use umya_spreadsheet::Worksheet;

pub struct SheetStats {
    pub numeric_columns: Vec<ColumnSummary>,
    pub text_columns: Vec<ColumnSummary>,
    pub null_counts: BTreeMap<String, u32>,
    pub duplicate_warnings: Vec<String>,
    pub density: f32,
}

pub fn compute_sheet_statistics(sheet: &Worksheet, sample_rows: usize) -> SheetStats {
    let (max_col, max_row) = sheet.highest_column_and_row();
    if max_col == 0 || max_row == 0 {
        return SheetStats {
            numeric_columns: Vec::new(),
            text_columns: Vec::new(),
            null_counts: BTreeMap::new(),
            duplicate_warnings: Vec::new(),
            density: 0.0,
        };
    }

    let mut numeric = Vec::new();
    let mut text = Vec::new();
    let mut null_counts = BTreeMap::new();
    let mut duplicate_warnings = Vec::new();
    let mut filled_cells = 0u32;

    // Treat row 1 as a header row on multi-row sheets when it holds text labels.
    let row1_has_text_header = max_row > 1
        && (1..=max_col).any(|col| {
            matches!(
                sheet.cell((col, 1u32)).and_then(cell_to_value),
                Some(CellValue::Text(_))
            )
        });
    let data_start_row = if row1_has_text_header { 2u32 } else { 1u32 };
    let end_row = if sample_rows > 0 {
        let cap = u32::try_from(sample_rows).unwrap_or(u32::MAX);
        max_row.min(data_start_row.saturating_add(cap).saturating_sub(1))
    } else {
        max_row
    };
    let sampled_row_count = end_row.saturating_sub(data_start_row) + 1;

    for col in 1..=max_col {
        let column_name = column_number_to_name(col);
        let header = sheet.cell((col, 1u32)).and_then(cell_to_value);
        let mut numeric_values = Vec::new();
        let mut text_values = Vec::new();
        let mut samples = Vec::new();
        let mut unique_values: HashSet<String> = HashSet::new();
        let mut duplicate_flag = false;

        for row in data_start_row..=end_row {
            if let Some(cell) = sheet.cell((col, row))
                && let Some(value) = cell_to_value(cell)
            {
                filled_cells += 1;
                match value.clone() {
                    CellValue::Number(n) => numeric_values.push(n),
                    CellValue::Bool(_)
                    | CellValue::Text(_)
                    | CellValue::Date(_)
                    | CellValue::Error(_) => {
                        if let CellValue::Text(ref s) = value
                            && !unique_values.insert(s.clone())
                        {
                            duplicate_flag = true;
                        }
                        text_values.push(value.clone());
                    }
                }
                if samples.len() < 5 {
                    samples.push(value);
                }
            }
        }

        let nulls =
            sampled_row_count.saturating_sub(numeric_values.len() as u32 + text_values.len() as u32);
        if nulls > 0 {
            null_counts.insert(column_name.clone(), nulls);
        }

        if duplicate_flag {
            duplicate_warnings.push(format!("Column {column_name} contains duplicate values"));
        }

        let summary = ColumnSummary {
            header: header.map(cell_value_to_string),
            column: column_name.clone(),
            samples,
            min: if numeric_values.is_empty() {
                None
            } else {
                numeric_values.iter().cloned().reduce(f64::min)
            },
            max: if numeric_values.is_empty() {
                None
            } else {
                numeric_values.iter().cloned().reduce(f64::max)
            },
            mean: if numeric_values.is_empty() {
                None
            } else {
                Some(numeric_values.iter().sum::<f64>() / numeric_values.len() as f64)
            },
        };

        if !numeric_values.is_empty() && numeric_values.len() >= text_values.len() {
            numeric.push(summary);
        } else if !text_values.is_empty() {
            text.push(summary);
        }
    }

    let total_cells = (max_col as u64 * sampled_row_count as u64) as f32;
    let density = if total_cells == 0.0 {
        0.0
    } else {
        filled_cells as f32 / total_cells
    };

    SheetStats {
        numeric_columns: numeric,
        text_columns: text,
        null_counts,
        duplicate_warnings,
        density,
    }
}
fn cell_value_to_string(value: CellValue) -> String {
    match value {
        CellValue::Text(s) => s,
        CellValue::Number(n) => format!("{n}"),
        CellValue::Bool(b) => b.to_string(),
        CellValue::Date(d) => d,
        CellValue::Error(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_square_sheet_reads_columns_without_transposition_and_respects_sample_rows() {
        let mut book = umya_spreadsheet::new_file();
        let sheet = book.sheet_by_name_mut("Sheet1").expect("Sheet1");
        sheet.cell_mut((1, 1)).set_value("id");
        sheet.cell_mut((2, 1)).set_value("region");
        sheet.cell_mut((3, 1)).set_value("qty");
        for i in 0..6u32 {
            let row = i + 2;
            sheet.cell_mut((1, row)).set_value_number(i as f64);
            sheet
                .cell_mut((2, row))
                .set_value(if i % 2 == 0 { "West" } else { "East" });
            sheet.cell_mut((3, row)).set_value_number(((i + 1) * 10) as f64);
        }

        let stats = compute_sheet_statistics(sheet, 500);
        assert!(stats.null_counts.is_empty(), "nulls: {:?}", stats.null_counts);
        assert_eq!(stats.numeric_columns.len(), 2);
        assert_eq!(stats.text_columns.len(), 1);
        assert_eq!(stats.numeric_columns[0].column, "A");
        assert_eq!(stats.numeric_columns[0].header.as_deref(), Some("id"));
        assert_eq!(stats.numeric_columns[0].min, Some(0.0));
        assert_eq!(stats.numeric_columns[0].max, Some(5.0));
        assert_eq!(stats.numeric_columns[1].column, "C");
        assert_eq!(stats.numeric_columns[1].header.as_deref(), Some("qty"));
        assert_eq!(stats.numeric_columns[1].min, Some(10.0));
        assert_eq!(stats.numeric_columns[1].max, Some(60.0));
        assert_eq!(stats.numeric_columns[1].mean, Some(35.0));
        assert_eq!(stats.text_columns[0].column, "B");
        assert_eq!(stats.text_columns[0].header.as_deref(), Some("region"));

        // sample_rows = 2 should inspect only the first 2 data rows (qty: 10, 20)
        let sampled = compute_sheet_statistics(sheet, 2);
        assert_eq!(sampled.numeric_columns[1].min, Some(10.0));
        assert_eq!(sampled.numeric_columns[1].max, Some(20.0));
        assert_eq!(sampled.numeric_columns[1].mean, Some(15.0));
    }
}
