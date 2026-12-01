import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { agentApi } from "@/api/agent";
import { generationApi } from "@/api";
import {
  applySizeToForm,
  defaultChar,
  formToPayload,
  persistDraft,
  queryKeys,
} from "@/data";
import type { Character, GenderId, StudioForm } from "@/data/types";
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

function resolveStudioTabId(
  openIfMissing: boolean,
  focusTab: boolean,
  explicitTabId?: string,
  sessionId?: string,
): string | null {
  const { tabs, activeId, lastStudioTabId, activateTab, openTab } = useTabs.getState();

  if (explicitTabId) {
    const targeted = tabs.find((t) => t.id === explicitTabId && t.view === "studio");
    if (targeted) {
      if (focusTab && targeted.id !== activeId) activateTab(targeted.id);
      return targeted.id;
    }
  }

  // 若 RPC 来自某个特定标签页的 Agent 会话，且该标签本身就是生图室，优先精准路由到该标签（后台不抢焦点）
  const ownerTabId = findSessionOwnerTabId(sessionId);
  if (ownerTabId) {
    const ownerStudio = tabs.find((t) => t.id === ownerTabId && t.view === "studio");
    if (ownerStudio) {
      return ownerStudio.id;
    }
  }

  // 1. 始终优先使用用户当前选中的标签窗口（只要它是生图室）
  const active = tabs.find((t) => t.id === activeId);
  if (active?.view === "studio") return active.id;

  // 2. 若当前停留在其他视图（如图库/历史），回退到用户最近一次选中的生图室标签窗口
  if (lastStudioTabId) {
    const recent = tabs.find((t) => t.id === lastStudioTabId && t.view === "studio");
    if (recent) {
      if (focusTab) activateTab(recent.id);
      return recent.id;
    }
  }

  // 3. 兜底查找已有生图室标签
  const existing = tabs.find((t) => t.view === "studio");
  if (existing) {
    if (focusTab) activateTab(existing.id);
    return existing.id;
  }
  if (!openIfMissing) return null;

  // 4. 当前没有生图室标签时，优先复用当前激活的常规标签切到生图室视图，避免凭空新开标签窗口
  if (active && active.view !== "album" && active.view !== "web") {
    if (focusTab) {
      useSession.forTab(active.id).getState().setView("studio");
    }
    return active.id;
  }

  return openTab("studio");
}

/** 返回当前选中的生图室标签表单（优先级：当前选中标签 → 最近选中的生图室标签 → 首个生图室标签）。 */
export function getSelectedStudioForm(): StudioForm | null {
  const tabId = resolveStudioTabId(false, false);
  if (!tabId) return null;
  return useStudioStore.forTab(tabId).getState().form;
}

export async function handleStudioRpc(payload: StudioRpcPayload): Promise<Record<string, unknown>> {
  const openStudio = payload.open_studio !== false;
  if (payload.action === "get") {
    const tabId = resolveStudioTabId(false, false, payload.tab_id, payload.sessionId);
    if (!tabId) {
      return {
        hasOpenStudioTab: false,
        note: "当前没有打开「生图室」标签页；调用 update 时可自动新建并填入。",
      };
    }
    const form = useStudioStore.forTab(tabId).getState().form;
    return {
      hasOpenStudioTab: true,
      tabId,
      isActiveTabStudio: tabId === useTabs.getState().activeId,
      form,
    };
  }

  const tabId = resolveStudioTabId(true, openStudio, payload.tab_id, payload.sessionId);
  if (!tabId) throw new Error("无法定位或创建生图室标签页");

  if (payload.action === "update") {
    const updatedForm = runInTab(tabId, () => {
      const store = useStudioStore.getState();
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
      return next;
    });
    pushToast("智能体已更新生图室参数");
    return {
      tabId,
      updated: true,
      characterCount: updatedForm.characters.length,
      width: updatedForm.width,
      height: updatedForm.height,
    };
  }

  if (payload.action === "generate") {
    const form = useStudioStore.forTab(tabId).getState().form;
    const req = formToPayload(form);
    const job = await generationApi.submitJob(req);
    if (job?.id) setJobTab(job.id, tabId);
    pushToast("智能体已提交生图室任务");
    return { tabId, submitted: true, jobId: job?.id || "" };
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
        kind: "use" | "result" | "progress";
        id: string;
        tool: string;
        input?: Record<string, unknown>;
        output?: unknown;
        isError?: boolean;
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
      const u6 = await listen<{ sessionId?: string; status?: string; toolName?: string }>(
        "agent://tool",
        (e) => {
          const name = e.payload?.toolName;
          const status = e.payload?.status;
          if (
            status === "done" &&
            (name === "GalleryProject" ||
              name === "NovelAI" ||
              name === "ComicTypeset" ||
              name === "ImageOverlay")
          ) {
            void qc.invalidateQueries({ queryKey: queryKeys.albums });
            void qc.invalidateQueries({ queryKey: queryKeys.itemsRoot });
            void qc.invalidateQueries({ queryKey: queryKeys.docsRoot });
          }
        },
      );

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
