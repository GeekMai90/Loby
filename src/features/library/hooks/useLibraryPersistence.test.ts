// @vitest-environment happy-dom
/**
 * [INPUT]: 依赖 React DOM、Vitest、原生命令替身与真实写作库保存 hook
 * [OUTPUT]: 验证结构任务尚未写盘时手动版本与后续输入的保存顺序、正文分离和历史完整性
 * [POS]: library 的队列组合回归，覆盖延迟结构保存、单文稿写盘、索引基线与立即 flush 的交界处
 * [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
 */
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { useLibraryPersistence } from "@/features/library/hooks/useLibraryPersistence";
import { createManualSaveVersion } from "@/features/library/model/sheetVersions";
import type { WritingProject } from "@/shared/types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/features/assistant/model/agentSettings", () => ({
  loadAgentSettings: () => ({ libraryPath: "/tmp/test-library" }),
  saveAgentSettings: vi.fn(),
}));

it("never lets the pending structural write roll back an immediately saved version", async () => {
  vi.useFakeTimers();
  Object.defineProperty(window, "__TAURI_INTERNALS__", { configurable: true, value: {} });
  const project: WritingProject = {
    id: "project",
    title: "项目",
    status: "初稿",
    updatedAt: "2026-01-01",
    sheets: [
      {
        id: "sheet",
        title: "文稿",
        body: "旧稿",
        tags: [],
        description: "",
        targetWords: 0,
        properties: {},
        updatedAt: "2026-01-01",
        createdAt: "2026-01-01",
      },
    ],
  };
  const calls = vi.mocked(invoke);
  calls.mockImplementation(async (command) => {
    switch (command) {
      case "load_library_at":
        return [project];
      case "centralize_library_images":
      case "load_conversations":
        return [];
      case "save_document_at":
        return { written: true, path: "/tmp/test-library/document.md", revision: 1 };
      case "sync_library_metadata_at":
        return "confirmed";
      default:
        return "/tmp/test-library";
    }
  });
  const noop = () => {};
  let api!: ReturnType<typeof useLibraryPersistence>;
  let current!: WritingProject[];
  let commit!: (projects: WritingProject[]) => void;
  function Harness() {
    const [projects, setProjects] = useState<WritingProject[]>([]);
    const persistence = useLibraryPersistence({
      projects,
      appWindow: null,
      activeProjectId: "project",
      activeSheetId: "sheet",
      activeGroupId: "",
      activeNoteGroupId: "",
      sidebarMode: "library",
      onProjectsChange: setProjects,
      onActiveProjectChange: noop,
      onActiveSheetChange: noop,
      onActiveGroupChange: noop,
      onActiveNoteGroupChange: noop,
      onSidebarModeChange: noop,
      onSheetSearchChange: noop,
    });
    api = persistence;
    current = projects;
    commit = setProjects;
    return null;
  }
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(createElement(Harness)));
    expect(api.persistenceReady).toBe(true);
    const original = current[0];
    const saved = createManualSaveVersion(original.sheets[0], "# 新稿\n\n保存版本", "2026-02-01");
    const next = [{ ...original, sheets: [saved] }, ...current.slice(1)];
    await act(async () => {
      commit(next);
      await api.persistDocumentImmediately(original, saved, next);
    });
    const structureWrites = calls.mock.calls.filter(([cmd]) => cmd === "save_library_at");
    expect(structureWrites).toHaveLength(1);
    expect(structureWrites[0][1]).toMatchObject({ projects: next });
    const typed = { ...saved, body: saved.body + "继续输入", updatedAt: "2026-02-02" };
    await act(async () => commit([{ ...next[0], sheets: [typed] }, ...next.slice(1)]));
    await act(async () => api.flushPendingSave());
    const write = (name: string) => calls.mock.calls.filter(([cmd]) => cmd === name).at(-1)?.[1];
    expect(write("save_document_at")).toMatchObject({ sheet: typed });
    expect(write("sync_library_metadata_at")).toMatchObject({
      batch: { kind: "patch", base: "confirmed", changes: [{ sheet: { ...typed, body: "" } }] },
    });
    expect(typed.versions?.[0].body).toBe(saved.body);
  } finally {
    await act(async () => root.unmount());
    Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
    localStorage.clear();
    vi.useRealTimers();
  }
});
