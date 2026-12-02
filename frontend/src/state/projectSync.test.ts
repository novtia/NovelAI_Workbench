import { describe, expect, it, vi } from "vitest";
import type { QueryClient } from "@tanstack/react-query";
import { queryKeys } from "@/data";

vi.mock("./toast", () => ({ pushToast: vi.fn() }));

import {
  invalidateQueriesForProjectSync,
  useProjectSyncStore,
  type ProjectSyncEvent,
} from "./projectSync";

describe("projectSync", () => {
  it("tracks external doc updates and ignores user-originated doc events", () => {
    const store = useProjectSyncStore.getState();

    // 用户本地操作不产生外部冲突通知
    store.recordEvent({
      rev: 1,
      source: "user",
      kind: "rule",
      op: "update",
      albumId: "alb_1",
      docId: "doc_u",
      summary: "用户编辑规则",
      timestamp: 100,
    });
    expect(useProjectSyncStore.getState().externalDocNotices["doc_u"]).toBeUndefined();

    // Agent 外部更新写入外部通知
    store.recordEvent({
      rev: 2,
      source: "agent",
      kind: "rule",
      op: "update",
      albumId: "alb_1",
      docId: "doc_1",
      summary: "Agent 修改项目规则",
      timestamp: 200,
    });
    expect(useProjectSyncStore.getState().externalDocNotices["doc_1"]?.rev).toBe(2);

    // 外部删除自动清理通知
    store.recordEvent({
      rev: 3,
      source: "agent",
      kind: "rule",
      op: "delete",
      albumId: "alb_1",
      docId: "doc_1",
      summary: "Agent 删除项目规则",
      timestamp: 300,
    });
    expect(useProjectSyncStore.getState().externalDocNotices["doc_1"]).toBeUndefined();
  });

  it("invalidates targeted React Query keys per sync event kind", () => {
    const invalidated: unknown[] = [];
    const mockQc = {
      invalidateQueries: vi.fn((opts: { queryKey: unknown }) => {
        invalidated.push(opts.queryKey);
        return Promise.resolve();
      }),
    } as unknown as QueryClient;

    const docEvt: ProjectSyncEvent = {
      rev: 4,
      source: "agent",
      kind: "rule",
      op: "update",
      albumId: "alb_scripts",
      docId: "doc_r1",
      summary: "更新规则",
      timestamp: 400,
    };
    invalidateQueriesForProjectSync(mockQc, docEvt);
    expect(invalidated).toContainEqual(queryKeys.albums);
    expect(invalidated).toContainEqual(queryKeys.docs("alb_scripts"));
    expect(invalidated).not.toContainEqual(queryKeys.itemsRoot);
  });
});
