import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { agentApi } from "@/api/agent";
import { generationApi } from "@/api";
import {
  activeRefs,
  applySizeToForm,
  defaultChar,
  formToPayload,
  persistDraft,
  queryKeys,
} from "@/data";
import type { ArtistTaggingStatus, Character, GenderId, StudioForm } from "@/data/types";
import { useArtistTaggingStore } from "./artistTaggingStore";
import { useAgentSharedStore, useAgentStore } from "./agentStore";
import { useSession } from "./session";
import { getSettings } from "./settingsStore";
import { useStudioStore } from "./studioStore";
import { useTabs } from "./tabs";
import { runInTab } from "./scoped";
import { setJobTab } from "./jobTabs";
import { pushToast } from "./toast";

type StudioRpcPayload = {
  requestId: string;
  action: "get" | "update" | "generate";
  open_studio?: boolean;
  tab_id?: string;
  sessionId?: string;
  prompt?: string;
  uc?: string;
  characters?: Array<{
    prompt: string;
    uc?: string;
    x?: number;
    y?: number;
    gender?: GenderId;
    enabled?: boolean;
  }>;
  model?: string;
  effort?: "high" | "medium";
  v5Mode?: "anime" | "furry";
  quality?: "off" | "official" | "gallery";
  aspect?: "port" | "land" | "square";
  preset?: "Small" | "Normal" | "Large";
  width?: number;
  height?: number;
  sampler?: string;
  steps?: number;
  scale?: number;
  cfgRescale?: number;
  seed?: number;
  nSamples?: number;
  useCoords?: boolean;
};

function findSessionOwnerTabId(sessionId?: string): string | null {
  if (!sessionId) return null;
  const mapped = useAgentSharedStore.getState().sessionTabMap[sessionId];
  if (mapped) return mapped;
  for (const tid of useAgentStore.tabIds()) {
    if (useAgentStore.forTab(tid).getState().activeId === sessionId) {
      return tid;
    }
  }
  return null;
}

function isRegularTab(view: string): boolean {
  return view !== "album" && view !== "web";
}

function resolveStudioTabId(
  openIfMissing: boolean,
  focusTab: boolean,
  explicitTabId?: string,
  sessionId?: string,
): string | null {
  const { tabs, activeId, activateTab, openTab } = useTabs.getState();

  if (explicitTabId) {
    const targeted = tabs.find((t) => t.id === explicitTabId);
    if (targeted && isRegularTab(targeted.view)) {
      if (focusTab) {
        if (targeted.view !== "studio") useSession.forTab(targeted.id).getState().setView("studio");
        if (targeted.id !== activeId) activateTab(targeted.id);
      }
      return targeted.id;
    }
  }

  // 若 RPC 来自某个特定标签页的 Agent 会话，始终绑定到该会话归属的标签页自身，
  // 不要求其当前停留在 studio 视图，也绝不跨标签页读取其他生图室标签。
  const ownerTabId = findSessionOwnerTabId(sessionId);
  if (ownerTabId) {
    const owner = tabs.find((t) => t.id === ownerTabId);
    if (owner) {
      if (isRegularTab(owner.view)) {
        if (focusTab && owner.view !== "studio") {
          useSession.forTab(owner.id).getState().setView("studio");
        }
        return owner.id;
      }
      return openIfMissing ? openTab("studio") : null;
    }
  }

  // 无特定会话归属时，只使用当前激活的标签页自身（不跨标签回退到其他生图室标签）
  const active = tabs.find((t) => t.id === activeId);
  if (active && isRegularTab(active.view)) {
    if (focusTab && active.view !== "studio") {
      useSession.forTab(active.id).getState().setView("studio");
    }
    return active.id;
  }

  if (!openIfMissing) return null;
  const existingStudio = tabs.find((t) => t.view === "studio");
  if (existingStudio) {
    if (focusTab && existingStudio.id !== activeId) activateTab(existingStudio.id);
    return existingStudio.id;
  }
  return openTab("studio");
}

/** 返回当前激活标签页自身的生图室表单（不跨标签页读取其他标签）。 */
export function getSelectedStudioForm(): StudioForm | null {
  const tabId = resolveStudioTabId(false, false);
  if (!tabId) return null;
  return useStudioStore.forTab(tabId).getState().form;
}

/** 捕获当前生图室标签的完整表单快照，供撤回前快照或手动快照保存。 */
export function captureStudioSnapshot(preferredTabId?: string): { tabId: string; form: StudioForm } | null {
  const tabId = resolveStudioTabId(false, false, preferredTabId);
  if (!tabId) return null;
  const form = useStudioStore.forTab(tabId).getState().form;
  return { tabId, form: JSON.parse(JSON.stringify(form)) as StudioForm };
}

/** 切换到指定生图室标签并确保其停留在 `studio` 视图；若原标签已关闭则优先在当前普通标签切回 `studio`。 */
export function focusStudioTab(preferredTabId?: string): string | null {
  return resolveStudioTabId(true, true, preferredTabId);
}

/** 将快照中保存的 `{ tabId, form }` 精准还原回对应生图室标签（原标签已关则回退到调用方标签）。 */
export function applyStudioSnapshot(
  studioRestore?: { tabId?: string; form?: unknown } | null,
  fallbackTabId?: string,
): boolean {
  if (!studioRestore || !studioRestore.form || typeof studioRestore.form !== "object") {
    return false;
  }
  const targetTabId =
    resolveStudioTabId(false, false, studioRestore.tabId) ??
    resolveStudioTabId(false, false, fallbackTabId);
  if (!targetTabId) return false;
  const restored = studioRestore.form as StudioForm;
  runInTab(targetTabId, () => {
    const store = useStudioStore.getState();
    store.setForm(restored);
    if (getSettings().generation.draftSave) persistDraft(restored, targetTabId);
  });
  return true;
}

export async function handleStudioRpc(payload: StudioRpcPayload): Promise<Record<string, unknown>> {
  const openStudio = payload.open_studio !== false;
  if (payload.action === "get") {
    const tabId = resolveStudioTabId(false, false, payload.tab_id, payload.sessionId);
    if (!tabId) {
      return {
        hasOpenStudioTab: false,
        note: "当前没有可用的「生图室」表单；调用 update 时可自动新建并填入。",
      };
    }
    const tab = useTabs.getState().tabs.find((t) => t.id === tabId);
    const form = useStudioStore.forTab(tabId).getState().form;
    return {
      hasOpenStudioTab: true,
      tabId,
      isActiveTabStudio: tab?.view === "studio" && tabId === useTabs.getState().activeId,
      form,
    };
  }

  const tabId = resolveStudioTabId(true, openStudio, payload.tab_id, payload.sessionId);
  if (!tabId) throw new Error("无法定位或创建生图室标签页");

  if (payload.action === "update") {
    const { previousForm, updatedForm } = runInTab(tabId, () => {
      const store = useStudioStore.getState();
      const previousForm = JSON.parse(JSON.stringify(store.form)) as StudioForm;
      let next: StudioForm = { ...store.form };
      if (typeof payload.prompt === "string") next.prompt = payload.prompt;
      if (typeof payload.uc === "string") next.uc = payload.uc;
      if (Array.isArray(payload.characters)) {
        next.characters = payload.characters.map((c): Character => ({
          ...defaultChar({ gender: c.gender || "f" }),
          prompt: c.prompt || "",
          uc: c.uc || "",
          x: typeof c.x === "number" ? Math.max(0, Math.min(1, c.x)) : 0.5,
          y: typeof c.y === "number" ? Math.max(0, Math.min(1, c.y)) : 0.5,
          gender: c.gender || "f",
          enabled: c.enabled !== false,
        }));
      }
      if (typeof payload.model === "string" && payload.model) next.model = payload.model;
      if (payload.effort === "high" || payload.effort === "medium") next.effort = payload.effort;
      if (payload.v5Mode === "anime" || payload.v5Mode === "furry") next.v5Mode = payload.v5Mode;
      if (payload.quality === "off" || payload.quality === "official" || payload.quality === "gallery") {
        next.quality = payload.quality;
      }
      if (payload.preset || payload.aspect) {
        next = applySizeToForm(next, payload.preset ?? next.preset, payload.aspect ?? next.aspect);
      }
      if (typeof payload.width === "number" && payload.width >= 64) next.width = Math.round(payload.width / 64) * 64;
      if (typeof payload.height === "number" && payload.height >= 64) next.height = Math.round(payload.height / 64) * 64;
      if (typeof payload.sampler === "string" && payload.sampler) next.sampler = payload.sampler;
      if (typeof payload.steps === "number") next.steps = Math.max(1, Math.min(50, Math.round(payload.steps)));
      if (typeof payload.scale === "number") next.scale = Math.max(0, Math.min(30, payload.scale));
      if (typeof payload.cfgRescale === "number") next.cfgRescale = Math.max(0, Math.min(1, payload.cfgRescale));
      if (typeof payload.seed === "number") next.seed = Math.round(payload.seed);
      if (typeof payload.nSamples === "number") next.nSamples = Math.max(1, Math.min(4, Math.round(payload.nSamples)));
      if (typeof payload.useCoords === "boolean") next.useCoords = payload.useCoords;
      store.setForm(next);
      if (getSettings().generation.draftSave) persistDraft(next, tabId);
      return { previousForm, updatedForm: next };
    });
    pushToast("智能体已更新生图室参数");
    return {
      tabId,
      updated: true,
      characterCount: updatedForm.characters.length,
      width: updatedForm.width,
      height: updatedForm.height,
      previousForm,
      form: updatedForm,
    };
  }

  if (payload.action === "generate") {
    const state = useStudioStore.forTab(tabId).getState();
    const ignoredReferenceCount = activeRefs(state.references).length;
    const req = formToPayload(state.form);
    const job = await generationApi.submitJob(req);
    if (job?.id) setJobTab(job.id, tabId);
    pushToast(
      ignoredReferenceCount > 0
        ? "智能体已提交生图室任务（暂未携带当前精确参考）"
        : "智能体已提交生图室任务",
      ignoredReferenceCount > 0 ? "warn" : undefined,
    );
    return { tabId, submitted: true, jobId: job?.id || "", ignoredReferenceCount };
  }

  throw new Error(`未知生图室操作: ${payload.action}`);
}

/** 挂载在 WorkbenchProvider 中，负责监听 Agent 流式事件、生图室 RPC 与工作台数据同步。 */
export function useAgentBridge() {
  const qc = useQueryClient();

  useEffect(() => {
    const tabStore = useAgentStore.getState();
    if (tabStore.panelOpen) {
      void tabStore.hydrate();
    }

    const unsubs: Array<() => void> = [];
    let cancelled = false;

    const bind = async () => {
      const u1 = await listen<{
        sessionId: string;
        textDelta?: string | null;
        thinkingDelta?: string | null;
      }>("agent://stream", (e) => {
        useAgentSharedStore.getState().onStreamEvent(e.payload);
      });
      const u2 = await listen<{
        sessionId: string;
        kind: "use" | "result" | "progress" | "system_update";
        id: string;
        tool: string;
        input?: Record<string, unknown>;
        output?: unknown;
        isError?: boolean;
        reason?: string;
        text?: string;
        addedTools?: string[];
        removedToolNames?: string[];
      }>("agent://tool", (e) => {
        useAgentSharedStore.getState().onToolEvent(e.payload);
      });
      const u3 = await listen<{
        sessionId: string;
        phase: string;
        attempt?: number;
        max?: number;
      }>("agent://status", (e) => {
        useAgentSharedStore.getState().onStatusEvent(e.payload);
      });
      const u4 = await listen<StudioRpcPayload>("agent://studio-rpc", async (e) => {
        const reqId = e.payload?.requestId;
        if (!reqId) return;
        try {
          const data = await handleStudioRpc(e.payload);
          await agentApi.replyStudioRpc({ requestId: reqId, ok: true, data });
        } catch (err) {
          await agentApi.replyStudioRpc({
            requestId: reqId,
            ok: false,
            error: (err as Error).message || "生图室操作失败",
          });
        }
      });
      const u5 = await listen<{ scope?: string }>("agent://workbench-sync", (e) => {
        const scope = e.payload?.scope;
        if (scope === "basket") {
          void qc.invalidateQueries({ queryKey: queryKeys.artistBasket });
        } else if (scope === "gallery") {
          void qc.invalidateQueries({ queryKey: queryKeys.albums });
          void qc.invalidateQueries({ queryKey: queryKeys.itemsRoot });
          void qc.invalidateQueries({ queryKey: queryKeys.docsRoot });
        }
      });
      const u6 = await listen<ArtistTaggingStatus>("artist-tagger://progress", (e) => {
        if (e.payload) {
          useArtistTaggingStore.getState().setStatus(e.payload);
        }
      });
      void useArtistTaggingStore.getState().refresh();

      if (cancelled) {
        u1();
        u2();
        u3();
        u4();
        u5();
        u6();
      } else {
        unsubs.push(u1, u2, u3, u4, u5, u6);
      }
    };

    void bind();
    return () => {
      cancelled = true;
      for (const fn of unsubs) fn();
    };
  }, [qc]);
}
