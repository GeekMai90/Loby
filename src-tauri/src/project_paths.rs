//! [INPUT]: 依赖写作库 inbox/notes 稳定 ID、Markdown 可见路径规则与 std fs/path
//! [OUTPUT]: 向 crate 提供 ensure_project_resource_dirs、ensure_library_image_dir、resolve_project_content_dir、resolve_project_resource_dir、read_project_id_from_toml
//! [POS]: native 共享基础层，为多个领域提供序列化、路径、Markdown 或系统能力
//! [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
use crate::library::{INBOX_PROJECT_ID, NOTES_PROJECT_ID};
use crate::markdown::safe_visible_path_segment;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

fn project_dir_cache() -> &'static Mutex<HashMap<(PathBuf, String), PathBuf>> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, String), PathBuf>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn ensure_project_resource_dirs(project_dir: &Path) -> Result<(), String> {
    for directory in ["assets", "references", "exports"] {
        let dir = project_dir.join(directory);
        if !dir.is_dir() {
            fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

pub(crate) fn ensure_library_image_dir(root: &Path) -> Result<PathBuf, String> {
    let image_dir = root.join("assets").join("images");
    if !image_dir.is_dir() {
        fs::create_dir_all(&image_dir).map_err(|error| error.to_string())?;
    }
    Ok(image_dir)
}

pub(crate) fn resolve_project_content_dir(
    root: &Path,
    project_id: &str,
    project_title: Option<&str>,
) -> PathBuf {
    let cache_key = (root.to_path_buf(), project_id.to_string());
    if let Ok(cache) = project_dir_cache().lock() {
        if let Some(cached_dir) = cache.get(&cache_key) {
            if cached_dir.is_dir()
                && read_project_id_from_toml(cached_dir).as_deref() == Some(project_id)
            {
                return cached_dir.clone();
            }
        }
    }

    let projects_root = root.join("projects");
    let mut found: Option<PathBuf> = None;
    let mut discovered: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&projects_root) {
        for entry in entries.flatten() {
            let project_dir = entry.path();
            if !project_dir.is_dir() {
                continue;
            }
            if let Some(id) = read_project_id_from_toml(&project_dir) {
                if id == project_id {
                    found = Some(project_dir.clone());
                }
                discovered.push((id, project_dir));
            }
        }
    }

    if !discovered.is_empty() {
        if let Ok(mut cache) = project_dir_cache().lock() {
            for (id, dir) in discovered {
                cache.insert((root.to_path_buf(), id), dir);
            }
        }
    }

    if let Some(project_dir) = found {
        return project_dir;
    }

    root.join("projects").join(safe_visible_path_segment(
        project_title.unwrap_or(project_id),
        project_id,
    ))
}

pub(crate) fn resolve_project_resource_dir(
    root: &Path,
    project_id: &str,
    project_title: Option<&str>,
) -> PathBuf {
    if matches!(project_id, INBOX_PROJECT_ID | NOTES_PROJECT_ID) {
        return root.to_path_buf();
    }
    resolve_project_content_dir(root, project_id, project_title)
}

pub(crate) fn read_project_id_from_toml(project_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(project_dir.join("project.toml")).ok()?;
    let prefix = "id = ";
    raw.lines().find_map(|line| {
        let value = line.trim().strip_prefix(prefix)?;
        Some(value.trim().trim_matches('"').to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("loby-project-paths-{name}-{}", std::process::id()))
    }

    #[test]
    fn resolves_renamed_project_folder_by_stable_id() -> Result<(), String> {
        let root = test_root("resolve");
        if root.exists() {
            fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        }
        let project_dir = root.join("projects").join("用户重命名的目录");
        fs::create_dir_all(&project_dir).map_err(|error| error.to_string())?;
        fs::write(
            project_dir.join("project.toml"),
            "[project]\nid = \"project-stable\"\ntitle = \"新标题\"\n",
        )
        .map_err(|error| error.to_string())?;

        assert_eq!(
            resolve_project_content_dir(&root, "project-stable", Some("旧标题")),
            project_dir
        );

        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        Ok(())
    }

    #[test]
    fn creates_the_complete_project_resource_shape() -> Result<(), String> {
        let root = test_root("resources");
        if root.exists() {
            fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        }

        ensure_project_resource_dirs(&root)?;

        assert!(root.join("assets").is_dir());
        assert!(root.join("references").is_dir());
        assert!(root.join("exports").is_dir());
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        Ok(())
    }

    #[test]
    fn creates_the_shared_library_image_directory() -> Result<(), String> {
        let root = test_root("shared-images");
        if root.exists() {
            fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        }

        let image_dir = ensure_library_image_dir(&root)?;

        assert_eq!(image_dir, root.join("assets").join("images"));
        assert!(image_dir.is_dir());
        fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        Ok(())
    }
}
