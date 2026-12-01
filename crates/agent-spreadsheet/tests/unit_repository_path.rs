use std::fs;
use std::sync::Arc;

use anyhow::Result;
use agent_spreadsheet as agent_spreadsheet_mcp;
use agent_spreadsheet_mcp::model::WorkbookId;
use agent_spreadsheet_mcp::repository::{PathWorkspaceRepository, WorkbookRepository};
use agent_spreadsheet_mcp::tools::filters::WorkbookFilter;
use agent_spreadsheet_mcp::utils::hash_path_metadata;

mod support;

fn make_repo(config: Arc<agent_spreadsheet_mcp::config::ServerConfig>) -> PathWorkspaceRepository {
    #[cfg(feature = "recalc")]
    {
        PathWorkspaceRepository::new(config, None)
    }
    #[cfg(not(feature = "recalc"))]
    {
        PathWorkspaceRepository::new(config)
    }
}

#[test]
fn path_repo_stable_id_and_revision_behavior() -> Result<()> {
    let workspace = support::TestWorkspace::new();
    let path = workspace.create_workbook("finance/model.xlsx", |book| {
        let sheet = book.sheet_by_name_mut("Sheet1").ok().unwrap();
        sheet.cell_mut("A1").set_value_number(10);
        sheet.cell_mut("A2").set_formula("A1*2");
    });

    let config = Arc::new(workspace.config());
    let repo = make_repo(config);

    let list1 = repo.list(&WorkbookFilter::default())?;
    assert_eq!(list1.workbooks.len(), 1);
    let first = &list1.workbooks[0];
    let stable_id_1 = first.workbook_id.clone();
    let revision_1 = first.revision_id.clone().expect("revision id");

    // Legacy path+metadata ID still resolves as compatibility alias.
    let legacy = hash_path_metadata(&path, &fs::metadata(&path)?);
    let resolved_legacy = repo.resolve(&WorkbookId(legacy))?;
    assert_eq!(resolved_legacy.workbook_id, stable_id_1);

    // Mutate workbook content in place.
    let mut book = umya_spreadsheet::reader::xlsx::read(&path)?;
    let sheet = book.sheet_by_name_mut("Sheet1").ok().unwrap();
    sheet.cell_mut("A1").set_value_number(33);
    umya_spreadsheet::writer::xlsx::write(&book, &path)?;

    let list2 = repo.list(&WorkbookFilter::default())?;
    assert_eq!(list2.workbooks.len(), 1);
    let second = &list2.workbooks[0];
    let stable_id_2 = second.workbook_id.clone();
    let revision_2 = second.revision_id.clone().expect("revision id");

    assert_eq!(stable_id_1, stable_id_2, "stable id should not churn");
    assert_ne!(revision_1, revision_2, "revision id should track content");

    // Short id should resolve to canonical stable id.
    let resolved_short = repo.resolve(&WorkbookId(first.short_id.clone()))?;
    assert_eq!(resolved_short.workbook_id, stable_id_1);
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn open_workbook_reloads_after_on_disk_replacement_with_and_without_list() -> Result<()> {
    let workspace = support::TestWorkspace::new();
    let path = workspace.create_workbook("live.xlsx", |book| {
        let sheet = book.sheet_by_name_mut("Sheet1").ok().unwrap();
        sheet.cell_mut("A1").set_value("v1");
    });

    let state = workspace.app_state();
    let id = state
        .list_workbooks(WorkbookFilter::default())?
        .workbooks[0]
        .workbook_id
        .clone();

    let first = state.open_workbook(&id).await?;
    assert_eq!(
        first
            .with_sheet("Sheet1", |s| s.cell("A1").unwrap().value().to_string())?,
        "v1"
    );

    // Replace via atomic rename (like Save / upload) and call list_workbooks first
    let tmp = workspace.path("live.v2.xlsx");
    let mut book = umya_spreadsheet::reader::xlsx::read(&path)?;
    book.sheet_by_name_mut("Sheet1")
        .ok()
        .unwrap()
        .cell_mut("A1")
        .set_value("v2-longer-content");
    umya_spreadsheet::writer::xlsx::write(&book, &tmp)?;
    fs::rename(&tmp, &path)?;

    let listed = state.list_workbooks(WorkbookFilter::default())?;
    let rev_v2 = listed.workbooks[0].revision_id.clone().unwrap();
    assert_ne!(rev_v2, first.revision_id);

    let second = state.open_workbook(&id).await?;
    assert_eq!(second.revision_id, rev_v2);
    assert_eq!(
        second
            .with_sheet("Sheet1", |s| s.cell("A1").unwrap().value().to_string())?,
        "v2-longer-content"
    );

    // Replace again WITHOUT calling list_workbooks first
    let tmp3 = workspace.path("live.v3.xlsx");
    book.sheet_by_name_mut("Sheet1")
        .ok()
        .unwrap()
        .cell_mut("A1")
        .set_value("v3-direct-open-reload");
    umya_spreadsheet::writer::xlsx::write(&book, &tmp3)?;
    fs::rename(&tmp3, &path)?;

    let third = state.open_workbook(&id).await?;
    assert_ne!(third.revision_id, second.revision_id);
    assert_eq!(
        third
            .with_sheet("Sheet1", |s| s.cell("A1").unwrap().value().to_string())?,
        "v3-direct-open-reload"
    );
    Ok(())
}
