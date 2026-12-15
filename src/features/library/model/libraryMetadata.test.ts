// @vitest-environment happy-dom
/**
 * [INPUT]: 依赖 Vitest、真实 LibrarySaveCoordinator、索引适配器、历史快照与 Tauri invoke 替身
 * [OUTPUT]: 验证已确认基线、多篇合并、重试、跨库隔离、结构回退与浏览器存储兼容
 * [POS]: library 索引传输回归边界，锁定当前正文与版本正文的不同归属
 * [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
 */
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WritingProject, WritingSheet } from "@/shared/types";
import { LibrarySaveCoordinator } from "@/features/library/model/librarySaveCoordinator";
import { createProjectMetadataSaver, loadBrowserProjects } from "@/features/library/model/persistence";
import { createManualSaveVersion } from "@/features/library/model/sheetVersions";
import type { MetadataBatch } from "@/features/library/model/libraryMetadata";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const path = "/tmp/index-fixture";
const call = vi.mocked(invoke);

function sheet(id: string): WritingSheet {
  return {
    id,
    title: id,
    body: "实时正文" + id,
    updatedAt: "2026-01-01",
    createdAt: "2026-01-01",
    description: "",
    properties: {},
    tags: [],
    targetWords: 1000,
  };
}

function project(id = "p"): WritingProject {
  return {
    id,
    title: "项目",
    status: "构思",
    projectGoal: { enabled: false, unit: "words", target: 0 },
    sheets: [sheet(id + "1"), sheet(id + "2")],
    updatedAt: "2026-01-01",
    documentPropertyDefinitions: [],
  };
}

function edit(p: WritingProject, index: number, body: string): WritingProject {
  const sheets = p.sheets.slice();
  sheets[index] = createManualSaveVersion(sheets[index], body, "2026-01-02");
  return { ...p, sheets, updatedAt: "2026-01-02" };
}

function batch(index: number) {
  return (call.mock.calls[index][1] as { batch: MetadataBatch }).batch;
}

beforeEach(() => {
  Object.defineProperty(window, "__TAURI_INTERNALS__", { configurable: true, value: {} });
  call.mockReset().mockResolvedValue("receipt");
});
afterEach(() => {
  Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
  vi.useRealTimers();
});

describe("metadata batch", () => {
  it("coalesces multiple projects against the last confirmed snapshot and retains historical bodies", async () => {
    const save = createProjectMetadataSaver();
    const p = project(),
      q = project("q");
    await save([p, q], path);
    const queue = new LibrarySaveCoordinator({ delayMs: 2500, persist: save });
    const a = edit(p, 0, "手动存档");
    const b = edit(q, 1, "第二个项目");
    queue.schedule({ projects: [a, q], libraryPath: path });
    queue.schedule({ projects: [a, b], libraryPath: path });
    await queue.flush();
    expect(call).toHaveBeenCalledTimes(2);
    expect(call.mock.calls[0][0]).toBe("sync_library_metadata_at");
    expect(JSON.stringify(batch(0))).not.toContain("实时正文");
    expect(batch(1)).toEqual({
      kind: "patch",
      base: "receipt",
      changes: [
        { projectIndex: 0, projectId: "p", projectUpdatedAt: a.updatedAt, sheetIndex: 0, sheet: { ...a.sheets[0], body: "" } },
        { projectIndex: 1, projectId: "q", projectUpdatedAt: b.updatedAt, sheetIndex: 1, sheet: { ...b.sheets[1], body: "" } },
      ],
    });
    expect(JSON.stringify(batch(1))).toContain("手动存档");
    expect(a.sheets[0].body).toBe("手动存档");
  });

  it("keeps the last confirmed baseline when a flush fails and incorporates new edits on retry", async () => {
    const save = createProjectMetadataSaver();
    const p = project(),
      a = edit(p, 0, "先写");
    const queue = new LibrarySaveCoordinator({ delayMs: 2500, persist: save });
    await save([p], path);
    call.mockRejectedValueOnce(new Error("disk full"));
    queue.schedule({ projects: [a], libraryPath: path });
    await expect(queue.flush()).rejects.toThrow("disk full");
    expect(call).toHaveBeenCalledTimes(2);
    queue.schedule({ projects: [edit(a, 1, "再写")], libraryPath: path });
    await queue.flush();
    expect(batch(2)).toMatchObject({ kind: "patch", base: "receipt", changes: [{ sheet: { id: "p1" } }, { sheet: { id: "p2" } }] });
  });

  it("waits for the active receipt before calculating a later patch", async () => {
    const save = createProjectMetadataSaver();
    const p = project(),
      a = edit(p, 0, "首版");
    await save([p], path);
    const queue = new LibrarySaveCoordinator({ delayMs: 2500, persist: save });
    let release: (receipt: string) => void = () => {};
    call.mockReturnValueOnce(
      new Promise<string>((resolve) => {
        release = resolve;
      }),
    );
    queue.schedule({ projects: [a], libraryPath: path });
    const flush = queue.flush();
    queue.schedule({ projects: [edit(a, 1, "次版")], libraryPath: path });
    release("newer");
    await flush;
    await queue.flush();
    expect(batch(2)).toMatchObject({ kind: "patch", base: "newer", changes: [{ sheet: { id: "p2" } }] });
  });

  it("falls back only on an explicit baseline rejection and refuses a missing full receipt", async () => {
    const save = createProjectMetadataSaver();
    const p = project(),
      a = edit(p, 1, "保留历史");
    await save([p], path);
    call.mockResolvedValueOnce(null).mockResolvedValueOnce(null);
    await expect(save([a], path)).rejects.toThrow("回执");
    expect(batch(2)).toMatchObject({
      kind: "full",
      projects: [{ sheets: [{ body: "" }, { body: "", versions: [{ body: "保留历史" }] }] }],
    });
    await save([a], path);
    expect(batch(3)).toMatchObject({ kind: "patch", base: "receipt", changes: [{ sheet: { id: "p2" } }] });
  });

  it("requires full snapshots for moves, reorders, project settings and library changes", async () => {
    const save = createProjectMetadataSaver();
    let p = project();
    await save([p], path);
    p = { ...p, sheets: [...p.sheets].reverse() };
    await save([p], path);
    p = { ...p, sheets: [{ ...p.sheets[0], groupId: "another" }, p.sheets[1]] };
    await save([p], path);
    p = { ...p, title: "新项目名" };
    await save([p], path);
    await save([p], "C:\\other");
    expect(call.mock.calls.map((_, i) => batch(i).kind)).toEqual(Array(5).fill("full"));
  });

  it("keeps complete browser snapshots outside desktop IPC", async () => {
    const projects = [edit(project(), 1, "浏览器历史")];
    const browser = "browser://libraries/metadata";
    await createProjectMetadataSaver()(projects, browser);
    expect(loadBrowserProjects(browser)).toEqual(projects);
    expect(call).not.toHaveBeenCalled();
  });
});
