//! [INPUT]: 依赖 project_metadata、写作库稳定 ID、按目标发布记录、fs_paths/markdown/project_paths 解析能力与 std fs
//! [OUTPUT]: 向 crate 提供 default_notes_project、default_inbox_project，恢复 Markdown 中的文稿收藏与置顶元数据，并把旧文稿已归档状态收敛为 archivedAt
//! [POS]: 本地写作库领域，封装扫描、收藏/置顶元数据恢复、保存、偏好、活动记录、监听与回收站
//! [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
use super::document_id::{SheetIdChange, SheetIdRepair};
use super::project_metadata::{
    apply_project_toml_document, project_id_from_toml_document, read_project_toml_document,
};
use super::{INBOX_GROUP_ID, INBOX_PROJECT_ID, NOTES_PROJECT_ID, NOTES_QUICK_GROUP_ID};
use crate::fs_paths::{
    is_hidden_path, is_markdown_file, path_file_stem, safe_file_segment, stable_id_segment,
};
use crate::markdown::{markdown_h1_title, safe_visible_path_segment, ParsedSheetFrontmatter};
use crate::models::{ProjectGoal, ProjectGroup, ProjectWritingBrief, WritingProject, WritingSheet};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

struct IndexedSheetLookup<'a> {
    by_id: HashMap<&'a str, &'a WritingSheet>,
    by_title: HashMap<&'a str, &'a WritingSheet>,
    by_safe_segment: HashMap<String, &'a WritingSheet>,
}

impl<'a> IndexedSheetLookup<'a> {
    fn new(sheets: &'a [WritingSheet]) -> Self {
        let mut by_id = HashMap::with_capacity(sheets.len());
        let mut by_title = HashMap::with_capacity(sheets.len());
        let mut by_safe_segment = HashMap::with_capacity(sheets.len());
        for sheet in sheets {
            by_id.entry(sheet.id.as_str()).or_insert(sheet);
            by_title.entry(sheet.title.as_str()).or_insert(sheet);
            by_safe_segment
                .entry(safe_visible_path_segment(&sheet.title, &sheet.id))
                .or_insert(sheet);
        }
        Self {
            by_id,
            by_title,
            by_safe_segment,
        }
    }

    fn by_id(&self, id: &str) -> Option<&'a WritingSheet> {
        self.by_id.get(id).copied()
    }

    fn by_title(&self, title: &str) -> Option<&'a WritingSheet> {
        self.by_title
            .get(title)
            .copied()
            .or_else(|| self.by_safe_segment.get(title).copied())
    }
}

pub(super) fn scan_local_first_library(
    root: &Path,
    indexed_projects: &[WritingProject],
) -> Result<Vec<WritingProject>, String> {
    let mut repair = SheetIdRepair::disabled();
    scan_local_first_library_with_repair(root, indexed_projects, &mut repair)
}

pub(super) fn scan_local_first_library_repairing_ids(
    root: &Path,
    indexed_projects: &[WritingProject],
) -> Result<(Vec<WritingProject>, Vec<SheetIdChange>), String> {
    let mut repair = SheetIdRepair::enabled();
    let projects = scan_local_first_library_with_repair(root, indexed_projects, &mut repair)?;
    Ok((projects, repair.changes().to_vec()))
}

fn scan_local_first_library_with_repair(
    root: &Path,
    indexed_projects: &[WritingProject],
    repair: &mut SheetIdRepair,
) -> Result<Vec<WritingProject>, String> {
    let mut projects = Vec::new();

    if let Some(inbox) = scan_inbox_area(root, indexed_projects, repair)? {
        projects.push(inbox);
    }

    if let Some(notes) = scan_notes_area(root, indexed_projects, repair)? {
        projects.push(notes);
    }

    let projects_root = root.join("projects");
    if projects_root.exists() {
        for entry in fs::read_dir(&projects_root).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let project_dir = entry.path();
            if !project_dir.is_dir() || is_hidden_path(&project_dir) {
                continue;
            }

            if let Some(project) = scan_project_area(&project_dir, indexed_projects, repair)? {
                if matches!(project.id.as_str(), INBOX_PROJECT_ID | NOTES_PROJECT_ID) {
                    continue;
                }
                projects.push(project);
            }
        }
    }

    Ok(order_projects_by_index(projects, indexed_projects))
}

fn scan_inbox_area(
    root: &Path,
    indexed_projects: &[WritingProject],
    repair: &mut SheetIdRepair,
) -> Result<Option<WritingProject>, String> {
    let inbox_dir = root.join("inbox");
    if !inbox_dir.exists() {
        return Ok(None);
    }
    let indexed = indexed_projects
        .iter()
        .find(|project| project.id == INBOX_PROJECT_ID);
    let mut project = indexed.cloned().unwrap_or_else(default_inbox_project);
    project.id = INBOX_PROJECT_ID.to_string();
    project.title = "收件箱".to_string();
    let group = inbox_group();
    let indexed_sheet_order = project.sheets.clone();
    let indexed_lookup = IndexedSheetLookup::new(&project.sheets);
    let mut sheets = Vec::new();
    collect_markdown_sheets_from_group(
        &inbox_dir,
        &group,
        &project.id,
        &indexed_lookup,
        &mut sheets,
        repair,
    )?;
    project.groups = vec![group];
    project.sheets = order_sheets_by_index(sheets, &indexed_sheet_order);
    Ok(Some(project))
}

fn scan_notes_area(
    root: &Path,
    indexed_projects: &[WritingProject],
    repair: &mut SheetIdRepair,
) -> Result<Option<WritingProject>, String> {
    let notes_dir = root.join("notes");
    if !notes_dir.exists() {
        return Ok(None);
    }

    let indexed = indexed_projects
        .iter()
        .find(|project| project.id == NOTES_PROJECT_ID);
    let mut project = indexed.cloned().unwrap_or_else(default_notes_project);
    project.id = NOTES_PROJECT_ID.to_string();
    project.title = "笔记".to_string();

    let indexed_group_order = project.groups.clone();
    let indexed_sheet_order = project.sheets.clone();
    let indexed_lookup = IndexedSheetLookup::new(&project.sheets);
    let mut groups = Vec::new();
    let mut sheets = Vec::new();

    let mut quick_group = find_group_by_title_or_id(&project, "随手记")
        .or_else(|| find_group_by_title_or_id(&project, "收件箱"))
        .or_else(|| {
            project
                .groups
                .iter()
                .find(|group| group.id == NOTES_QUICK_GROUP_ID || group.id == "notes-inbox")
                .cloned()
        })
        .unwrap_or_else(|| note_group_from_folder("随手记"));
    quick_group.id = NOTES_QUICK_GROUP_ID.to_string();
    quick_group.title = "随手记".to_string();
    quick_group.icon = "notes".to_string();
    collect_markdown_sheets_from_group(
        &notes_dir,
        &quick_group,
        &project.id,
        &indexed_lookup,
        &mut sheets,
        repair,
    )?;
    groups.push(quick_group.clone());

    for entry in fs::read_dir(&notes_dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let group_dir = entry.path();
        if !group_dir.is_dir() || is_hidden_path(&group_dir) {
            continue;
        }

        let group_title = path_file_stem(&group_dir, "随手记");
        let group = if matches!(
            group_title.as_str(),
            "收件箱" | "随手记" | "默认组" | "待整理"
        ) {
            quick_group.clone()
        } else {
            find_group_by_title_or_id(&project, &group_title)
                .unwrap_or_else(|| note_group_from_folder(&group_title))
        };
        collect_markdown_sheets_from_group(
            &group_dir,
            &group,
            &project.id,
            &indexed_lookup,
            &mut sheets,
            repair,
        )?;
        groups.push(group);
    }

    if groups.is_empty() {
        groups.push(note_group_from_folder("随手记"));
    }

    project.groups = order_note_groups_by_index(groups, &indexed_group_order);
    project.sheets = order_sheets_by_index(sheets, &indexed_sheet_order);
    Ok(Some(project))
}

fn scan_project_area(
    project_dir: &Path,
    indexed_projects: &[WritingProject],
    repair: &mut SheetIdRepair,
) -> Result<Option<WritingProject>, String> {
    let folder_title = path_file_stem(project_dir, "未命名项目");
    let toml_document = read_project_toml_document(project_dir);
    let project_id = toml_document
        .as_ref()
        .and_then(project_id_from_toml_document);
    let indexed_project = project_id
        .as_ref()
        .and_then(|id| indexed_projects.iter().find(|item| &item.id == id))
        .or_else(|| {
            indexed_projects
                .iter()
                .find(|item| item.title == folder_title)
        });

    let mut project = indexed_project
        .cloned()
        .unwrap_or_else(|| default_project_from_folder(&folder_title));

    if let Some(project_id) = project_id {
        project.id = project_id;
    }

    if let Some(document) = toml_document.as_ref() {
        apply_project_toml_document(document, &mut project);
    }

    if project.title.trim().is_empty() {
        project.title = folder_title;
    }

    let indexed_group_order = project.groups.clone();
    let indexed_sheet_order = project.sheets.clone();
    let indexed_lookup = IndexedSheetLookup::new(&project.sheets);
    let mut groups = Vec::new();
    let mut sheets = Vec::new();

    let mut default_group = find_group_by_title_or_id(&project, "待整理")
        .or_else(|| find_group_by_title_or_id(&project, "默认组"))
        .or_else(|| {
            project
                .groups
                .iter()
                .find(|group| group.id == "group-default")
                .cloned()
        })
        .unwrap_or_else(|| project_group_from_folder("待整理"));
    default_group.id = "group-default".to_string();
    default_group.title = "待整理".to_string();
    collect_markdown_sheets_from_group(
        project_dir,
        &default_group,
        &project.id,
        &indexed_lookup,
        &mut sheets,
        repair,
    )?;
    groups.push(default_group.clone());

    for entry in fs::read_dir(project_dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let group_dir = entry.path();
        if !group_dir.is_dir() || is_hidden_path(&group_dir) {
            continue;
        }

        let group_title = path_file_stem(&group_dir, "未命名分组");
        if is_project_support_dir(&group_title) {
            continue;
        }

        let group = if matches!(group_title.as_str(), "默认组" | "待整理") {
            default_group.clone()
        } else {
            find_group_by_title_or_id(&project, &group_title)
                .unwrap_or_else(|| project_group_from_folder(&group_title))
        };
        collect_markdown_sheets_from_group(
            &group_dir,
            &group,
            &project.id,
            &indexed_lookup,
            &mut sheets,
            repair,
        )?;
        groups.push(group);
    }

    project.groups = order_groups_by_index(groups, &indexed_group_order);
    project.sheets = order_sheets_by_index(sheets, &indexed_sheet_order);
    Ok(Some(project))
}

fn collect_markdown_sheets_from_group(
    group_dir: &Path,
    group: &ProjectGroup,
    project_id: &str,
    indexed_lookup: &IndexedSheetLookup<'_>,
    sheets: &mut Vec<WritingSheet>,
    repair: &mut SheetIdRepair,
) -> Result<(), String> {
    for entry in fs::read_dir(group_dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.is_dir() || is_hidden_path(&path) || !is_markdown_file(&path) {
            continue;
        }

        let raw = fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let mut sheet = sheet_from_markdown_file(&path, &raw, &group.id, indexed_lookup);
        repair.repair(&path, project_id, &mut sheet)?;
        sheets.push(sheet);
    }

    Ok(())
}

fn sheet_from_markdown_file(
    path: &Path,
    raw: &str,
    group_id: &str,
    indexed_lookup: &IndexedSheetLookup<'_>,
) -> WritingSheet {
    let fallback_title = path_file_stem(path, "未命名文稿");
    let parsed = ParsedSheetFrontmatter::parse(raw);
    let id = parsed.value("id").unwrap_or_else(|| {
        indexed_lookup
            .by_title(&fallback_title)
            .map(|sheet| sheet.id.clone())
            .unwrap_or_else(|| format!("sheet-{}", stable_id_segment(&fallback_title)))
    });
    let indexed = indexed_lookup.by_id(&id);
    let body = parsed.body().to_string();
    let title = parsed
        .value("title")
        .or_else(|| markdown_h1_title(&body))
        .or_else(|| indexed.map(|sheet| sheet.title.clone()))
        .unwrap_or(fallback_title);
    let updated_at = parsed
        .value("updatedAt")
        .or_else(|| indexed.map(|sheet| sheet.updated_at.clone()))
        .unwrap_or_default();
    let legacy_archived = parsed.value("status").as_deref() == Some("已归档")
        || indexed.is_some_and(|sheet| sheet.legacy_status == "已归档");

    WritingSheet {
        id,
        title,
        favorite: parsed
            .value("favorite")
            .map(|value| value == "true")
            .or_else(|| indexed.map(|sheet| sheet.favorite))
            .unwrap_or(false),
        pinned: parsed
            .value("pinned")
            .map(|value| value == "true")
            .or_else(|| indexed.map(|sheet| sheet.pinned))
            .unwrap_or(false),
        group_id: group_id.to_string(),
        legacy_status: String::new(),
        tags: parsed.tags(),
        target_words: parsed
            .value("targetWords")
            .and_then(|value| value.parse::<u32>().ok())
            .or_else(|| indexed.map(|sheet| sheet.target_words))
            .unwrap_or(1000),
        description: parsed
            .value("description")
            .or_else(|| parsed.value("summary"))
            .or_else(|| indexed.map(|sheet| sheet.description.clone()))
            .unwrap_or_default(),
        body,
        created_at: parsed
            .value("createdAt")
            .or_else(|| indexed.map(|sheet| sheet.created_at.clone()))
            .or_else(|| indexed.map(|sheet| sheet.updated_at.clone()))
            .unwrap_or_default(),
        updated_at: updated_at.clone(),
        properties: parsed.properties(),
        archived_at: parsed
            .value("archivedAt")
            .or_else(|| indexed.map(|sheet| sheet.archived_at.clone()))
            .filter(|value| !value.is_empty())
            .or_else(|| legacy_archived.then_some(updated_at))
            .unwrap_or_default(),
        versions: indexed
            .map(|sheet| sheet.versions.clone())
            .unwrap_or_default(),
        publications: {
            let publications = parsed.publications();
            if publications.is_empty() {
                indexed
                    .map(|sheet| sheet.publications.clone())
                    .unwrap_or_default()
            } else {
                publications
            }
        },
    }
}

pub(crate) fn default_notes_project() -> WritingProject {
    WritingProject {
        id: NOTES_PROJECT_ID.to_string(),
        title: "笔记".to_string(),
        icon: "inbox".to_string(),
        icon_color: "#8e8e93".to_string(),
        status: "构思".to_string(),
        project_goal: ProjectGoal::default(),
        groups: vec![note_group_from_folder("随手记")],
        sheets: Vec::new(),
        updated_at: String::new(),
        document_property_definitions: Vec::new(),
        archived_at: String::new(),
        publishing_checklist: Vec::new(),
        export_history: Vec::new(),
        writing_brief: ProjectWritingBrief::default(),
        publishing_binding: None,
    }
}

pub(crate) fn default_inbox_project() -> WritingProject {
    WritingProject {
        id: INBOX_PROJECT_ID.to_string(),
        title: "收件箱".to_string(),
        icon: "inbox".to_string(),
        icon_color: "#8e8e93".to_string(),
        status: "构思".to_string(),
        project_goal: ProjectGoal::default(),
        groups: vec![inbox_group()],
        sheets: Vec::new(),
        updated_at: String::new(),
        document_property_definitions: Vec::new(),
        archived_at: String::new(),
        publishing_checklist: Vec::new(),
        export_history: Vec::new(),
        writing_brief: ProjectWritingBrief::default(),
        publishing_binding: None,
    }
}

fn inbox_group() -> ProjectGroup {
    ProjectGroup {
        id: INBOX_GROUP_ID.to_string(),
        title: "收件箱".to_string(),
        icon: "inbox".to_string(),
        icon_color: "#8e8e93".to_string(),
        description: String::new(),
    }
}

fn default_project_from_folder(title: &str) -> WritingProject {
    WritingProject {
        id: format!("project-{}", stable_id_segment(title)),
        title: title.to_string(),
        icon: "library".to_string(),
        icon_color: "#007aff".to_string(),
        status: "构思".to_string(),
        project_goal: ProjectGoal::default(),
        groups: Vec::new(),
        sheets: Vec::new(),
        updated_at: String::new(),
        document_property_definitions: Vec::new(),
        archived_at: String::new(),
        publishing_checklist: Vec::new(),
        export_history: Vec::new(),
        writing_brief: ProjectWritingBrief::default(),
        publishing_binding: None,
    }
}

pub(super) fn note_group_from_folder(title: &str) -> ProjectGroup {
    let is_quick_notes = matches!(title, "随手记" | "收件箱");
    ProjectGroup {
        id: if is_quick_notes {
            NOTES_QUICK_GROUP_ID.to_string()
        } else {
            format!("note-group-{}", stable_id_segment(title))
        },
        title: if is_quick_notes {
            "随手记".to_string()
        } else {
            title.to_string()
        },
        icon: "notes".to_string(),
        icon_color: if is_quick_notes {
            "#8e8e93".to_string()
        } else {
            String::new()
        },
        description: String::new(),
    }
}

pub(super) fn project_group_from_folder(title: &str) -> ProjectGroup {
    let is_default = matches!(title, "待整理" | "默认组");
    ProjectGroup {
        id: if is_default {
            "group-default".to_string()
        } else {
            format!("group-{}", stable_id_segment(title))
        },
        title: if is_default {
            "待整理".to_string()
        } else {
            title.to_string()
        },
        icon: String::new(),
        icon_color: String::new(),
        description: String::new(),
    }
}

fn find_group_by_title_or_id(project: &WritingProject, title: &str) -> Option<ProjectGroup> {
    let id = safe_file_segment(title);
    project
        .groups
        .iter()
        .find(|group| group.title == title || safe_file_segment(&group.id) == id)
        .cloned()
}

fn dedupe_groups(groups: Vec<ProjectGroup>) -> Vec<ProjectGroup> {
    let mut seen = HashSet::with_capacity(groups.len());
    groups
        .into_iter()
        .filter(|group| seen.insert(group.id.clone()))
        .collect()
}

fn dedupe_sheets(sheets: Vec<WritingSheet>) -> Vec<WritingSheet> {
    let mut seen = HashSet::with_capacity(sheets.len());
    sheets
        .into_iter()
        .filter(|sheet| seen.insert(sheet.id.clone()))
        .collect()
}

fn order_projects_by_index(
    projects: Vec<WritingProject>,
    indexed_projects: &[WritingProject],
) -> Vec<WritingProject> {
    let mut by_id: HashMap<String, WritingProject> = HashMap::with_capacity(projects.len());
    let mut extra = Vec::new();
    for project in projects {
        if by_id.contains_key(&project.id) {
            extra.push(project);
        } else {
            by_id.insert(project.id.clone(), project);
        }
    }
    let mut ordered = Vec::with_capacity(by_id.len() + extra.len());
    for indexed_project in indexed_projects {
        if let Some(project) = by_id.remove(&indexed_project.id) {
            ordered.push(project);
        }
    }
    let mut remaining: Vec<WritingProject> = by_id.into_values().chain(extra).collect();
    remaining.sort_by(|left, right| {
        left.title
            .cmp(&right.title)
            .then_with(|| left.id.cmp(&right.id))
    });
    ordered.extend(remaining);
    ordered
}

fn order_groups_by_index(
    mut groups: Vec<ProjectGroup>,
    indexed_groups: &[ProjectGroup],
) -> Vec<ProjectGroup> {
    groups.sort_by(|left, right| {
        (left.title != "待整理")
            .cmp(&(right.title != "待整理"))
            .then_with(|| left.title.cmp(&right.title))
            .then_with(|| left.id.cmp(&right.id))
    });
    let deduped = dedupe_groups(groups);
    let mut by_id: HashMap<String, usize> = HashMap::with_capacity(deduped.len());
    for (index, group) in deduped.iter().enumerate() {
        by_id.insert(group.id.clone(), index);
    }
    let mut slots: Vec<Option<ProjectGroup>> = deduped.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(slots.len());
    for indexed_group in indexed_groups {
        if let Some(&index) = by_id.get(&indexed_group.id) {
            if let Some(group) = slots[index].take() {
                ordered.push(group);
            }
        }
    }
    ordered.extend(slots.into_iter().flatten());
    ordered
}

fn order_sheets_by_index(
    mut sheets: Vec<WritingSheet>,
    indexed_sheets: &[WritingSheet],
) -> Vec<WritingSheet> {
    sheets.sort_by(|left, right| {
        left.title
            .cmp(&right.title)
            .then_with(|| left.id.cmp(&right.id))
    });
    let deduped = dedupe_sheets(sheets);
    let mut by_id: HashMap<String, usize> = HashMap::with_capacity(deduped.len());
    for (index, sheet) in deduped.iter().enumerate() {
        by_id.insert(sheet.id.clone(), index);
    }
    let mut slots: Vec<Option<WritingSheet>> = deduped.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(slots.len());
    for indexed_sheet in indexed_sheets {
        if let Some(&index) = by_id.get(&indexed_sheet.id) {
            if let Some(sheet) = slots[index].take() {
                ordered.push(sheet);
            }
        }
    }
    ordered.extend(slots.into_iter().flatten());
    ordered
}

fn order_note_groups_by_index(
    groups: Vec<ProjectGroup>,
    indexed_groups: &[ProjectGroup],
) -> Vec<ProjectGroup> {
    let ordered_groups = order_groups_by_index(groups, indexed_groups);
    let mut inbox_group = None;
    let mut other_groups = Vec::new();
    for group in ordered_groups {
        if group.id == NOTES_QUICK_GROUP_ID {
            inbox_group = Some(group);
        } else {
            other_groups.push(group);
        }
    }
    if let Some(group) = inbox_group {
        let mut groups = vec![group];
        groups.extend(other_groups);
        groups
    } else {
        other_groups
    }
}

fn is_project_support_dir(name: &str) -> bool {
    matches!(name, "assets" | "references" | "exports" | "sheets")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("loby-library-scan-{name}-{}", std::process::id()))
    }

    #[test]
    fn new_filesystem_entries_are_sorted_and_hidden_markdown_is_ignored() -> Result<(), String> {
        let root = test_root("deterministic");
        if root.exists() {
            fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        }
        let alpha = root.join("projects").join("Project Alpha");
        let beta = root.join("projects").join("Project Beta");
        fs::create_dir_all(alpha.join("Group Beta")).map_err(|error| error.to_string())?;
        fs::create_dir_all(alpha.join("Group Alpha")).map_err(|error| error.to_string())?;
        fs::create_dir_all(alpha.join(".Hidden Group")).map_err(|error| error.to_string())?;
        fs::create_dir_all(alpha.join("assets")).map_err(|error| error.to_string())?;
        fs::create_dir_all(&beta).map_err(|error| error.to_string())?;

        fs::write(alpha.join("Zulu.md"), "# Zulu\n\nRoot sheet")
            .map_err(|error| error.to_string())?;
        fs::write(alpha.join(".Hidden.md"), "# Hidden root").map_err(|error| error.to_string())?;
        fs::write(alpha.join("README.md"), "# Support readme")
            .map_err(|error| error.to_string())?;
        fs::write(alpha.join("Group Beta").join("Beta.md"), "# Beta")
            .map_err(|error| error.to_string())?;
        fs::write(alpha.join("Group Alpha").join("Alpha.md"), "# Alpha")
            .map_err(|error| error.to_string())?;
        fs::write(
            alpha.join(".Hidden Group").join("Hidden.md"),
            "# Hidden group",
        )
        .map_err(|error| error.to_string())?;
        fs::write(alpha.join("assets").join("Asset.md"), "# Asset support")
            .map_err(|error| error.to_string())?;
        fs::write(beta.join("Beta.md"), "# Project Beta Sheet")
            .map_err(|error| error.to_string())?;

        let projects = scan_local_first_library(&root, &[])?;

        assert_eq!(
            projects
                .iter()
                .map(|project| project.title.as_str())
                .collect::<Vec<_>>(),
            vec!["Project Alpha", "Project Beta"]
        );
        let alpha_project = &projects[0];
        assert_eq!(
            alpha_project
                .groups
                .iter()
                .map(|group| group.title.as_str())
                .collect::<Vec<_>>(),
            vec!["待整理", "Group Alpha", "Group Beta"]
        );
        assert_eq!(
            alpha_project
                .sheets
                .iter()
                .map(|sheet| sheet.title.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "Beta", "Zulu"]
        );

        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        Ok(())
    }

    #[test]
    fn indexed_project_and_sheet_order_remains_authoritative() {
        let indexed_alpha = default_project_from_folder("Alpha");
        let indexed_beta = default_project_from_folder("Beta");
        let ordered_projects = order_projects_by_index(
            vec![indexed_alpha.clone(), indexed_beta.clone()],
            &[indexed_beta.clone(), indexed_alpha.clone()],
        );
        assert_eq!(
            ordered_projects
                .iter()
                .map(|project| project.id.as_str())
                .collect::<Vec<_>>(),
            vec![indexed_beta.id.as_str(), indexed_alpha.id.as_str()]
        );

        let mut alpha_sheet = empty_sheet("sheet-alpha", "Alpha");
        let beta_sheet = empty_sheet("sheet-beta", "Beta");
        alpha_sheet.body = "new body".to_string();
        let ordered_sheets = order_sheets_by_index(
            vec![alpha_sheet.clone(), beta_sheet.clone()],
            &[beta_sheet.clone(), alpha_sheet.clone()],
        );
        assert_eq!(
            ordered_sheets
                .iter()
                .map(|sheet| sheet.id.as_str())
                .collect::<Vec<_>>(),
            vec![beta_sheet.id.as_str(), alpha_sheet.id.as_str()]
        );
        assert_eq!(ordered_sheets[1].body, "new body");
    }

    #[test]
    fn legacy_archived_status_becomes_archived_at_and_is_not_written_back() {
        let project = default_project_from_folder("Project");
        let raw = "---\ntitle: 旧文稿\nupdatedAt: 2026-07-30 10:00:00\nloby:\n  id: legacy-sheet\n  pinned: true\n  status: 已归档\n---\n\n# 正文";
        let lookup = IndexedSheetLookup::new(&project.sheets);
        let sheet = sheet_from_markdown_file(Path::new("旧文稿.md"), raw, "group", &lookup);

        assert_eq!(sheet.archived_at, "2026-07-30 10:00:00");
        assert!(sheet.pinned);
        assert!(sheet.legacy_status.is_empty());
        assert!(!crate::markdown::render_sheet_markdown(&sheet).contains("status:"));
    }

    fn empty_sheet(id: &str, title: &str) -> WritingSheet {
        WritingSheet {
            id: id.to_string(),
            title: title.to_string(),
            favorite: false,
            pinned: false,
            group_id: "group".to_string(),
            legacy_status: String::new(),
            tags: Vec::new(),
            target_words: 0,
            description: String::new(),
            body: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            properties: Default::default(),
            archived_at: String::new(),
            versions: Vec::new(),
            publications: Default::default(),
        }
    }
}
