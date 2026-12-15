//! [INPUT]: 依赖 native 各领域公开/测试边界、临时文件系统与纯协议构造器
//! [OUTPUT]: 提供索引增量与全量字节对照、文稿与版本重载以及跨 library、agent、publishing、resources 等原生契约的集成回归覆盖
//! [POS]: native composition 的跨领域测试入口；模块内单一职责测试优先留在各自文件
//! [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
use crate::library::trash::{
    clean_empty_sheets, clear_library_trash_at, list_library_trash, move_project_to_trash,
    move_sheet_to_trash, move_sheets_to_trash, restore_trash_entry, SheetTrashTarget,
};
use crate::library::{
    canonical_sheet_id_from_uuid_bytes, default_inbox_project, default_notes_project,
    load_library_from_path, move_project_group_files_to_default_at, rebuild_library_index_at,
    rename_project_group_folder_at, save_document_to_path, save_library_metadata_to_path,
    save_library_to_path, unix_timestamp, INBOX_GROUP_ID, INBOX_PROJECT_ID, NOTES_PROJECT_ID,
    NOTES_QUICK_GROUP_ID,
};
use crate::markdown::*;
use crate::models::*;
use std::fs;

fn sample_sheet() -> WritingSheet {
    WritingSheet {
        id: "sheet-1".to_string(),
        title: "测试卡片".to_string(),
        favorite: false,
        pinned: false,
        group_id: "group-main".to_string(),
        legacy_status: String::new(),
        tags: vec!["写作".to_string()],
        target_words: 1200,
        description: "摘要".to_string(),
        body: "# 正文\n\n内容".to_string(),
        created_at: "2026-07-04T11:00:00.000Z".to_string(),
        updated_at: "2026-07-04".to_string(),
        properties: std::collections::BTreeMap::from([(
            "阶段".to_string(),
            serde_json::Value::String("写作中".to_string()),
        )]),
        archived_at: String::new(),
        versions: Vec::new(),
        publications: std::collections::BTreeMap::from([(
            "github-blog".to_string(),
            PublishingTargetPublication {
                target_kind: "githubHugoBlog".to_string(),
                source_id: "sheet-1".to_string(),
                slug: "test-card-sheet-1".to_string(),
                url: "https://blog.example.com/posts/test-card-sheet-1/".to_string(),
                last_commit_sha: "abc123".to_string(),
                last_published_at: "2026-07-24T10:00:00.000Z".to_string(),
                source_hash: "source-hash".to_string(),
                source_revision: "fnv1a-12345678".to_string(),
                draft: false,
                app_id: String::new(),
                media_id: String::new(),
            },
        )]),
    }
}

#[test]
fn render_sheet_markdown_adds_loby_frontmatter() {
    let mut sheet = sample_sheet();
    sheet.favorite = true;
    sheet.pinned = true;
    let rendered = render_sheet_markdown(&sheet);
    assert!(rendered.starts_with("---\n"));
    assert!(rendered.contains("title: 测试卡片"));
    assert!(rendered.contains("阶段: 写作中"));
    assert!(!rendered.contains("lobySheet"));
    assert!(rendered.contains("description: 摘要"));
    assert!(rendered.contains("loby:"));
    assert!(rendered.contains("  favorite: true"));
    assert!(rendered.contains("  pinned: true"));
    assert!(!rendered.contains("status:"));
    assert!(rendered.contains("tags:\n- 写作"));
    assert!(rendered.contains("createdAt: 2026-07-04 11:00:00"));
    assert!(rendered.contains("updatedAt: 2026-07-04"));
    assert!(!rendered.contains("\n  createdAt:"));
    assert!(!rendered.contains("\n  updatedAt:"));
    assert!(rendered.contains("publications:"));
    assert!(rendered.contains("github-blog:"));
    assert!(rendered.contains("slug: test-card-sheet-1"));
    assert!(rendered.contains("sourceRevision: fnv1a-12345678"));
    assert!(!rendered.contains("\n  type:"));
    assert!(rendered.ends_with("# 正文\n\n内容"));
}

#[test]
fn native_and_cli_share_the_document_contract_fixture() {
    let contract: serde_json::Value = serde_json::from_str(include_str!(
        "../../cli/test/fixtures/document-contract.json"
    ))
    .expect("shared document contract fixture must be valid JSON");
    let bytes = contract["uuidBytes"]
        .as_array()
        .expect("uuidBytes must be an array")
        .iter()
        .map(|value| value.as_u64().expect("uuid byte must be numeric") as u8)
        .collect::<Vec<_>>()
        .try_into()
        .expect("uuidBytes must contain 16 bytes");
    let expected_id = contract["sheetId"]
        .as_str()
        .expect("sheetId must be a string");
    assert_eq!(canonical_sheet_id_from_uuid_bytes(bytes), expected_id);

    let mut sheet = sample_sheet();
    sheet.id = expected_id.to_string();
    sheet.title = contract["title"].as_str().unwrap().to_string();
    sheet.group_id = contract["groupId"].as_str().unwrap().to_string();
    sheet.target_words = contract["targetWords"].as_u64().unwrap() as u32;
    sheet.created_at = contract["timestamp"].as_str().unwrap().to_string();
    sheet.updated_at = contract["timestamp"].as_str().unwrap().to_string();
    sheet.body = contract["body"].as_str().unwrap().trim_end().to_string();
    sheet.tags.clear();
    sheet.description.clear();
    sheet.properties.clear();
    sheet.publications.clear();

    let rendered = render_sheet_markdown(&sheet);
    let frontmatter = rendered
        .strip_prefix("---\n")
        .and_then(|value| value.split_once("\n---\n\n"))
        .map(|(value, _)| value)
        .expect("rendered sheet must contain frontmatter");
    let metadata: serde_yaml::Value =
        serde_yaml::from_str(frontmatter).expect("rendered frontmatter must be valid YAML");
    assert_eq!(metadata["title"].as_str(), contract["title"].as_str());
    assert_eq!(
        metadata["createdAt"].as_str(),
        contract["timestamp"].as_str()
    );
    assert_eq!(
        metadata["updatedAt"].as_str(),
        contract["timestamp"].as_str()
    );
    assert_eq!(metadata["loby"]["id"].as_str(), Some(expected_id));
    assert_eq!(
        metadata["loby"]["groupId"].as_str(),
        contract["groupId"].as_str()
    );
    assert_eq!(
        metadata["loby"]["targetWords"].as_u64(),
        contract["targetWords"].as_u64()
    );
    for key in contract["forbiddenFrontmatterKeys"].as_array().unwrap() {
        assert!(metadata.get(key.as_str().unwrap()).is_none());
    }
}

#[test]
fn strip_loby_frontmatter_removes_only_loby_metadata() {
    let rendered = render_sheet_markdown(&sample_sheet());
    assert_eq!(strip_loby_frontmatter(&rendered), "# 正文\n\n内容");
}

#[test]
fn strip_frontmatter_exposes_only_the_document_body() {
    let user_markdown = "---\ntitle: User Metadata\n---\n\n# Keep";
    assert_eq!(strip_loby_frontmatter(user_markdown), "# Keep");
    let raw = "---\ntitle: User Metadata\ntags:\n  - writing\n---\n\n# Keep";
    assert_eq!(sheet_frontmatter_tags(raw), ["writing"]);
    assert!(!sheet_frontmatter_properties(raw).contains_key("tags"));
}

#[test]
fn render_project_readme_links_sheets() {
    let project = sample_project();
    let rendered = render_project_readme(&project);
    assert!(rendered.contains("lobyProject: true"));
    assert!(rendered.contains("## Writing Brief"));
    assert!(rendered.contains("Audience: 专业写作者"));
    assert!(rendered.contains("[测试卡片](正文/测试卡片.md)"));
    assert!(rendered.contains("[Assets](assets/)"));
    assert!(rendered.contains("[References](references/)"));
    assert!(rendered.contains("[Exports](exports/)"));
    assert!(!rendered.contains("targetPlatform:"));
    assert!(!rendered.contains("- Status:"));
}

#[test]
fn render_project_toml_writes_readable_project_metadata() {
    let mut project = sample_project();
    project.sheets[0].archived_at = "2026-07-30 10:00:00".to_string();
    project.sheets[0].favorite = true;
    project.sheets[0].pinned = true;
    let rendered = render_project_toml(&project);
    assert!(rendered.contains("[loby]"));
    assert!(rendered.contains("project = true"));
    assert!(rendered.contains("[project]"));
    assert!(rendered.contains("title = \"项目\""));
    assert!(rendered.contains("icon = \"article\""));
    assert!(rendered.contains("iconColor = \"#007aff\""));
    assert!(rendered.contains("status = \"构思\""));
    assert!(rendered.contains("tags = [\"写作\"]"));
    assert!(rendered.contains("[projectGoal]"));
    assert!(rendered.contains("unit = \"articles\""));
    assert!(rendered.contains("target = 12"));
    assert!(rendered.contains("[[documentPropertyDefinitions]]"));
    assert!(rendered.contains("key = \"targetWords\""));
    assert!(rendered.contains("defaultValueJson = \"1800\""));
    assert!(rendered.contains("locked = true"));
    assert!(rendered.contains("type = \"checkbox\""));
    assert!(rendered.contains("[writingBrief]"));
    assert!(rendered.contains("audience = \"专业写作者\""));
    assert!(!rendered.contains("[blogPublishing]"));
    assert!(rendered.contains("[publishing]"));
    assert!(rendered.contains("targetId = \"github-docs-help\""));
    assert!(rendered.contains("[[publishingGroups]]"));
    assert!(rendered.contains("[[sheets]]"));
    assert!(rendered.contains("path = \"正文/测试卡片.md\""));
    let sheet_section = rendered
        .split("[[sheets]]")
        .nth(1)
        .and_then(|section| section.split("[[publishingChecklist]]").next())
        .unwrap_or_default();
    assert!(!sheet_section.contains("status ="));
    assert!(sheet_section.contains("archivedAt = \"2026-07-30 10:00:00\""));
    assert!(sheet_section.contains("favorite = true"));
    assert!(sheet_section.contains("pinned = true"));
    assert!(!rendered.contains("type = \"正文\""));
    assert!(rendered.contains("[[publishingChecklist]]"));
    assert!(rendered.contains("done = true"));
    assert!(rendered.contains("[[exportHistory]]"));
    assert!(rendered.contains("filename = \"project.md\""));
    let project_section = rendered.split("[projectGoal]").next().unwrap_or(&rendered);
    assert!(!project_section.contains("targetWords ="));
    assert!(!project_section.contains("tags ="));
}

#[test]
fn quote_toml_escapes_control_characters() {
    assert_eq!(
        quote_toml("A \"quote\"\nC:\\Path"),
        "\"A \\\"quote\\\"\\nC:\\\\Path\""
    );
}

#[test]
fn quote_yaml_prefers_plain_scalars_when_safe() {
    assert_eq!(quote_yaml("测试卡片"), "测试卡片");
    assert_eq!(quote_yaml("2026-07-04 11:00:00"), "2026-07-04 11:00:00");
    assert_eq!(quote_yaml("A: value"), "\"A: value\"");
    assert_eq!(quote_yaml("#007aff"), "\"#007aff\"");
}

#[test]
fn save_library_writes_visible_folder_first_markdown() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-folder-first-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut notes = default_notes_project();
    notes.sheets = vec![WritingSheet {
        id: "note-1".to_string(),
        title: "随手记".to_string(),
        favorite: false,
        pinned: false,
        group_id: NOTES_QUICK_GROUP_ID.to_string(),
        legacy_status: String::new(),
        tags: Vec::new(),
        target_words: 0,
        description: String::new(),
        body: "这是一个临时想法。".to_string(),
        created_at: "2026-07-04T11:00:00.000Z".to_string(),
        updated_at: "2026-07-04".to_string(),
        properties: std::collections::BTreeMap::new(),
        archived_at: String::new(),
        versions: Vec::new(),
        publications: Default::default(),
    }];
    let mut inbox = default_inbox_project();
    inbox.sheets = vec![WritingSheet {
        id: "inbox-1".to_string(),
        title: "待归类文稿".to_string(),
        group_id: INBOX_GROUP_ID.to_string(),
        body: "准备继续写。".to_string(),
        ..sample_sheet()
    }];

    let mut project = sample_project();
    project.sheets[0].favorite = true;
    save_library_to_path(root.clone(), vec![project, inbox, notes])?;

    assert!(root
        .join("projects")
        .join("项目")
        .join("正文")
        .join("测试卡片.md")
        .exists());
    assert!(root.join("notes").join("随手记").join("随手记.md").exists());
    assert!(root.join("inbox").join("待归类文稿.md").is_file());
    assert!(root.join(".loby").join("library.json").exists());
    assert!(!root.join("library.json").exists());
    assert!(!root
        .join("projects")
        .join("项目")
        .join("project.json")
        .exists());

    let loaded = load_library_from_path(root.clone())?;
    assert!(loaded.iter().any(|project| {
        project.title == "项目"
            && project
                .document_property_definitions
                .iter()
                .any(|definition| {
                    definition.key == "targetWords"
                        && definition.default_value == Some(serde_json::json!(1800))
                        && definition.locked
                })
            && project.sheets.iter().any(|sheet| {
                sheet.title == "测试卡片"
                    && sheet.favorite
                    && sheet.properties.get("阶段") == Some(&serde_json::json!("写作中"))
            })
    }));
    assert!(loaded.iter().any(|project| project.id == NOTES_PROJECT_ID
        && project.sheets.iter().any(|sheet| sheet.title == "随手记")));
    assert!(loaded.iter().any(|project| project.id == INBOX_PROJECT_ID
        && project
            .sheets
            .iter()
            .any(|sheet| sheet.title == "待归类文稿")));

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn save_document_writes_only_the_target_revision_and_relocates_by_stable_id() -> Result<(), String>
{
    let root = std::env::temp_dir().join(format!(
        "loby-document-save-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let project = sample_project();
    save_library_to_path(root.clone(), vec![project.clone()])?;
    let old_path = root
        .join("projects")
        .join("项目")
        .join("正文")
        .join("测试卡片.md");
    assert!(old_path.is_file());

    let mut sheet = project.sheets[0].clone();
    sheet.title = "重命名后的文稿".to_string();
    sheet.body = "# 重命名后的文稿\n\n这是最新正文。".to_string();
    let receipt = save_document_to_path(
        root.clone(),
        DocumentProjectContext {
            id: project.id,
            title: project.title,
            groups: project.groups,
        },
        sheet,
        7,
    )?;

    let new_path = root
        .join("projects")
        .join("项目")
        .join("正文")
        .join("重命名后的文稿.md");
    assert_eq!(receipt.revision, 7);
    assert!(receipt.written);
    assert_eq!(receipt.path, new_path.display().to_string());
    assert!(!old_path.exists());
    assert!(fs::read_to_string(&new_path)
        .map_err(|error| error.to_string())?
        .ends_with("# 重命名后的文稿\n\n这是最新正文。"));

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn metadata_save_never_overwrites_canonical_markdown_body() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-metadata-save-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut project = sample_project();
    save_library_to_path(root.clone(), vec![project.clone()])?;
    project.sheets[0].body = "不应写入 Markdown 的索引正文".to_string();
    project.sheets[0].versions.push(SheetVersion {
        id: "version-metadata".to_string(),
        title: "索引历史版本".to_string(),
        body: "需要保留的历史正文".to_string(),
        created_at: "2026-07-29T12:00:00.000Z".to_string(),
        word_count: 8,
        source: "manual".to_string(),
        reason: "测试".to_string(),
    });

    save_library_metadata_to_path(root.clone(), vec![project])?;

    let markdown = fs::read_to_string(
        root.join("projects")
            .join("项目")
            .join("正文")
            .join("测试卡片.md"),
    )
    .map_err(|error| error.to_string())?;
    assert!(markdown.ends_with("# 正文\n\n内容"));
    assert!(!markdown.contains("不应写入 Markdown 的索引正文"));
    let index = fs::read_to_string(root.join(".loby").join("library.json"))
        .map_err(|error| error.to_string())?;
    let indexed: Vec<WritingProject> =
        serde_json::from_str(&index).map_err(|error| error.to_string())?;
    assert!(indexed[0].sheets[0].body.is_empty());
    assert_eq!(indexed[0].sheets[0].versions[0].body, "需要保留的历史正文");

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn save_library_moves_known_sheet_paths_without_sweeping_untracked_markdown() -> Result<(), String>
{
    let root = std::env::temp_dir().join(format!(
        "loby-precise-sheet-relocation-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut source = sample_project();
    save_library_to_path(root.clone(), vec![source.clone()])?;
    let source_path = root
        .join("projects")
        .join("项目")
        .join("正文")
        .join("测试卡片.md");
    assert!(source_path.is_file());

    let mut moved_sheet = source.sheets.remove(0);
    moved_sheet.title = "迁移后的文稿".to_string();
    moved_sheet.group_id = "group-target".to_string();
    let mut target = sample_project();
    target.id = "project-target".to_string();
    target.title = "目标项目".to_string();
    target.groups = vec![ProjectGroup {
        id: "group-target".to_string(),
        title: "发布".to_string(),
        icon: "article".to_string(),
        icon_color: "#007aff".to_string(),
        description: String::new(),
    }];
    target.sheets = vec![moved_sheet];

    save_library_to_path(root.clone(), vec![source.clone(), target.clone()])?;
    let target_path = root
        .join("projects")
        .join("目标项目")
        .join("发布")
        .join("迁移后的文稿.md");
    assert!(!source_path.exists());
    assert!(target_path.is_file());
    let moved_markdown = fs::read_to_string(&target_path).map_err(|error| error.to_string())?;
    assert!(moved_markdown.contains("description: 摘要"));
    assert!(!moved_markdown.contains("lobySheet"));

    target.sheets.clear();
    save_library_to_path(root.clone(), vec![source, target])?;
    assert!(target_path.is_file());

    fs::remove_dir_all(root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn save_library_does_not_overwrite_unrecognized_frontmatter() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-legacy-sheet-path-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let group_dir = root.join("projects").join("项目").join("正文");
    fs::create_dir_all(&group_dir).map_err(|error| error.to_string())?;
    fs::write(
        group_dir.join("测试卡片.md"),
        "---\ntitle: 测试卡片\nnibvaSheet: true\nnibva:\n  id: sheet-1\n  groupId: group-main\n---\n\n# 旧正文",
    )
    .map_err(|error| error.to_string())?;

    save_library_to_path(root.clone(), vec![sample_project()])?;

    let original = group_dir.join("测试卡片.md");
    let canonical = group_dir.join("测试卡片 2.md");
    assert!(original.is_file());
    assert!(canonical.is_file());
    assert!(fs::read_to_string(original)
        .map_err(|error| error.to_string())?
        .contains("nibvaSheet: true"));
    let rendered = fs::read_to_string(canonical).map_err(|error| error.to_string())?;
    assert!(!rendered.contains("lobySheet"));
    assert!(!rendered.contains("nibvaSheet"));
    assert!(!rendered.contains("nibva:"));

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn library_index_keeps_metadata_without_duplicating_markdown_body() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-metadata-only-index-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut project = sample_project();
    project.sheets[0].versions.push(SheetVersion {
        id: "version-1".to_string(),
        title: "历史版本".to_string(),
        body: "历史正文".to_string(),
        created_at: "2026-07-29T10:00:00.000Z".to_string(),
        word_count: 4,
        source: "manual".to_string(),
        reason: "测试".to_string(),
    });
    save_library_to_path(root.clone(), vec![project])?;

    let index = fs::read_to_string(root.join(".loby").join("library.json"))
        .map_err(|error| error.to_string())?;
    let indexed: Vec<WritingProject> =
        serde_json::from_str(&index).map_err(|error| error.to_string())?;
    assert!(indexed[0].sheets[0].body.is_empty());
    assert_eq!(indexed[0].sheets[0].versions[0].body, "历史正文");

    let loaded = load_library_from_path(root.clone())?;
    assert_eq!(loaded[0].sheets[0].body, "# 正文\n\n内容");
    assert_eq!(loaded[0].sheets[0].versions[0].body, "历史正文");

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn save_library_creates_empty_note_group_folders() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-empty-note-group-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    save_library_to_path(root.clone(), vec![default_notes_project()])?;

    assert!(root.join("notes").join("随手记").is_dir());

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn save_library_creates_empty_project_group_folders() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-empty-project-group-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut project = sample_project();
    project.groups.push(ProjectGroup {
        id: "group-empty".to_string(),
        title: "麦先生说《道德经》".to_string(),
        icon: "brain".to_string(),
        icon_color: "#007aff".to_string(),
        description: String::new(),
    });
    save_library_to_path(root.clone(), vec![project, default_notes_project()])?;

    let group_dir = root
        .join("projects")
        .join("项目")
        .join("麦先生说《道德经》");
    assert!(group_dir.is_dir());
    assert!(load_library_from_path(root.clone())?.iter().any(|project| {
        project
            .groups
            .iter()
            .any(|group| group.title == "麦先生说《道德经》")
    }));

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn rename_project_group_folder_preserves_documents() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-rename-project-group-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut project = sample_project();
    project.groups.insert(
        0,
        ProjectGroup {
            id: "group-default".to_string(),
            title: "待整理".to_string(),
            icon: "inbox".to_string(),
            icon_color: "#007aff".to_string(),
            description: String::new(),
        },
    );
    save_library_to_path(root.clone(), vec![project])?;

    let old_dir = root.join("projects").join("项目").join("正文");
    let new_dir = root.join("projects").join("项目").join("已发布");
    assert!(old_dir.join("测试卡片.md").exists());

    rename_project_group_folder_at(
        root.clone(),
        "project-1",
        "项目",
        "group-main",
        "正文",
        "已发布",
    )?;

    assert!(!old_dir.exists());
    assert!(new_dir.join("测试卡片.md").exists());

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn move_project_group_files_to_default_rejects_unmanaged_files() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-delete-project-group-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut project = sample_project();
    project.groups.insert(
        0,
        ProjectGroup {
            id: "group-default".to_string(),
            title: "待整理".to_string(),
            icon: "inbox".to_string(),
            icon_color: "#007aff".to_string(),
            description: String::new(),
        },
    );
    save_library_to_path(root.clone(), vec![project])?;
    let source = root.join("projects").join("项目").join("正文");
    fs::write(source.join("README.txt"), "不要自动删除").map_err(|error| error.to_string())?;

    let error = move_project_group_files_to_default_at(
        root.clone(),
        "project-1",
        "项目",
        "group-main",
        "正文",
        "group-default",
        "待整理",
    )
    .expect_err("unmanaged files must block group deletion");

    assert!(error.contains("未管理"));
    assert!(source.join("测试卡片.md").exists());
    assert!(source.join("README.txt").exists());

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn move_project_group_files_to_default_moves_markdown_and_removes_source() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-move-project-group-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut project = sample_project();
    project.groups.insert(
        0,
        ProjectGroup {
            id: "group-default".to_string(),
            title: "待整理".to_string(),
            icon: "inbox".to_string(),
            icon_color: "#007aff".to_string(),
            description: String::new(),
        },
    );
    save_library_to_path(root.clone(), vec![project])?;

    move_project_group_files_to_default_at(
        root.clone(),
        "project-1",
        "项目",
        "group-main",
        "正文",
        "group-default",
        "待整理",
    )?;

    assert!(!root.join("projects").join("项目").join("正文").exists());
    assert!(root
        .join("projects")
        .join("项目")
        .join("待整理")
        .join("测试卡片.md")
        .exists());

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn rebuild_library_index_scans_finder_added_folders_and_markdown() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-rebuild-index-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let inbox_dir = root.join("notes").join("收件箱");
    let project_dir = root.join("projects").join("外部导入项目");
    let group_dir = project_dir.join("文章");
    let legacy_default_dir = project_dir.join("默认组");
    fs::create_dir_all(&inbox_dir).map_err(|error| error.to_string())?;
    fs::create_dir_all(&group_dir).map_err(|error| error.to_string())?;
    fs::create_dir_all(&legacy_default_dir).map_err(|error| error.to_string())?;
    fs::write(
        inbox_dir.join("临时想法.md"),
        "# 临时想法\n\n从 Finder 加入。",
    )
    .map_err(|error| error.to_string())?;
    fs::write(
            group_dir.join("分组文章.md"),
            "---\ntitle: 分组文章\nrating: 5\nchannels:\n  - 微信\ncustom:\n  nested: true\n---\n\n# 分组文章\n\n从 Finder 加入。",
        )
        .map_err(|error| error.to_string())?;
    fs::write(
        project_dir.join("根目录文章.md"),
        "# 根目录文章\n\n直接放在项目根目录。",
    )
    .map_err(|error| error.to_string())?;
    fs::write(
        legacy_default_dir.join("旧默认组文稿.md"),
        "# 旧默认组文稿\n\n等待整理。",
    )
    .map_err(|error| error.to_string())?;

    let rebuilt = rebuild_library_index_at(root.clone())?;

    assert!(root.join(".loby").join("library.json").exists());
    assert!(rebuilt.iter().any(|project| {
        project.id == NOTES_PROJECT_ID
            && project.sheets.iter().any(|sheet| sheet.title == "临时想法")
    }));
    save_library_to_path(root.clone(), rebuilt.clone())?;
    assert!(!root.join("notes").join("收件箱").exists());
    assert!(root
        .join("notes")
        .join("随手记")
        .join("临时想法.md")
        .exists());
    assert!(!project_dir.join("默认组").exists());
    assert!(project_dir.join("待整理").join("旧默认组文稿.md").exists());
    assert!(rebuilt.iter().any(|project| {
        project.title == "外部导入项目"
            && project.groups.iter().any(|group| group.title == "文章")
            && project.sheets.iter().any(|sheet| {
                sheet.title == "分组文章"
                    && sheet.properties.get("rating") == Some(&serde_json::json!(5))
                    && sheet.properties.get("channels") == Some(&serde_json::json!(["微信"]))
                    && sheet.properties.get("custom")
                        == Some(&serde_json::json!({ "nested": true }))
            })
            && project
                .sheets
                .iter()
                .any(|sheet| sheet.title == "根目录文章")
    }));
    assert!(project_dir.join("根目录文章.md").exists());

    save_library_to_path(root.clone(), rebuilt)?;
    let round_tripped =
        fs::read_to_string(group_dir.join("分组文章.md")).map_err(|error| error.to_string())?;
    let properties = sheet_frontmatter_properties(&round_tripped);
    assert_eq!(properties.get("rating"), Some(&serde_json::json!(5)));
    assert_eq!(
        properties.get("channels"),
        Some(&serde_json::json!(["微信"]))
    );
    assert_eq!(
        properties.get("custom"),
        Some(&serde_json::json!({ "nested": true }))
    );

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn load_library_recovers_generated_project_metadata_without_the_index() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-project-metadata-recovery-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }
    let mut project = sample_project();
    project.title = "项目 \"重建\"".to_string();
    project.project_goal = ProjectGoal {
        enabled: true,
        unit: "articles".to_string(),
        target: 12,
    };
    project.sheets[0].tags = vec!["标签,二".to_string(), "#重点".to_string()];
    project.updated_at = "2026-07-17 18:30:00".to_string();
    project.archived_at = "2026-07-17 19:00:00".to_string();
    project.groups[0].description = "正文 \"分组\"".to_string();
    project.writing_brief.publishing_notes = "第一条\n第二条".to_string();
    project.export_history[0].path = "C:\\Exports\\\"final\".md".to_string();
    let mut second_sheet = sample_sheet();
    second_sheet.id = "sheet-2".to_string();
    second_sheet.title = "Alpha second sheet".to_string();
    second_sheet.body = "# Alpha second sheet\n\nSecond body".to_string();
    project.sheets.push(second_sheet);

    save_library_to_path(root.clone(), vec![project.clone()])?;
    fs::remove_file(root.join(".loby").join("library.json")).map_err(|error| error.to_string())?;

    let loaded = load_library_from_path(root.clone())?;
    let recovered = loaded
        .iter()
        .find(|item| item.id == project.id)
        .ok_or_else(|| "找不到从 project.toml 恢复的项目".to_string())?;

    assert_eq!(recovered.title, project.title);
    assert!(recovered.project_goal.enabled);
    assert_eq!(recovered.project_goal.unit, "articles");
    assert_eq!(recovered.project_goal.target, 12);
    assert_eq!(recovered.sheets[0].tags, project.sheets[0].tags);
    assert_eq!(recovered.updated_at, project.updated_at);
    assert_eq!(recovered.archived_at, project.archived_at);
    assert_eq!(recovered.groups[0].id, project.groups[0].id);
    assert_eq!(
        recovered.sheets[0]
            .publications
            .get("github-blog")
            .map(|publication| publication.slug.as_str()),
        Some("test-card-sheet-1")
    );
    assert_eq!(
        recovered.groups[0].description,
        project.groups[0].description
    );
    assert_eq!(
        recovered
            .sheets
            .iter()
            .map(|sheet| sheet.id.as_str())
            .collect::<Vec<_>>(),
        vec!["sheet-1", "sheet-2"]
    );
    assert_eq!(recovered.document_property_definitions.len(), 2);
    assert_eq!(
        recovered.document_property_definitions[0].default_value,
        project.document_property_definitions[0].default_value
    );
    assert_eq!(
        recovered.document_property_definitions[1].default_value,
        project.document_property_definitions[1].default_value
    );
    assert_eq!(recovered.publishing_checklist.len(), 1);
    assert!(recovered.publishing_checklist[0].done);
    assert_eq!(recovered.export_history.len(), 1);
    assert_eq!(
        recovered.export_history[0].path,
        project.export_history[0].path
    );
    assert_eq!(
        recovered.writing_brief.audience,
        project.writing_brief.audience
    );
    assert_eq!(recovered.writing_brief.thesis, project.writing_brief.thesis);
    assert_eq!(recovered.writing_brief.tone, project.writing_brief.tone);
    assert_eq!(
        recovered.writing_brief.publishing_notes,
        project.writing_brief.publishing_notes
    );

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn move_project_to_trash_keeps_files_until_trash_is_cleared() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-trash-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let project = sample_project();
    save_library_to_path(root.clone(), vec![project.clone(), default_notes_project()])?;

    let next_projects = move_project_to_trash(
        root.display().to_string(),
        project.id.clone(),
        project.title.clone(),
    )?;

    assert!(!next_projects.iter().any(|item| item.id == project.id));
    assert!(!root.join("projects").join("项目").exists());
    assert!(root.join(".loby").join("trash").join("projects").exists());

    let trash_entries = list_library_trash(root.display().to_string())?;
    assert_eq!(trash_entries.len(), 1);
    assert_eq!(trash_entries[0].kind, "project");
    let restored = restore_trash_entry(root.display().to_string(), trash_entries[0].id.clone())?;
    assert!(restored.iter().any(|item| item.id == project.id));
    assert!(root.join("projects").join("项目").exists());

    move_project_to_trash(
        root.display().to_string(),
        project.id.clone(),
        project.title.clone(),
    )?;

    let moved_to_system_trash = std::cell::Cell::new(false);
    clear_library_trash_at(&root, |trash_root| {
        assert_eq!(trash_root, root.join(".loby").join("trash"));
        moved_to_system_trash.set(true);
        fs::remove_dir_all(trash_root).map_err(|error| error.to_string())
    })?;
    assert!(moved_to_system_trash.get());
    assert!(!root.join(".loby").join("trash").exists());

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn cleaning_empty_sheets_moves_only_blank_documents_to_library_trash() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-empty-sheet-cleanup-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut project = sample_project();
    let mut blank = sample_sheet();
    blank.id = "sheet-blank".to_string();
    blank.title = "无标题".to_string();
    blank.body = " \n\t".to_string();
    let mut blank_without_title = sample_sheet();
    blank_without_title.id = "sheet-blank-title".to_string();
    blank_without_title.title = "  ".to_string();
    blank_without_title.body.clear();
    let mut titled = sample_sheet();
    titled.id = "sheet-titled".to_string();
    titled.title = "只有标题".to_string();
    titled.body.clear();
    let mut untitled_with_body = sample_sheet();
    untitled_with_body.id = "sheet-body".to_string();
    untitled_with_body.title = "无标题".to_string();
    untitled_with_body.body = "正文内容".to_string();
    project.sheets = vec![blank, blank_without_title, titled, untitled_with_body];
    save_library_to_path(root.clone(), vec![project, default_notes_project()])?;

    let result = clean_empty_sheets(root.display().to_string())?;

    assert_eq!(result.removed_count, 2);
    let remaining_ids = result
        .projects
        .iter()
        .flat_map(|project| &project.sheets)
        .map(|sheet| sheet.id.as_str())
        .collect::<Vec<_>>();
    assert!(!remaining_ids.contains(&"sheet-blank"));
    assert!(!remaining_ids.contains(&"sheet-blank-title"));
    assert!(remaining_ids.contains(&"sheet-titled"));
    assert!(remaining_ids.contains(&"sheet-body"));

    let trash_entries = list_library_trash(root.display().to_string())?;
    assert_eq!(trash_entries.len(), 2);
    assert!(trash_entries
        .iter()
        .any(|entry| entry.sheet_id == "sheet-blank"));
    assert!(trash_entries
        .iter()
        .any(|entry| entry.sheet_id == "sheet-blank-title"));
    assert!(root.join(".loby").join("trash").join("documents").exists());

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn move_document_to_trash_can_restore_its_markdown_and_metadata() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-document-trash-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let project = sample_project();
    let sheet = project.sheets[0].clone();
    save_library_to_path(root.clone(), vec![project.clone(), default_notes_project()])?;
    let next_projects = move_sheet_to_trash(
        root.display().to_string(),
        project.id.clone(),
        project.title.clone(),
        sheet.id.clone(),
        sheet.title.clone(),
        sheet.group_id.clone(),
    )?;
    assert!(!next_projects
        .iter()
        .flat_map(|project| &project.sheets)
        .any(|item| item.id == sheet.id));

    let trash_entries = list_library_trash(root.display().to_string())?;
    assert_eq!(trash_entries.len(), 1);
    assert_eq!(trash_entries[0].kind, "document");
    assert_eq!(trash_entries[0].body, "# 正文\n\n内容");

    let restored = restore_trash_entry(root.display().to_string(), trash_entries[0].id.clone())?;
    let restored_sheet = restored
        .iter()
        .flat_map(|project| &project.sheets)
        .find(|item| item.id == sheet.id)
        .expect("restored sheet");
    assert_eq!(
        restored_sheet.properties.get("阶段"),
        Some(&serde_json::json!("写作中"))
    );
    assert!(list_library_trash(root.display().to_string())?.is_empty());

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn move_multiple_documents_to_trash_removes_all_documents() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-multiple-document-trash-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut project = sample_project();
    let first = project.sheets[0].clone();
    let mut second = sample_sheet();
    second.id = "sheet-2".to_string();
    second.title = "第二篇测试卡片".to_string();
    project.sheets.push(second.clone());
    save_library_to_path(root.clone(), vec![project.clone(), default_notes_project()])?;

    let next_projects = move_sheets_to_trash(
        root.display().to_string(),
        vec![
            SheetTrashTarget {
                project_id: project.id.clone(),
                project_title: project.title.clone(),
                sheet_id: first.id.clone(),
                sheet_title: first.title.clone(),
                group_id: first.group_id.clone(),
            },
            SheetTrashTarget {
                project_id: project.id,
                project_title: project.title,
                sheet_id: second.id.clone(),
                sheet_title: second.title.clone(),
                group_id: second.group_id.clone(),
            },
        ],
    )?;

    assert!(!next_projects
        .iter()
        .flat_map(|current_project| &current_project.sheets)
        .any(|sheet| sheet.id == first.id || sheet.id == second.id));
    let trash_entries = list_library_trash(root.display().to_string())?;
    assert_eq!(trash_entries.len(), 2);
    assert!(trash_entries.iter().any(|entry| entry.title == first.title));
    assert!(trash_entries
        .iter()
        .any(|entry| entry.title == second.title));

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn move_quick_note_to_trash_uses_the_notes_content_root() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!(
        "loby-inbox-trash-test-{}-{}",
        std::process::id(),
        unix_timestamp()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    }

    let mut notes = default_notes_project();
    let mut sheet = sample_sheet();
    sheet.id = "note-quick-1".to_string();
    sheet.title = "你好呀，我是一篇新笔记".to_string();
    sheet.group_id = NOTES_QUICK_GROUP_ID.to_string();
    notes.sheets = vec![sheet.clone()];
    save_library_to_path(root.clone(), vec![sample_project(), notes.clone()])?;

    let source = root
        .join("notes")
        .join("随手记")
        .join("你好呀，我是一篇新笔记.md");
    assert!(source.exists());

    let next_projects = move_sheet_to_trash(
        root.display().to_string(),
        notes.id,
        notes.title,
        sheet.id.clone(),
        sheet.title.clone(),
        sheet.group_id,
    )?;
    assert!(!source.exists());
    assert!(!next_projects
        .iter()
        .flat_map(|project| &project.sheets)
        .any(|item| item.id == sheet.id));

    let trash_entries = list_library_trash(root.display().to_string())?;
    assert_eq!(trash_entries.len(), 1);
    assert_eq!(trash_entries[0].title, sheet.title);
    restore_trash_entry(root.display().to_string(), trash_entries[0].id.clone())?;
    assert!(source.exists());

    fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(())
}

fn sample_project() -> WritingProject {
    WritingProject {
        id: "project-1".to_string(),
        title: "项目".to_string(),
        icon: "article".to_string(),
        icon_color: "#007aff".to_string(),
        status: "构思".to_string(),
        project_goal: ProjectGoal {
            enabled: true,
            unit: "articles".to_string(),
            target: 12,
        },
        groups: vec![ProjectGroup {
            id: "group-main".to_string(),
            title: "正文".to_string(),
            icon: "article".to_string(),
            icon_color: "#007aff".to_string(),
            description: String::new(),
        }],
        sheets: vec![sample_sheet()],
        updated_at: "2026-07-04".to_string(),
        document_property_definitions: vec![
            DocumentPropertyDefinition {
                id: "loby-target-words".to_string(),
                key: "targetWords".to_string(),
                label: "目标字数".to_string(),
                field_type: "number".to_string(),
                description: "用于显示文稿写作进度。".to_string(),
                options: Vec::new(),
                default_value: Some(serde_json::json!(1800)),
                show_when_empty: true,
                locked: true,
            },
            DocumentPropertyDefinition {
                id: "wechat-published".to_string(),
                key: "公众号发布".to_string(),
                label: "公众号发布".to_string(),
                field_type: "checkbox".to_string(),
                description: "是否发布到公众号".to_string(),
                options: Vec::new(),
                default_value: Some(serde_json::json!(false)),
                show_when_empty: true,
                locked: false,
            },
        ],
        archived_at: String::new(),
        publishing_checklist: vec![PublishingChecklistItem {
            id: "title".to_string(),
            label: "标题已确认".to_string(),
            done: true,
        }],
        export_history: vec![ExportHistoryItem {
            id: "export-1".to_string(),
            label: "Markdown".to_string(),
            filename: "project.md".to_string(),
            path: "/tmp/project.md".to_string(),
            exported_at: "2026-07-04T00:00:00.000Z".to_string(),
            sheet_count: 1,
            word_count: 4,
            target_platform: "公众号".to_string(),
        }],
        writing_brief: ProjectWritingBrief {
            audience: "专业写作者".to_string(),
            thesis: "写作项目需要清楚的上下文".to_string(),
            tone: "清楚、克制".to_string(),
            publishing_notes: "保持白色 Apple 风格".to_string(),
        },
        publishing_binding: Some(ProjectPublishingBinding {
            target_id: "github-docs-help".to_string(),
            group_mappings: vec![PublishingGroupMapping {
                group_id: "group-main".to_string(),
                directory: "guide".to_string(),
                enabled: true,
            }],
        }),
    }
}

fn index_version(n: usize) -> SheetVersion {
    SheetVersion {
        id: format!("version-{n}"),
        title: format!("历史版本 {n}"),
        body: format!("# 标题 {n}\n\n中文、emoji 📝、引号 \"、路径 \\、换行\n末尾空格  "),
        created_at: "2026-07-29T12:00:00.000Z".into(),
        word_count: 20,
        source: ["manual", "ai", "restore"][n % 3].into(),
        reason: "历史快照".into(),
    }
}

fn apply_index_batch(
    root: &std::path::Path,
    batch: serde_json::Value,
) -> Result<Option<String>, String> {
    crate::library::sync_library_metadata_to_path(root, serde_json::from_value(batch).unwrap())
}

#[test]
fn metadata_batch_matches_full_index_and_reloads_all_markdown_and_versions() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut project = sample_project();
    project.sheets = (0..3)
        .map(|i| {
            let mut sheet = sample_sheet();
            sheet.id = format!("sheet-{i}");
            sheet.title = format!("测试文稿{i}");
            sheet.body = format!("# 测试文稿{i}\n\n原始内容 {i}");
            sheet.versions = (0..20).map(|n| index_version(i * 100 + n)).collect();
            sheet
        })
        .collect();
    save_library_to_path(root.to_owned(), vec![project.clone()])?;
    let index = root.join(".loby/library.json");
    let baseline = fs::read(&index).unwrap();
    let mut base = apply_index_batch(
        root,
        serde_json::json!({"kind":"full","projects":[project]}),
    )?
    .unwrap();
    assert_eq!(fs::read(&index).unwrap(), baseline);

    for round in 0..4 {
        let mut changes = Vec::new();
        for i in [0, 2] {
            let sheet = &mut project.sheets[i];
            sheet.body = format!("# 测试文稿{i}\n\n新内容 {i}-{round} 📝");
            sheet.updated_at = format!("2026-07-29T12:00:0{round}.000Z");
            sheet
                .versions
                .insert(0, index_version(1000 + round * 10 + i));
            sheet.versions.truncate(20);
            sheet.favorite = round % 2 == 0;
            sheet.pinned = !sheet.favorite;
            project.updated_at = sheet.updated_at.clone();
            save_document_to_path(
                root.to_owned(),
                DocumentProjectContext {
                    id: project.id.clone(),
                    title: project.title.clone(),
                    groups: project.groups.clone(),
                },
                sheet.clone(),
                (round + 1) as u64,
            )?;
            changes.push(serde_json::json!({"projectIndex":0,"projectId":project.id,"projectUpdatedAt":project.updated_at,"sheetIndex":i,"sheet":sheet}));
        }
        let folder = root.join("projects/项目/正文");
        let markdown = || {
            (0..3)
                .map(|i| fs::read(folder.join(format!("测试文稿{i}.md"))).unwrap())
                .collect::<Vec<_>>()
        };
        let before = markdown();
        base = apply_index_batch(
            root,
            serde_json::json!({"kind":"patch","base":base,"changes":changes}),
        )?
        .unwrap();
        assert_eq!(markdown(), before);
        let mut expected = project.clone();
        for sheet in &mut expected.sheets {
            sheet.body.clear();
        }
        assert_eq!(
            fs::read(&index).unwrap(),
            serde_json::to_vec_pretty(&[expected]).unwrap()
        );
        let loaded = load_library_from_path(root.to_owned())?;
        let saved = loaded.iter().find(|p| p.id == project.id).unwrap();
        for original in &project.sheets {
            let restored = saved.sheets.iter().find(|s| s.id == original.id).unwrap();
            assert_eq!(restored.body, original.body);
            assert_eq!(
                serde_json::to_value(&restored.versions).unwrap(),
                serde_json::to_value(&original.versions).unwrap()
            );
        }
    }
    let stamp = fs::metadata(&index).unwrap().modified().unwrap();
    assert_eq!(
        apply_index_batch(
            root,
            serde_json::json!({"kind":"patch","base":base,"changes":[]})
        )?,
        Some(base)
    );
    assert_eq!(fs::metadata(&index).unwrap().modified().unwrap(), stamp);
    Ok(())
}

#[test]
fn metadata_batch_rejects_stale_or_conflicting_writes() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut project = sample_project();
    project.sheets[0].versions.push(index_version(1));
    let index = root.join(".loby/library.json");
    let empty = serde_json::json!({"kind":"patch","base":"missing","changes":[]});
    assert_eq!(apply_index_batch(root, empty)?, None);
    assert!(!index.exists());
    let base = apply_index_batch(
        root,
        serde_json::json!({"kind":"full","projects":[project]}),
    )?
    .unwrap();
    let original = fs::read(&index).unwrap();
    let valid = serde_json::json!({"projectIndex":0,"projectId":project.id,"sheetIndex":0,"projectUpdatedAt":"later","sheet":project.sheets[0]});
    for (field, value) in [
        ("projectId", serde_json::json!("wrong")),
        ("projectIndex", serde_json::json!(4)),
        ("sheetIndex", serde_json::json!(5)),
    ] {
        let mut wrong = valid.clone();
        wrong[field] = value;
        assert_eq!(
            apply_index_batch(
                root,
                serde_json::json!({"kind":"patch","base":base,"changes":[wrong]})
            )?,
            None
        );
    }
    let mut wrong = valid.clone();
    wrong["sheet"]["id"] = serde_json::json!("wrong");
    for changes in [vec![wrong], vec![valid.clone(), valid.clone()]] {
        assert_eq!(
            apply_index_batch(
                root,
                serde_json::json!({"kind":"patch","base":base,"changes":changes})
            )?,
            None
        );
    }
    assert_eq!(
        apply_index_batch(
            root,
            serde_json::json!({"kind":"patch","base":"stale","changes":[valid]})
        )?,
        None
    );
    let mut lost = valid.clone();
    lost["sheet"]["versions"] = serde_json::json!([]);
    assert!(apply_index_batch(
        root,
        serde_json::json!({"kind":"patch","base":base,"changes":[lost]})
    )
    .is_err());
    assert!(apply_index_batch(root, serde_json::json!({"kind":"full","projects":[]})).is_err());
    project.sheets[0].versions[0].body = "旧快照错误回写".into();
    assert!(apply_index_batch(
        root,
        serde_json::json!({"kind":"full","projects":[project]})
    )
    .is_err());
    assert_eq!(fs::read(&index).unwrap(), original);
    fs::write(&index, b"broken").unwrap();
    assert!(apply_index_batch(
        root,
        serde_json::json!({"kind":"full","projects":[project]})
    )
    .is_err());
    assert_eq!(fs::read(&index).unwrap(), b"broken");
    Ok(())
}

#[test]
fn metadata_batch_accepts_a_complete_new_window_after_retry() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut project = sample_project();
    project.sheets[0].versions.push(index_version(1));
    save_library_metadata_to_path(root.to_owned(), vec![project.clone()])?;
    project.sheets[0].versions = (2..22)
        .rev()
        .map(|n| {
            let mut version = index_version(n);
            version.created_at = format!("2026-08-01T12:00:{n:02}.000Z");
            version
        })
        .collect();
    apply_index_batch(
        root,
        serde_json::json!({"kind":"full","projects":[project]}),
    )?
    .unwrap();
    let index: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join(".loby/library.json")).unwrap()).unwrap();
    assert_eq!(
        index[0]["sheets"][0]["versions"],
        serde_json::json!(project.sheets[0].versions)
    );
    Ok(())
}
