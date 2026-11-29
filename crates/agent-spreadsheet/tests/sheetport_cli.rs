#![cfg(all(feature = "cli", feature = "sheetport"))]

use formualizer::workbook::{calc_pr::rewrite_calc_pr_in_zip, traits::CalcSettings};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    process::Command,
};
use tempfile::tempdir;
use umya_spreadsheet::{DefinedName, Workbook};

fn define_name(workbook: &mut Workbook, name: &str, address: &str) {
    let mut defined_name = DefinedName::default();
    defined_name.set_name(name).set_address(address);
    workbook.add_defined_names(defined_name);
}

fn write_manifest(path: &Path, cells: &[(&str, &str)]) {
    let ports: Vec<_> = cells
        .iter()
        .map(|(id, cell)| {
            json!({
                "id": id,
                "dir": "out",
                "shape": "scalar",
                "location": { "a1": cell },
                "schema": { "type": "number" }
            })
        })
        .collect();
    fs::write(
        path,
        json!({
            "spec": "fio", "spec_version": "0.3.0",
            "manifest": {
                "id": "test", "name": "Test workbook",
                "workbook": { "uri": "memory://test.xlsx" }
            },
            "ports": ports
        })
        .to_string(),
    )
    .unwrap();
}

fn run(path: &Path, manifest: &Path, args: &[&str]) -> Value {
    let output = Command::new(assert_cmd::cargo::cargo_bin!("agent-spreadsheet"))
        .args(["sheetport", "run"])
        .arg(path)
        .arg(manifest)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    response["outputs"].clone()
}

fn with_range_hyperlink(bytes: Vec<u8>) -> Vec<u8> {
    let mut source = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..source.len() {
        let mut part = source.by_index(i).unwrap();
        if part.name() == "xl/worksheets/sheet1.xml" {
            let mut xml = String::new();
            part.read_to_string(&mut xml).unwrap();
            let xml = xml.replace(
                "</worksheet>",
                r#"<hyperlinks><hyperlink ref="D1:E1" location="Sheet1!A1"/></hyperlinks></worksheet>"#,
            );
            output
                .start_file(part.name(), zip::write::FileOptions::default())
                .unwrap();
            output.write_all(xml.as_bytes()).unwrap();
        } else {
            output.raw_copy_file(part).unwrap();
        }
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn evaluates_two_argument_index_of_indirect_horizontal_name() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sheet.xlsx");
    let manifest = dir.path().join("manifest.yaml");
    let mut workbook = umya_spreadsheet::new_file();
    define_name(&mut workbook, "HorizontalValues", "Sheet1!$A$1:$D$1");
    let sheet = workbook.sheet_by_name_mut("Sheet1").unwrap();
    for (cell, value) in [("A1", 11), ("B1", 22), ("C1", 33), ("D1", 44)] {
        sheet.cell_mut(cell).set_value_number(value);
    }
    sheet.cell_mut("A2").set_value("HorizontalValues");
    sheet.cell_mut("B2").set_value_number(2);
    sheet.cell_mut("C2").set_formula("INDEX(INDIRECT(A2),B2)");
    umya_spreadsheet::writer::xlsx::write(&workbook, &path).unwrap();
    write_manifest(&manifest, &[("result", "Sheet1!C2")]);
    assert_eq!(run(&path, &manifest, &[]), json!({"result": 22.0}));
}

#[test]
fn indexes_a_defined_name_with_an_exact_match() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sheet.xlsx");
    let manifest = dir.path().join("manifest.yaml");
    let mut workbook = umya_spreadsheet::new_file();
    let sheet = workbook.sheet_by_name_mut("Sheet1").unwrap();
    sheet.cell_mut("A1").set_value("Apartment");
    sheet
        .cell_mut("B1")
        .set_formula("IFERROR(INDEX(UsefulLife,MATCH(PropertyType,PropertyTypes,0)),99)");
    sheet
        .cell_mut("C1")
        .set_formula("MATCH(PropertyType,PropertyTypes,0)");
    let data = workbook.new_sheet("Data").unwrap();
    data.cell_mut("A1").set_value("Office");
    data.cell_mut("A2").set_value("Apartment");
    data.cell_mut("B1").set_value_number(40);
    data.cell_mut("B2").set_value_number(25);
    define_name(&mut workbook, "PropertyType", "Sheet1!$A$1");
    define_name(&mut workbook, "PropertyTypes", "Data!$A$1:$A$2");
    define_name(&mut workbook, "UsefulLife", "Data!$B$1:$B$2");
    umya_spreadsheet::writer::xlsx::write(&workbook, &path).unwrap();
    write_manifest(&manifest, &[("result", "Sheet1!B1"), ("row", "Sheet1!C1")]);
    assert_eq!(
        run(&path, &manifest, &[]),
        json!({"result": 25.0, "row": 2.0}),
    );
}

#[test]
fn applies_workbook_iteration_settings_and_cli_overrides() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sheet.xlsx");
    let manifest = dir.path().join("manifest.yaml");
    let mut workbook = umya_spreadsheet::new_file();
    let sheet = workbook.sheet_by_name_mut("Sheet1").unwrap();
    sheet
        .cell_mut("A1")
        .set_formula("A1+1")
        .set_formula_result_number(0);
    sheet.cell_mut("B1").set_formula("IFERROR(A1,-1)");
    umya_spreadsheet::writer::xlsx::write(&workbook, &path).unwrap();
    write_manifest(&manifest, &[("result", "Sheet1!B1")]);

    let explicit = ["--cycle-policy", "iterate", "--iterate-max-iterations", "2"];
    assert_eq!(run(&path, &manifest, &explicit), json!({"result": 2.0}));

    let settings = CalcSettings {
        iterate: true,
        iterate_count: Some(5),
        ..Default::default()
    };
    let bytes = rewrite_calc_pr_in_zip(&fs::read(&path).unwrap(), &settings).unwrap();
    fs::write(&path, with_range_hyperlink(bytes)).unwrap();
    assert_eq!(run(&path, &manifest, &[]), json!({"result": 5.0}));
    assert_eq!(run(&path, &manifest, &explicit), json!({"result": 2.0}));
    assert_eq!(
        run(&path, &manifest, &["--cycle-policy", "error"]),
        json!({"result": -1.0}),
    );
}
