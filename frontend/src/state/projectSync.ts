import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { create } from "zustand";
import { queryKeys } from "@/data";
import { useAgentStore } from "./agentStore";
import { useSession } from "./session";
import { pushToast } from "./toast";

export type ProjectSyncEvent = {
  rev: number;
  source: "agent" | "user" | "rollback" | string;
  kind: "album" | "doc" | "rule" | "artwork" | string;
  op: "create" | "update" | "delete" | "move" | "rename" | "reorder" | "archive" | "meta" | string;
  projectId?: string | null;
  albumId?: string | null;
  docId?: string | null;
  artworkId?: string | null;
  albumKind?: string | null;
  summary: string;
  timestamp: number;
};

export type ExternalDocNotice = {
  rev: number;
  source: string;
  op: string;
  summary: string;
  timestamp: number;
};

type ProjectSyncState = {
  lastEvent: ProjectSyncEvent | null;
  /** 记录非用户本地发起的文档外部变更，供 DocEditorPanel 判断无感同步或冲突提示。 */
  externalDocNotices: Record<string, ExternalDocNotice>;
  recordEvent: (evt: ProjectSyncEvent) => void;
  clearExternalDocNotice: (docId: string) => void;
};

export const useProjectSyncStore = create<ProjectSyncState>((set) => ({
  lastEvent: null,
  externalDocNotices: {},
  recordEvent: (evt) =>
    set((s) => {
      const next: Partial<ProjectSyncState> = { lastEvent: evt };
      if (
        evt.source !== "user" &&
        (evt.kind === "doc" || evt.kind === "rule") &&
        evt.docId
      ) {
        if (evt.op === "delete") {
          const rest = { ...s.externalDocNotices };
          delete rest[evt.docId];
          next.externalDocNotices = rest;
        } else {
          next.externalDocNotices = {
            ...s.externalDocNotices,
            [evt.docId]: {
              rev: evt.rev,
              source: evt.source,
              op: evt.op,
              summary: evt.summary,
              timestamp: evt.timestamp,
            },
          };
        }
      }
      return next;
    }),
  clearExternalDocNotice: (docId) =>
    set((s) => {
      if (!s.externalDocNotices[docId]) return s;
      const rest = { ...s.externalDocNotices };
      delete rest[docId];
      return { externalDocNotices: rest };
    }),
}));

/** 根据同步事件精准失效相关 React Query 缓存。 */
export function invalidateQueriesForProjectSync(qc: QueryClient, evt: ProjectSyncEvent) {
  void qc.invalidateQueries({ queryKey: queryKeys.albums });

  if (evt.kind === "album") {
    void qc.invalidateQueries({ queryKey: queryKeys.itemsRoot });
    void qc.invalidateQueries({ queryKey: queryKeys.docsRoot });
    return;
  }

  if (evt.kind === "doc" || evt.kind === "rule") {
    if (evt.albumId) {
      void qc.invalidateQueries({ queryKey: queryKeys.docs(evt.albumId) });
    } else {
      void qc.invalidateQueries({ queryKey: queryKeys.docsRoot });
    }
    return;
  }

  if (evt.kind === "artwork") {
    if (evt.albumId) {
      void qc.invalidateQueries({ queryKey: queryKeys.items(evt.albumId) });
    } else {
      void qc.invalidateQueries({ queryKey: queryKeys.itemsRoot });
    }
  }
}

/** 当漫画项目被删除或取消漫画项目标记时，自动清理所有绑定了该项目的 Agent 会话。 */
function cleanupStaleSessionProjectBindings(evt: ProjectSyncEvent) {
  if (evt.kind !== "album" || !evt.albumId) return;
  const becameInvalid =
    evt.op === "delete" ||
    (evt.op === "meta" && evt.albumKind !== undefined && evt.albumKind !== "comicProject");
  if (!becameInvalid) return;

  const targetId = evt.albumId;
  const clearedSessions = new Set<string>();
  for (const tid of useAgentStore.tabIds()) {
    const store = useAgentStore.forTab(tid);
    const sess = store.getState().activeSession;
    if (sess && sess.llmParams?.projectId === targetId && !clearedSessions.has(sess.id)) {
      clearedSessions.add(sess.id);
      void store.getState().updateModel({
        llmParams: { ...(sess.llmParams ?? {}), projectId: null },
      });
    }
  }
  if (clearedSessions.size > 0) {
    pushToast(
      evt.op === "delete"
        ? "当前绑定的漫画项目已被删除，Agent 已自动切换为「无项目」"
        : "当前绑定的目录已取消漫画项目标记，Agent 已自动切换为「无项目」",
      "warn",
    );
  }
}

/** 当外部（Agent / 撤回）删除了当前正在编辑的文档时，自动关闭编辑器并提示。 */
function handleExternalDocDeletion(evt: ProjectSyncEvent) {
  if (evt.source === "user" || evt.op !== "delete" || !evt.docId) return;
  if (evt.kind !== "doc" && evt.kind !== "rule") return;
  for (const tid of useSession.tabIds()) {
    const st = useSession.forTab(tid);
    if (st.getState().openDocId === evt.docId) {
      st.getState().setOpenDocId(null);
      pushToast(`当前文档已被外部删除（${evt.summary}）`, "warn");
    }
  }
}

/**
 * 挂载在 `WorkbenchProvider` 中，负责 Agent ↔ 漫画项目数据的运行态实时同步：
 * 1. 监听后端 `agent://project-sync` 精准刷新图库目录、文档、规则与图片缓存；
 * 2. 将 Agent/回滚对文档的变更通知传递给 `DocEditorPanel` 实现无感同步与冲突保护；
 * 3. 项目删除或取消漫画项目标记时自动清理失效的 Agent 会话项目绑定。
 */
export function useProjectSync() {
  const qc = useQueryClient();

  useEffect(() => {
    let unsub: (() => void) | null = null;
    let cancelled = false;

    const bind = async () => {
      const fn = await listen<ProjectSyncEvent>("agent://project-sync", (e) => {
        const evt = e.payload;
        if (!evt) return;
        useProjectSyncStore.getState().recordEvent(evt);
        invalidateQueriesForProjectSync(qc, evt);
        cleanupStaleSessionProjectBindings(evt);
        handleExternalDocDeletion(evt);
      });
      if (cancelled) fn();
      else unsub = fn;
    };

    void bind();
    return () => {
      cancelled = true;
      unsub?.();
    };
  }, [qc]);
}
