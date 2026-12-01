use anyhow::Result;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::ErrorCode;
use std::collections::HashSet;
use std::sync::Arc;

use agent_spreadsheet_mcp::model::SheetPageFormat;
use agent_spreadsheet_mcp::tools::{ListWorkbooksParams, SheetPageParams};
use agent_spreadsheet_mcp::{SpreadsheetServer, startup_scan};

mod support;

#[test]
fn startup_scan_discovers_workspace_workbooks() {
    let workspace = support::TestWorkspace::new();
    workspace.create_workbook("reports/summary.xlsx", |_| {});

    let state = workspace.app_state();
    let response = startup_scan(&state).expect("startup scan");

    assert_eq!(response.workbooks.len(), 1);
    assert_eq!(response.workbooks[0].slug, "summary");
}

#[tokio::test(flavor = "current_thread")]
async fn server_tool_handlers_return_json() -> Result<()> {
    let workspace = support::TestWorkspace::new();
    workspace.create_workbook("simple.xlsx", |book| {
        let sheet = book.sheet_by_name_mut("Sheet1").ok().unwrap();
        sheet.cell_mut((1, 1)).set_value("Name".to_string());
        sheet.cell_mut((2, 1)).set_value("Value".to_string());
        sheet.cell_mut((1, 2)).set_value("Alpha".to_string());
        sheet.cell_mut((2, 2)).set_value_number(10_f64);
        sheet
            .cell_mut((2, 3))
            .set_formula("B2*2")
            .set_formula_result_default("20");
    });

    let server = workspace.server().await?;

    let list = server
        .list_workbooks(Parameters(ListWorkbooksParams {
            slug_prefix: None,
            folder: None,
            path_glob: None,
            limit: None,
            offset: None,
            include_paths: None,
        }))
        .await
        .expect("list workbooks")
        .0;
    assert_eq!(list.0.workbooks.len(), 1);
    let workbook_id = list.0.workbooks[0].workbook_id.clone();

    let error = match server
        .sheet_page(Parameters(SheetPageParams {
            workbook_or_fork_id: workbook_id.clone(),
            sheet_name: "Missing".to_string(),
            start_row: 1,
            page_size: 10,
            columns: None,
            columns_by_header: None,
            include_formulas: true,
            include_styles: false,
            include_header: true,
            format: None,
        }))
        .await
    {
        Ok(_) => panic!("missing sheet should error"),
        Err(err) => err,
    };
    assert!(error.message.contains("sheet Missing"));

    let page = server
        .sheet_page(Parameters(SheetPageParams {
            workbook_or_fork_id: workbook_id,
            sheet_name: "Sheet1".to_string(),
            start_row: 1,
            page_size: 10,
            columns: None,
            include_formulas: true,
            include_styles: false,
            columns_by_header: None,
            include_header: true,
            format: Some(SheetPageFormat::Full),
        }))
        .await
        .expect("page fetch")
        .0;
    assert_eq!(page.0.rows.len(), 3);
    let contains_b3 = page
        .0
        .rows
        .iter()
        .flat_map(|row| row.cells.iter())
        .any(|cell| cell.address == "B3");
    assert!(contains_b3);

    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn response_size_guard_rejects_large_payloads() -> Result<()> {
    let workspace = support::TestWorkspace::new();
    let _path = workspace.create_workbook("oversize.xlsx", |book| {
        let sheet = book.sheet_by_name_mut("Sheet1").ok().unwrap();
        for row in 1..=25u32 {
            sheet
                .cell_mut((1u32, row))
                .set_value(format!("Row{}", row));
            sheet.cell_mut((2u32, row)).set_value_number(row as i32);
        }
    });

    let config = workspace.config_with(|cfg| {
        cfg.max_response_bytes = Some(1);
    });
    let server = SpreadsheetServer::new(Arc::new(config)).await?;

    let err = match server
        .list_workbooks(Parameters(ListWorkbooksParams {
            slug_prefix: None,
            folder: None,
            path_glob: None,
            limit: None,
            offset: None,
            include_paths: None,
        }))
        .await
    {
        Ok(_) => panic!("expected response size error"),
        Err(err) => err,
    };

    assert_eq!(err.code, ErrorCode::INVALID_REQUEST);
    assert!(err.message.contains("response too large"));

    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn disabled_tools_return_invalid_request() -> Result<()> {
    let workspace = support::TestWorkspace::new();
    let workbook_path = workspace.create_workbook("locked.xlsx", |_| {});

    let mut enabled = HashSet::new();
    enabled.insert("list_workbooks".to_string());

    let config = workspace.config_with(|cfg| {
        cfg.enabled_tools = Some(enabled);
        cfg.single_workbook = Some(workbook_path.clone());
    });
    let server = SpreadsheetServer::new(Arc::new(config)).await?;

    let list = server
        .list_workbooks(Parameters(ListWorkbooksParams {
            slug_prefix: None,
            folder: None,
            path_glob: None,
            limit: None,
            offset: None,
            include_paths: None,
        }))
        .await?
        .0;
    assert_eq!(list.0.workbooks.len(), 1);
    let workbook_id = list.0.workbooks[0].workbook_id.clone();

    let error = match server
        .sheet_page(Parameters(SheetPageParams {
            workbook_or_fork_id: workbook_id,
            sheet_name: "Sheet1".to_string(),
            start_row: 1,
            page_size: 5,
            columns: None,
            include_formulas: true,
            include_styles: false,
            columns_by_header: None,
            include_header: true,
            format: None,
        }))
        .await
    {
        Ok(_) => panic!("sheet_page should be disabled"),
        Err(err) => err,
    };

    assert_eq!(error.code, ErrorCode::INVALID_REQUEST);
    assert!(
        error
            .message
            .contains("tool 'sheet_page' is disabled by server configuration")
    );

    Ok(())
}

#[cfg(unix)]
#[test]
fn stdio_server_exits_cleanly_on_sigterm_while_stdin_stays_open() -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let workspace = support::TestWorkspace::new();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-spreadsheet-mcp"))
        .args([
            "--workspace-root",
            workspace.root().to_str().unwrap(),
            "--transport",
            "stdio",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    // Complete MCP initialize handshake so the server is inside service.waiting().
    writeln!(
        stdin,
        "{}",
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "sigterm-test", "version": "0" }
            }
        })
    )?;
    stdin.flush()?;
    let mut init_reply = String::new();
    stdout.read_line(&mut init_reply)?;
    assert!(init_reply.contains("\"id\":1"), "unexpected init reply: {init_reply}");
    writeln!(
        stdin,
        "{}",
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        })
    )?;
    stdin.flush()?;

    // Keep stdin open (do NOT drop it) and send SIGTERM.
    let pid = child.id().to_string();
    let kill = Command::new("kill").args(["-TERM", &pid]).status()?;
    assert!(kill.success());

    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("MCP stdio server did not exit within 3s of SIGTERM while stdin remained open");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(stdin);
    assert!(
        status.success(),
        "MCP stdio server should exit cleanly (code 0) on SIGTERM, got: {status}"
    );
    Ok(())
}
