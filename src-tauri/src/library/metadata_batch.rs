//! [INPUT]: 依赖写作库写锁、WritingProject 索引格式、serde_json 原始文稿片段、CRC32 与原子替换
//! [OUTPUT]: 提供 MetadataBatch 与 sync_library_metadata_to_path，成功返回索引指纹，缺少匹配基线时请求完整快照
//! [POS]: library 的增量 IPC 合并边界，仅更新索引，不触碰 Markdown 或单文稿保存队列
//! [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
use super::save::{library_write_lock, write_owned_library_index};
use crate::fs_paths::write_changed_file;
use crate::models::{SheetVersion, WritingProject, WritingSheet};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum MetadataBatch {
    Full {
        projects: Vec<WritingProject>,
    },
    Patch {
        base: String,
        changes: Vec<SheetPatch>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SheetPatch {
    project_index: usize,
    project_id: String,
    project_updated_at: String,
    sheet_index: usize,
    sheet: WritingSheet,
}

fn index_digest(bytes: &[u8]) -> String {
    format!("{}-{:08x}", bytes.len(), crc32fast::hash(bytes))
}

// 让 serde 继续拥有字段编码与缩进，未变文稿直接借用原索引字节，避免复制全部历史版本。
#[derive(Serialize)]
#[serde(untagged)]
enum IndexedSheet<'a> {
    Original(&'a RawValue),
    Changed(Box<WritingSheet>),
}

impl<'de> Deserialize<'de> for IndexedSheet<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <&RawValue>::deserialize(deserializer).map(Self::Original)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexedHistory {
    id: String,
    group_id: String,
    #[serde(default)]
    versions: Vec<SheetVersion>,
}

// 版本只能从头部添加，达到上限后才从尾部淘汰。冲突时保留磁盘现场，由原队列报告并重试。
fn verify_history(previous: &[SheetVersion], next: &[SheetVersion]) -> Result<(), String> {
    const HISTORY_LIMIT: usize = 20;
    let Some(head) = previous.first() else {
        return Ok(());
    };
    if let Some(start) = next.iter().position(|version| version.id == head.id) {
        let retained = &next[start..];
        if (retained.len() == previous.len() || next.len() == HISTORY_LIMIT)
            && retained.len() <= previous.len()
            && retained
                .iter()
                .zip(previous)
                .all(|(a, b)| a.id == b.id && a.body == b.body)
        {
            return Ok(());
        }
    } else if next.len() == HISTORY_LIMIT
        && next.iter().all(|candidate| {
            candidate.created_at > head.created_at
                && !previous.iter().any(|old| old.id == candidate.id)
        })
    {
        // 长时间写入失败后，恢复时可能已有一整个窗口的新快照。
        return Ok(());
    }
    Err("文稿历史版本发生冲突，已保留原索引。".to_string())
}

fn check_full_history(root: &Path, projects: &[WritingProject]) -> Result<(), String> {
    let indexed = super::load_library_index(root)?;
    let next: HashMap<_, _> = projects
        .iter()
        .flat_map(|p| &p.sheets)
        .map(|sheet| (&sheet.id, &sheet.versions))
        .collect();
    for old in indexed.iter().flat_map(|p| &p.sheets) {
        if old.versions.is_empty() {
            continue;
        }
        let versions = next
            .get(&old.id)
            .ok_or("索引缺少已有历史版本的文稿，已保留原索引。")?;
        verify_history(&old.versions, versions)?;
    }
    Ok(())
}

pub(crate) fn sync_library_metadata_to_path(
    root: &Path,
    batch: MetadataBatch,
) -> Result<Option<String>, String> {
    let _guard = library_write_lock()
        .lock()
        .map_err(|error| error.to_string())?;
    let (base, changes) = match batch {
        MetadataBatch::Full { projects } => {
            check_full_history(root, &projects)?;
            let index = write_owned_library_index(root, projects)?;
            return Ok(Some(index_digest(index.as_bytes())));
        }
        MetadataBatch::Patch { base, changes } => (base, changes),
    };
    let path = root.join(".loby/library.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if index_digest(&bytes) != base {
        // 重建或其他写入使基线失效，完整请求会在同一写锁内重新核验磁盘历史。
        return Ok(None);
    }
    if changes.is_empty() {
        return Ok(Some(base));
    }
    let mut projects: Vec<WritingProject<IndexedSheet>> =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    for mut change in changes {
        let Some(project) = projects.get_mut(change.project_index) else {
            return Ok(None);
        };
        let Some(slot) = project.sheets.get_mut(change.sheet_index) else {
            return Ok(None);
        };
        let IndexedSheet::Original(raw) = slot else {
            return Ok(None);
        };
        let identity: IndexedHistory =
            serde_json::from_str(raw.get()).map_err(|error| error.to_string())?;
        if project.id != change.project_id
            || identity.id != change.sheet.id
            || identity.group_id != change.sheet.group_id
        {
            return Ok(None);
        }
        verify_history(&identity.versions, &change.sheet.versions)?;
        change.sheet.body.clear();
        project.updated_at = change.project_updated_at;
        *slot = IndexedSheet::Changed(Box::new(change.sheet));
    }
    let mut index = Vec::with_capacity(bytes.len());
    serde_json::to_writer_pretty(&mut index, &projects).map_err(|error| error.to_string())?;
    if index != bytes {
        write_changed_file(&path, &index, || {})?;
    }
    Ok(Some(index_digest(&index)))
}
