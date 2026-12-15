//! [INPUT]: 依赖 library scan/group 规则、fs_paths/markdown/project_paths 安全写入能力、写作库 models 与 std fs/time
//! [OUTPUT]: 向 crate 提供基于缓存路径索引的整库/单文稿 revision 保存、项目分组文件夹改名与文稿迁移、内部改名登记、索引合并共享的写锁与落盘字节、unix_timestamp 及按文稿 ID 查找现有 Markdown 的能力
//! [POS]: 本地写作库的安全保存边界，高频正文只原子写入目标 Markdown；标题改名先登记源/目标路径，避免 watcher 把内部移动误报为外部刷新
//! [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
use super::scan::{note_group_from_folder, project_group_from_folder};
use super::{INBOX_PROJECT_ID, NOTES_PROJECT_ID};
use crate::fs_paths::{
    is_hidden_path, is_markdown_file, path_file_stem, write_if_changed, write_if_changed_with,
};
use crate::markdown::{
    render_project_readme, render_project_toml, render_sheet_markdown, safe_visible_path_segment,
    sheet_frontmatter_value,
};
use crate::models::{DocumentProjectContext, DocumentSaveReceipt, WritingProject, WritingSheet};
use crate::project_paths::{
    ensure_library_image_dir, ensure_project_resource_dirs, resolve_project_content_dir,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

type LibrarySheetPaths = HashMap<String, PathBuf>;
type SheetPathCache = HashMap<PathBuf, LibrarySheetPaths>;

fn sheet_path_cache() -> &'static Mutex<SheetPathCache> {
    static CACHE: OnceLock<Mutex<SheetPathCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn library_write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

pub(crate) fn save_library_to_path(
    root: PathBuf,
    projects: Vec<WritingProject>,
) -> Result<String, String> {
    let _write_guard = library_write_lock()
        .lock()
        .map_err(|error| error.to_string())?;
    let mut existing_sheet_paths = existing_library_markdown_paths(&root);
    fs::create_dir_all(root.join("inbox")).map_err(|error| error.to_string())?;
    fs::create_dir_all(root.join("notes")).map_err(|error| error.to_string())?;
    fs::create_dir_all(root.join("projects")).map_err(|error| error.to_string())?;
    ensure_library_image_dir(&root)?;

    for project in &projects {
        if project.id == INBOX_PROJECT_ID {
            save_inbox_project(&root, project, &mut existing_sheet_paths)?;
        } else if project.id == NOTES_PROJECT_ID {
            save_notes_project(&root, project, &mut existing_sheet_paths)?;
        } else {
            save_writing_project(&root, project, &mut existing_sheet_paths)?;
        }
    }

    write_owned_library_index(&root, projects)?;
    sheet_path_cache()
        .lock()
        .map_err(|error| error.to_string())?
        .insert(root.clone(), existing_sheet_paths);
    Ok(root.display().to_string())
}

pub(crate) fn save_document_to_path(
    root: PathBuf,
    project: DocumentProjectContext,
    sheet: WritingSheet,
    revision: u64,
) -> Result<DocumentSaveReceipt, String> {
    let _write_guard = library_write_lock()
        .lock()
        .map_err(|error| error.to_string())?;
    for dir in ["inbox", "notes", "projects"] {
        let target = root.join(dir);
        if !target.is_dir() {
            fs::create_dir_all(&target).map_err(|error| error.to_string())?;
        }
    }

    let group_dir = if project.id == INBOX_PROJECT_ID {
        root.join("inbox")
    } else if project.id == NOTES_PROJECT_ID {
        let group = project
            .groups
            .iter()
            .find(|group| group.id == sheet.group_id)
            .cloned()
            .unwrap_or_else(|| note_group_from_folder("随手记"));
        root.join("notes")
            .join(safe_visible_path_segment(&group.title, &group.id))
    } else {
        let project_dir =
            resolve_or_create_project_dir_for_identity(&root, &project.id, &project.title)?;
        ensure_project_resource_dirs(&project_dir)?;
        let group = project
            .groups
            .iter()
            .find(|group| group.id == sheet.group_id)
            .or_else(|| project.groups.first())
            .cloned()
            .unwrap_or_else(|| project_group_from_folder("待整理"));
        project_dir.join(safe_visible_path_segment(&group.title, &group.id))
    };
    if !group_dir.is_dir() {
        fs::create_dir_all(&group_dir).map_err(|error| error.to_string())?;
    }

    let mut cache = sheet_path_cache()
        .lock()
        .map_err(|error| error.to_string())?;
    let paths = cache
        .entry(root.clone())
        .or_insert_with(|| existing_library_markdown_paths(&root));
    if paths
        .get(&sheet.id)
        .is_some_and(|path| !markdown_file_belongs_to_sheet(path, &sheet.id))
    {
        *paths = existing_library_markdown_paths(&root);
    }

    let markdown_path = relocate_markdown_path_for_sheet(&group_dir, &sheet, paths)?;
    let written = write_if_changed_with(&markdown_path, render_sheet_markdown(&sheet), || {
        super::watcher::record_internal_write(&markdown_path)
    })?;
    paths.insert(sheet.id.clone(), markdown_path.clone());

    Ok(DocumentSaveReceipt {
        path: markdown_path.display().to_string(),
        revision,
        written,
    })
}

pub(crate) fn save_library_metadata_to_path(
    root: PathBuf,
    projects: Vec<WritingProject>,
) -> Result<String, String> {
    let _write_guard = library_write_lock()
        .lock()
        .map_err(|error| error.to_string())?;
    fs::create_dir_all(root.join(".loby")).map_err(|error| error.to_string())?;
    write_owned_library_index(&root, projects)?;
    Ok(root.display().to_string())
}

fn save_inbox_project(
    root: &Path,
    project: &WritingProject,
    existing_sheet_paths: &mut HashMap<String, PathBuf>,
) -> Result<(), String> {
    let inbox_dir = root.join("inbox");
    fs::create_dir_all(&inbox_dir).map_err(|error| error.to_string())?;
    for sheet in &project.sheets {
        let markdown_path =
            relocate_markdown_path_for_sheet(&inbox_dir, sheet, existing_sheet_paths)?;
        write_if_changed_with(&markdown_path, render_sheet_markdown(sheet), || {
            super::watcher::record_internal_write(&markdown_path)
        })?;
    }
    Ok(())
}

pub(super) fn write_library_index(root: &Path, projects: &[WritingProject]) -> Result<(), String> {
    write_owned_library_index(root, projects.to_vec()).map(drop)
}

pub(super) fn write_owned_library_index(
    root: &Path,
    mut projects: Vec<WritingProject>,
) -> Result<String, String> {
    fs::create_dir_all(root.join(".loby")).map_err(|error| error.to_string())?;
    for sheet in projects
        .iter_mut()
        .flat_map(|project| project.sheets.iter_mut())
    {
        sheet.body.clear();
    }
    let index = serde_json::to_string_pretty(&projects).map_err(|error| error.to_string())?;
    write_if_changed(&root.join(".loby").join("library.json"), &index)?;
    Ok(index)
}

fn save_notes_project(
    root: &Path,
    project: &WritingProject,
    existing_sheet_paths: &mut HashMap<String, PathBuf>,
) -> Result<(), String> {
    let notes_dir = root.join("notes");
    fs::create_dir_all(&notes_dir).map_err(|error| error.to_string())?;
    rename_legacy_default_folder(&notes_dir, "收件箱", "随手记")?;
    for group in &project.groups {
        let group_dir = notes_dir.join(safe_visible_path_segment(&group.title, &group.id));
        fs::create_dir_all(&group_dir).map_err(|error| error.to_string())?;
    }

    for sheet in &project.sheets {
        let group = project
            .groups
            .iter()
            .find(|group| group.id == sheet.group_id)
            .cloned()
            .unwrap_or_else(|| note_group_from_folder("随手记"));
        let group_dir = notes_dir.join(safe_visible_path_segment(&group.title, &group.id));
        fs::create_dir_all(&group_dir).map_err(|error| error.to_string())?;
        let markdown_path =
            relocate_markdown_path_for_sheet(&group_dir, sheet, existing_sheet_paths)?;
        write_if_changed_with(&markdown_path, render_sheet_markdown(sheet), || {
            super::watcher::record_internal_write(&markdown_path)
        })?;
    }

    remove_empty_legacy_folder(&notes_dir, "收件箱")?;
    remove_empty_legacy_folder(&notes_dir, "待整理")?;
    Ok(())
}

fn save_writing_project(
    root: &Path,
    project: &WritingProject,
    existing_sheet_paths: &mut HashMap<String, PathBuf>,
) -> Result<(), String> {
    let project_dir = resolve_or_create_project_dir(root, project)?;
    rename_legacy_default_folder(&project_dir, "默认组", "待整理")?;
    ensure_project_resource_dirs(&project_dir)?;

    for group in &project.groups {
        let group_dir = project_dir.join(safe_visible_path_segment(&group.title, &group.id));
        fs::create_dir_all(&group_dir).map_err(|error| error.to_string())?;
    }

    for sheet in &project.sheets {
        let group = project
            .groups
            .iter()
            .find(|group| group.id == sheet.group_id)
            .cloned()
            .or_else(|| project.groups.first().cloned())
            .unwrap_or_else(|| project_group_from_folder("待整理"));
        let group_dir = project_dir.join(safe_visible_path_segment(&group.title, &group.id));
        fs::create_dir_all(&group_dir).map_err(|error| error.to_string())?;
        let markdown_path =
            relocate_markdown_path_for_sheet(&group_dir, sheet, existing_sheet_paths)?;
        write_if_changed_with(&markdown_path, render_sheet_markdown(sheet), || {
            super::watcher::record_internal_write(&markdown_path)
        })?;
    }

    remove_empty_legacy_folder(&project_dir, "默认组")?;
    let toml_path = project_dir.join("project.toml");
    write_if_changed_with(&toml_path, render_project_toml(project), || {
        super::watcher::record_internal_write(&toml_path)
    })?;
    let readme_path = project_dir.join("README.md");
    write_if_changed_with(&readme_path, render_project_readme(project), || {
        super::watcher::record_internal_write(&readme_path)
    })?;
    Ok(())
}

pub(crate) fn rename_project_group_folder_at(
    root: PathBuf,
    project_id: &str,
    project_title: &str,
    group_id: &str,
    group_title: &str,
    next_group_title: &str,
) -> Result<(), String> {
    let project_dir = resolve_project_content_dir(&root, project_id, Some(project_title));
    if !project_dir.exists() {
        return Err("找不到当前项目文件夹。".to_string());
    }

    let source = project_group_folder(&project_dir, group_title, group_id);
    let destination = project_group_folder(&project_dir, next_group_title, group_id);
    if source == destination {
        fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
        return Ok(());
    }

    if !source.exists() {
        if destination.exists() {
            return Ok(());
        }
        fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
        return Ok(());
    }
    if destination.exists() {
        return Err("目标分组文件夹已经存在，请换一个分组名称。".to_string());
    }

    super::watcher::record_internal_move(&source, &destination);
    fs::rename(&source, &destination).map_err(|error| format!("无法重命名分组文件夹：{error}"))
}

pub(crate) fn move_project_group_files_to_default_at(
    root: PathBuf,
    project_id: &str,
    project_title: &str,
    group_id: &str,
    group_title: &str,
    default_group_id: &str,
    default_group_title: &str,
) -> Result<(), String> {
    let project_dir = resolve_project_content_dir(&root, project_id, Some(project_title));
    if !project_dir.exists() {
        return Err("找不到当前项目文件夹。".to_string());
    }

    let source = project_group_folder(&project_dir, group_title, group_id);
    let destination_dir = project_group_folder(&project_dir, default_group_title, default_group_id);
    if source == destination_dir {
        return Err("不能删除待整理分组。".to_string());
    }
    if !source.exists() {
        return Ok(());
    }
    if !source.is_dir() {
        return Err("当前分组路径不是文件夹。".to_string());
    }

    let entries = fs::read_dir(&source)
        .map_err(|error| error.to_string())?
        .map(|entry| {
            entry
                .map(|item| item.path())
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(path) = entries
        .iter()
        .find(|path| is_hidden_path(path) || !is_markdown_file(path))
    {
        return Err(format!(
            "分组文件夹中存在未管理的文件或子文件夹：{}，请先在文件管理器中处理。",
            path.file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("未知文件")
        ));
    }

    fs::create_dir_all(&destination_dir).map_err(|error| error.to_string())?;
    let mut moved = Vec::<(PathBuf, PathBuf)>::new();

    for source_path in entries {
        let filename = source_path
            .file_name()
            .ok_or_else(|| "分组文稿缺少有效文件名。".to_string())?;
        let mut destination = destination_dir.join(filename);
        if destination.exists() {
            destination = unique_markdown_path_for_base(
                &destination_dir,
                &path_file_stem(&source_path, "文稿"),
            );
        }

        super::watcher::record_internal_move(&source_path, &destination);
        if let Err(error) = fs::rename(&source_path, &destination) {
            rollback_group_file_moves(&moved);
            return Err(format!("无法将分组文稿移动到待整理：{error}"));
        }
        moved.push((source_path, destination));
    }

    if let Err(error) = fs::remove_dir(&source) {
        rollback_group_file_moves(&moved);
        return Err(format!("无法删除原分组文件夹：{error}"));
    }

    Ok(())
}

fn project_group_folder(project_dir: &Path, group_title: &str, group_id: &str) -> PathBuf {
    project_dir.join(safe_visible_path_segment(group_title, group_id))
}

fn rollback_group_file_moves(moved: &[(PathBuf, PathBuf)]) {
    for (source, destination) in moved.iter().rev() {
        let _ = fs::rename(destination, source);
    }
}

fn rename_legacy_default_folder(
    parent: &Path,
    legacy_name: &str,
    new_name: &str,
) -> Result<(), String> {
    let legacy = parent.join(legacy_name);
    let destination = parent.join(new_name);
    if legacy.is_dir() && !destination.exists() {
        fs::rename(legacy, destination).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn remove_empty_legacy_folder(parent: &Path, name: &str) -> Result<(), String> {
    let path = parent.join(name);
    if !path.is_dir() {
        return Ok(());
    }
    if path
        .read_dir()
        .map_err(|error| error.to_string())?
        .next()
        .is_none()
    {
        fs::remove_dir(path).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn resolve_or_create_project_dir(root: &Path, project: &WritingProject) -> Result<PathBuf, String> {
    resolve_or_create_project_dir_for_identity(root, &project.id, &project.title)
}

fn resolve_or_create_project_dir_for_identity(
    root: &Path,
    project_id: &str,
    project_title: &str,
) -> Result<PathBuf, String> {
    let projects_root = root.join("projects");
    fs::create_dir_all(&projects_root).map_err(|error| error.to_string())?;
    let desired_dir = projects_root.join(safe_visible_path_segment(project_title, project_id));
    let existing = resolve_project_content_dir(root, project_id, Some(project_title));
    if existing.exists() {
        return Ok(existing);
    }

    let project_dir = if desired_dir.exists() {
        unique_directory_path(
            &projects_root,
            &safe_visible_path_segment(project_title, project_id),
        )
    } else {
        desired_dir
    };
    fs::create_dir_all(&project_dir).map_err(|error| error.to_string())?;
    Ok(project_dir)
}

fn read_frontmatter_prefix(path: &Path) -> Option<String> {
    use std::io::{BufRead, BufReader};
    let file = fs::File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut prefix = String::with_capacity(512);
    let mut first_line = String::new();
    if reader.read_line(&mut first_line).ok()? == 0 {
        return None;
    }
    let normalized_first = first_line.strip_prefix('\u{feff}').unwrap_or(&first_line);
    if normalized_first != "---\n" && normalized_first != "---\r\n" {
        return None;
    }
    prefix.push_str("---\n");
    let mut line = String::new();
    let max_bytes = 64 * 1024;
    while prefix.len() < max_bytes {
        line.clear();
        let read = reader.read_line(&mut line).ok()?;
        if read == 0 {
            return None;
        }
        if line == "---\n" || line == "---\r\n" || line == "---" {
            prefix.push_str("---\n");
            return Some(prefix);
        }
        prefix.push_str(&line);
    }
    None
}

fn markdown_file_belongs_to_sheet(path: &Path, sheet_id: &str) -> bool {
    if !path.is_file() {
        return false;
    }
    let raw = read_frontmatter_prefix(path).or_else(|| fs::read_to_string(path).ok());
    raw.and_then(|raw| sheet_frontmatter_value(&raw, "id"))
        .as_deref()
        == Some(sheet_id)
}

pub(super) fn cached_or_scan_markdown_path_for_sheet(
    root: &Path,
    sheet_id: &str,
) -> Option<PathBuf> {
    if let Ok(cache) = sheet_path_cache().lock() {
        if let Some(cached_path) = cache.get(root).and_then(|paths| paths.get(sheet_id)) {
            if markdown_file_belongs_to_sheet(cached_path, sheet_id) {
                return Some(cached_path.clone());
            }
        }
    }
    let found = existing_markdown_path_for_sheet(root, sheet_id)?;
    if let Ok(mut cache) = sheet_path_cache().lock() {
        cache
            .entry(root.to_path_buf())
            .or_default()
            .insert(sheet_id.to_string(), found.clone());
    }
    Some(found)
}

pub(super) fn unique_directory_path(parent: &Path, base_name: &str) -> PathBuf {
    let mut candidate = parent.join(base_name);
    if !candidate.exists() {
        return candidate;
    }

    for index in 2..1000 {
        candidate = parent.join(format!("{} {}", base_name, index));
        if !candidate.exists() {
            return candidate;
        }
    }

    parent.join(format!("{} {}", base_name, unix_timestamp()))
}

pub(super) fn unique_markdown_path_for_base(group_dir: &Path, base_name: &str) -> PathBuf {
    let mut candidate = group_dir.join(format!("{}.md", base_name));
    if !candidate.exists() {
        return candidate;
    }

    for index in 2..1000 {
        candidate = group_dir.join(format!("{} {}.md", base_name, index));
        if !candidate.exists() {
            return candidate;
        }
    }

    group_dir.join(format!("{} {}.md", base_name, unix_timestamp()))
}

fn relocate_markdown_path_for_sheet(
    group_dir: &Path,
    sheet: &WritingSheet,
    existing_sheet_paths: &mut HashMap<String, PathBuf>,
) -> Result<PathBuf, String> {
    let base_name = safe_visible_path_segment(&sheet.title, &sheet.id);
    let desired = group_dir.join(format!("{}.md", base_name));

    if existing_sheet_paths.get(&sheet.id) == Some(&desired) {
        return Ok(desired);
    }

    let existing = existing_sheet_paths.get(&sheet.id).cloned();

    if let Some(existing_path) = existing.as_ref() {
        let existing_parent = existing_path.parent();
        let existing_stem = path_file_stem(existing_path, "");
        if existing_parent == Some(group_dir)
            && is_matching_sheet_filename_variant(&existing_stem, &base_name)
        {
            return Ok(existing_path.clone());
        }
    }

    let destination = if existing.as_ref() == Some(&desired) || !desired.exists() {
        desired
    } else {
        unique_markdown_path_for_base(group_dir, &base_name)
    };

    if let Some(existing_path) = existing.filter(|path| path != &destination) {
        super::watcher::record_internal_move(&existing_path, &destination);
        fs::rename(&existing_path, &destination).map_err(|error| {
            format!(
                "无法移动文稿 {} 到 {}：{error}",
                existing_path.display(),
                destination.display()
            )
        })?;
    }

    existing_sheet_paths.insert(sheet.id.clone(), destination.clone());
    Ok(destination)
}

fn is_matching_sheet_filename_variant(filename: &str, base_name: &str) -> bool {
    if filename == base_name {
        return true;
    }
    let Some(suffix) = filename.strip_prefix(&format!("{} ", base_name)) else {
        return false;
    };
    suffix.parse::<u16>().is_ok()
}

pub(crate) fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub(super) fn existing_markdown_path_for_sheet(root: &Path, sheet_id: &str) -> Option<PathBuf> {
    if !root.exists() {
        return None;
    }

    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if is_project_support_dir(&path_file_stem(&path, ""))
                && path_file_stem(&path, "") != "sheets"
            {
                continue;
            }
            if let Some(found) = existing_markdown_path_for_sheet(&path, sheet_id) {
                return Some(found);
            }
            continue;
        }
        if !is_markdown_file(&path) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        if sheet_frontmatter_value(&raw, "id").as_deref() == Some(sheet_id) {
            return Some(path);
        }
    }

    None
}

fn existing_library_markdown_paths(root: &Path) -> HashMap<String, PathBuf> {
    let mut paths = HashMap::new();
    for content_root in [
        root.join("inbox"),
        root.join("notes"),
        root.join("projects"),
    ] {
        collect_existing_markdown_paths(&content_root, &mut paths);
    }
    paths
}

fn collect_existing_markdown_paths(root: &Path, paths: &mut HashMap<String, PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path_file_stem(&path, "");
            if !is_project_support_dir(&name) || name == "sheets" {
                collect_existing_markdown_paths(&path, paths);
            }
            continue;
        }
        if !is_markdown_file(&path) {
            continue;
        }
        let Some(sheet_id) = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| sheet_frontmatter_value(&raw, "id"))
        else {
            continue;
        };
        paths.entry(sheet_id).or_insert(path);
    }
}

fn is_project_support_dir(name: &str) -> bool {
    matches!(name, "assets" | "references" | "exports" | "sheets")
}
