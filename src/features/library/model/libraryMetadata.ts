/**
 * [INPUT]: 依赖不可变 WritingProject 快照与原生索引写入回执
 * [OUTPUT]: 提供项目字段等价判断与按写作库隔离的 createMetadataWriter，比较上次成功快照并生成完整或增量索引请求
 * [POS]: library 保存队列与 IPC 之间的差异边界，保留版本正文，仅剥离当前 Markdown；失败不推进基线
 * [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
 */
import type { WritingProject, WritingSheet } from "@/shared/types";

interface SheetPatch {
  projectIndex: number;
  projectId: string;
  projectUpdatedAt: string;
  sheetIndex: number;
  sheet: WritingSheet;
}

export type MetadataBatch = { kind: "full"; projects: WritingProject[] } | { kind: "patch"; base: string; changes: SheetPatch[] };

export function sameProjectMetadata(previous: WritingProject, current: WritingProject): boolean {
  const keys = new Set([...Object.keys(previous), ...Object.keys(current)]);
  for (const key of keys) {
    if (key === "sheets" || key === "updatedAt") continue;
    if (!Object.is(previous[key as keyof WritingProject], current[key as keyof WritingProject])) return false;
  }
  return true;
}

function changedSheets(previous: WritingProject[], projects: WritingProject[]): SheetPatch[] | null {
  if (previous.length !== projects.length) return null;
  const changes: SheetPatch[] = [];
  for (let projectIndex = 0; projectIndex < projects.length; projectIndex++) {
    const project = projects[projectIndex];
    const before = previous[projectIndex];
    if (project === before) continue;
    if (!sameProjectMetadata(before, project) || before.sheets.length !== project.sheets.length) return null;
    const start = changes.length;
    for (let sheetIndex = 0; sheetIndex < project.sheets.length; sheetIndex++) {
      const sheet = project.sheets[sheetIndex];
      const old = before.sheets[sheetIndex];
      if (sheet === old) continue;
      if (old.id !== sheet.id || old.groupId !== sheet.groupId) return null;
      changes.push({ projectIndex, projectId: project.id, projectUpdatedAt: project.updatedAt, sheetIndex, sheet: { ...sheet, body: "" } });
    }
    if (start === changes.length && project.updatedAt !== before.updatedAt) return null;
  }
  return changes;
}

export function createMetadataWriter(write: (path: string, batch: MetadataBatch) => Promise<string | null>) {
  let saved: { path: string; projects: WritingProject[]; digest: string } | undefined;
  return async (projects: WritingProject[], path: string): Promise<string> => {
    const base = saved?.path === path ? saved : undefined;
    const changes = base && changedSheets(base.projects, projects);
    // 队列合并的是整个最新快照。只在实际执行时比较，不能把最后一次编辑当作全部待写变化。
    let digest = base && changes ? await write(path, { kind: "patch", base: base.digest, changes }) : null;
    if (digest === null) {
      digest = await write(path, {
        kind: "full",
        projects: projects.map((project) => ({ ...project, sheets: project.sheets.map((sheet) => ({ ...sheet, body: "" })) })),
      });
    }
    if (!digest) throw new Error("写作库索引缺少保存回执");
    saved = { path, projects, digest };
    return path;
  };
}
