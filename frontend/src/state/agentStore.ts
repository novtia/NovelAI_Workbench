import { create } from "zustand";
import {
  agentApi,
  type AgentAttachment,
  type AgentMessage,
  type AgentSession,
  type AgentSessionSummary,
  type AgentSettings,
  type AgentSnapshotSummary,
  type AssistantBlock,
  type AskUserQuestion,
  type ModelParamSettings,
  type PendingAskUser,
  type PublicModelProvider,
  type WithdrawPreview,
} from "@/api/agent";
import { activeTab, createTabScopedStore, MAIN_TAB_ID, onTabDispose } from "./scoped";
import { pushToast } from "./toast";

export const AGENT_LAYOUT_KEY = "wb.agent.layout";
export const AGENT_TAB_STATE_PREFIX = "wb.agent.tab";
export const AGENT_PANEL_MIN = 320;
export const AGENT_PANEL_MAX = 680;
export const AGENT_PANEL_DEFAULT = 400;

export function clampAgentWidth(width: number, viewportWidth?: number): number {
  const maxByViewport = viewportWidth ? Math.max(AGENT_PANEL_MIN, viewportWidth - 520) : AGENT_PANEL_MAX;
  const hi = Math.min(AGENT_PANEL_MAX, maxByViewport);
  return Math.round(Math.max(AGENT_PANEL_MIN, Math.min(hi, width)));
}

type PersistedAgentTab = {
  open: boolean;
  width: number;
  activeId: string | null;
};

function agentTabStorageKey(tabId: string) {
  return `${AGENT_TAB_STATE_PREFIX}:${tabId}`;
}

function loadLegacyLayout(): { open?: boolean; width?: number } {
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(AGENT_LAYOUT_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as { open?: unknown; width?: unknown };
    return {
      open: typeof parsed.open === "boolean" ? parsed.open : undefined,
      width:
        typeof parsed.width === "number" && Number.isFinite(parsed.width)
          ? clampAgentWidth(parsed.width)
          : undefined,
    };
  } catch {
    return {};
  }
}

function loadTabLayout(tabId: string): PersistedAgentTab {
  const legacy = loadLegacyLayout();
  const fallbackWidth = legacy.width ?? AGENT_PANEL_DEFAULT;
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(agentTabStorageKey(tabId));
    if (raw) {
      const parsed = JSON.parse(raw) as { open?: unknown; width?: unknown; activeId?: unknown };
      return {
        open: Boolean(parsed.open),
        width:
          typeof parsed.width === "number" && Number.isFinite(parsed.width)
            ? clampAgentWidth(parsed.width)
            : fallbackWidth,
        activeId: typeof parsed.activeId === "string" && parsed.activeId.trim() ? parsed.activeId.trim() : null,
      };
    }
  } catch {
    /* ignore */
  }
  return {
    open: tabId === MAIN_TAB_ID ? Boolean(legacy.open) : false,
    width: fallbackWidth,
    activeId: null,
  };
}

function saveTabLayout(tabId: string, layout: PersistedAgentTab) {
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(agentTabStorageKey(tabId), JSON.stringify(layout));
    }
  } catch {
    /* ignore */
  }
}

function savePreferredWidth(width: number) {
  try {
    if (typeof localStorage !== "undefined") {
      const legacy = loadLegacyLayout();
      localStorage.setItem(AGENT_LAYOUT_KEY, JSON.stringify({ ...legacy, width }));
    }
  } catch {
    /* ignore */
  }
}

export function removeTabAgentState(tabId: string) {
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.removeItem(agentTabStorageKey(tabId));
    }
  } catch {
    /* ignore */
  }
}

export function applyStreamDelta(
  blocks: AssistantBlock[],
  textDelta?: string | null,
  thinkingDelta?: string | null,
): AssistantBlock[] {
  const next = blocks.slice();
  if (thinkingDelta) {
    let segStart = 0;
    for (let i = next.length - 1; i >= 0; i--) {
      if (next[i].type === "tool_use" || next[i].type === "system_update") {
        segStart = i + 1;
        break;
      }
    }
    const now = Date.now();
    let merged = false;
    for (let i = segStart; i < next.length; i++) {
      const b = next[i];
      if (b.type === "thinking") {
        next[i] = {
          ...b,
          content: b.content + thinkingDelta,
          duration_ms: b.started_at ? Math.max(0, now - b.started_at) : b.duration_ms,
        };
        merged = true;
        break;
      }
    }
    if (!merged) {
      next.splice(segStart, 0, {
        type: "thinking",
        content: thinkingDelta,
        started_at: now,
        duration_ms: 0,
      });
    }
  }
  if (textDelta) {
    const last = next[next.length - 1];
    if (last && last.type === "text") {
      next[next.length - 1] = { ...last, content: last.content + textDelta };
    } else {
      next.push({ type: "text", content: textDelta });
    }
  }
  return next;
}

export function applyToolEvent(
  blocks: AssistantBlock[],
  evt: {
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
  },
): AssistantBlock[] {
  const next = blocks.slice();
  if (evt.kind === "system_update") {
    const idx = evt.id ? next.findIndex((b) => b.type === "system_update" && b.id === evt.id) : -1;
    const block: AssistantBlock = {
      type: "system_update",
      id: evt.id,
      reason: evt.reason || "stage_transition",
      text: evt.text || "",
      addedTools: evt.addedTools,
      removedToolNames: evt.removedToolNames,
    };
    if (idx >= 0) next[idx] = block;
    else next.push(block);
    return next;
  }
  if (evt.kind === "use") {
    const idx = next.findIndex((b) => b.type === "tool_use" && b.id === evt.id);
    const block: AssistantBlock = {
      type: "tool_use",
      id: evt.id,
      tool: evt.tool,
      input: evt.input || {},
      status: "pending",
    };
    if (idx >= 0) next[idx] = block;
    else next.push(block);
    return next;
  }
  for (let i = next.length - 1; i >= 0; i--) {
    const b = next[i];
    if (b.type === "tool_use" && b.id === evt.id) {
      next[i] = {
        ...b,
        status: evt.kind === "progress" ? "running" : evt.isError ? "error" : "success",
        output: evt.output,
        is_error: evt.isError,
      };
      return next;
    }
  }
  return next;
}

function parseAskUserQuestions(input: unknown): AskUserQuestion[] {
  if (!input || typeof input !== "object") return [];
  const raw = (input as { questions?: unknown }).questions;
  if (!Array.isArray(raw)) return [];
  const out: AskUserQuestion[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const q = item as { id?: unknown; prompt?: unknown; options?: unknown };
    const prompt = typeof q.prompt === "string" ? q.prompt.trim() : "";
    const opts = Array.isArray(q.options)
      ? q.options
          .filter((o): o is Record<string, unknown> => Boolean(o && typeof o === "object"))
          .map((o) => ({
            id: typeof o.id === "string" ? o.id : undefined,
            label: typeof o.label === "string" ? o.label : "",
            text: typeof o.text === "string" ? o.text : undefined,
          }))
          .filter((o) => o.label)
      : [];
    if (prompt && opts.length) {
      out.push({ id: typeof q.id === "string" ? q.id : undefined, prompt, options: opts });
    }
  }
  return out;
}

// ─── 全局共享 Store（后端资源目录 + 按 sessionId 索引的流式运行态） ───────────────

export type AgentSharedState = {
  ready: boolean;
  settings: AgentSettings | null;
  providers: PublicModelProvider[];
  sessions: AgentSessionSummary[];
  busyBySession: Record<string, boolean>;
  compactingBySession: Record<string, boolean>;
  phaseBySession: Record<string, string>;
  streamingBySession: Record<string, AssistantBlock[]>;
  pendingAskBySession: Record<string, PendingAskUser | null>;
  /** 记录发起/归属该会话的标签页 ID，用于后台标签的 StudioWorkspace RPC 精准路由。 */
  sessionTabMap: Record<string, string>;

  hydrateShared: () => Promise<void>;
  refreshProviders: () => Promise<void>;
  refreshSettings: () => Promise<void>;
  refreshSessions: () => Promise<void>;
  bindSessionTab: (sessionId: string, tabId: string) => void;
  unbindTab: (tabId: string) => void;

  onStreamEvent: (payload: {
    sessionId: string;
    textDelta?: string | null;
    thinkingDelta?: string | null;
  }) => void;
  onToolEvent: (payload: {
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
  }) => void;
  onStatusEvent: (payload: {
    sessionId: string;
    phase: string;
    attempt?: number;
    max?: number;
  }) => void;
};

// 前端二次合帧缓冲：即便高频流式事件涌入，也最多每帧合并提交一次 Zustand 更新，避免阻塞 UI 主线程。
type BufferedDelta = { text: string; thinking: string };
const pendingDeltas = new Map<string, BufferedDelta>();
let deltaFlushHandle: number | null = null;
let sharedHydratePromise: Promise<void> | null = null;

function flushPendingDeltas(set: (fn: (s: AgentSharedState) => Partial<AgentSharedState>) => void) {
  if (deltaFlushHandle !== null) {
    if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(deltaFlushHandle);
    else clearTimeout(deltaFlushHandle);
    deltaFlushHandle = null;
  }
  if (pendingDeltas.size === 0) return;
  const batch = Array.from(pendingDeltas.entries());
  pendingDeltas.clear();
  set((s) => {
    let nextMap: Record<string, AssistantBlock[]> | null = null;
    for (const [sid, d] of batch) {
      if (!d.text && !d.thinking) continue;
      if (!nextMap) nextMap = { ...s.streamingBySession };
      const cur = nextMap[sid] ?? [];
      nextMap[sid] = applyStreamDelta(cur, d.text || null, d.thinking || null);
    }
    return nextMap ? { streamingBySession: nextMap } : {};
  });
}

export const useAgentSharedStore = create<AgentSharedState>((set, get) => ({
  ready: false,
  settings: null,
  providers: [],
  sessions: [],
  busyBySession: {},
  compactingBySession: {},
  phaseBySession: {},
  streamingBySession: {},
  pendingAskBySession: {},
  sessionTabMap: {},

  hydrateShared: async () => {
    if (get().ready) return;
    if (sharedHydratePromise) return sharedHydratePromise;
    sharedHydratePromise = (async () => {
      try {
        const [settings, providers, sessions] = await Promise.all([
          agentApi.getSettings(),
          agentApi.listProviders(),
          agentApi.listSessions(),
        ]);
        set({ settings, providers, sessions, ready: true });
      } catch (e) {
        set({ ready: true });
        console.warn("[agent] hydrateShared failed:", e);
      } finally {
        sharedHydratePromise = null;
      }
    })();
    return sharedHydratePromise;
  },

  refreshProviders: async () => {
    try {
      const providers = await agentApi.listProviders();
      set({ providers });
    } catch (e) {
      console.warn("[agent] refreshProviders failed:", e);
    }
  },

  refreshSettings: async () => {
    try {
      const settings = await agentApi.getSettings();
      set({ settings });
    } catch (e) {
      console.warn("[agent] refreshSettings failed:", e);
    }
  },

  refreshSessions: async () => {
    try {
      const sessions = await agentApi.listSessions();
      set({ sessions });
    } catch (e) {
      console.warn("[agent] refreshSessions failed:", e);
    }
  },

  bindSessionTab: (sessionId, tabId) => {
    if (!sessionId || !tabId) return;
    if (get().sessionTabMap[sessionId] === tabId) return;
    set((s) => ({
      sessionTabMap: { ...s.sessionTabMap, [sessionId]: tabId },
    }));
  },

  unbindTab: (tabId) => {
    const cur = get().sessionTabMap;
    let changed = false;
    const next: Record<string, string> = {};
    for (const [sid, tid] of Object.entries(cur)) {
      if (tid === tabId) changed = true;
      else next[sid] = tid;
    }
    if (changed) set({ sessionTabMap: next });
  },

  onStreamEvent: ({ sessionId, textDelta, thinkingDelta }) => {
    if (!textDelta && !thinkingDelta) return;
    const prev = pendingDeltas.get(sessionId);
    if (prev) {
      if (textDelta) prev.text += textDelta;
      if (thinkingDelta) prev.thinking += thinkingDelta;
    } else {
      pendingDeltas.set(sessionId, {
        text: textDelta || "",
        thinking: thinkingDelta || "",
      });
    }
    if (deltaFlushHandle === null) {
      if (typeof requestAnimationFrame === "function") {
        deltaFlushHandle = requestAnimationFrame(() => flushPendingDeltas(set));
      } else {
        deltaFlushHandle = setTimeout(() => flushPendingDeltas(set), 16) as unknown as number;
      }
    }
  },

  onToolEvent: (payload) => {
    flushPendingDeltas(set);
    const { sessionId, kind, id, tool, input } = payload;
    set((s) => {
      const cur = s.streamingBySession[sessionId] ?? [];
      const nextBlocks = applyToolEvent(cur, payload);
      const nextAsk = { ...s.pendingAskBySession };
      if (tool === "AskUser" && kind === "use") {
        const questions = parseAskUserQuestions(input);
        if (questions.length > 0) {
          nextAsk[sessionId] = { sessionId, promptId: id, questions };
        }
      } else if (tool === "AskUser" && kind === "result") {
        if (nextAsk[sessionId]?.promptId === id) {
          nextAsk[sessionId] = null;
        }
      }
      return {
        streamingBySession: {
          ...s.streamingBySession,
          [sessionId]: nextBlocks,
        },
        pendingAskBySession: nextAsk,
      };
    });
  },

  onStatusEvent: ({ sessionId, phase, attempt, max }) => {
    const label = phase === "retrying" && attempt && max ? `retrying:${attempt}:${max}` : phase;
    set((s) => ({
      phaseBySession: { ...s.phaseBySession, [sessionId]: label },
    }));
    if (phase === "compacted" && !get().busyBySession[sessionId]) {
      const matchingTabs = useAgentStore
        .tabIds()
        .filter((tid) => useAgentStore.forTab(tid).getState().activeId === sessionId);
      if (matchingTabs.length > 0) {
        void agentApi
          .loadSession(sessionId)
          .then((data) => {
            for (const tid of matchingTabs) {
              const store = useAgentStore.forTab(tid);
              if (store.getState().activeId === sessionId) {
                store.setState({ activeSession: data.session, messages: data.messages });
              }
            }
          })
          .catch(() => {});
      }
    }
  },
}));

onTabDispose((id) => {
  removeTabAgentState(id);
  useAgentSharedStore.getState().unbindTab(id);
});

// ─── 按标签页隔离的 Agent 面板 Store ────────────────────────────────────────────

export type AgentTabState = {
  panelOpen: boolean;
  panelWidth: number;
  activeId: string | null;
  activeSession: AgentSession | null;
  messages: AgentMessage[];
  /** 点击子代理卡片下钻查看临时子会话时记录返回栈 */
  parentReturnId: string | null;
  draftText: string;
  draftAttachments: AgentAttachment[];
  snapshots: AgentSnapshotSummary[];
  withdrawConfirm: { messageId: string; preview: WithdrawPreview; busy?: boolean } | null;

  setPanelOpen: (open: boolean) => void;
  togglePanel: () => void;
  setPanelWidth: (width: number) => void;

  hydrate: () => Promise<void>;
  refreshProviders: () => Promise<void>;
  refreshSettings: () => Promise<void>;
  refreshSessions: () => Promise<void>;
  selectSession: (id: string, asChildOf?: string | null) => Promise<void>;
  returnToParent: () => Promise<void>;
  createSession: () => Promise<AgentSession | null>;
  renameSession: (id: string, title: string) => Promise<void>;
  deleteSession: (id: string) => Promise<void>;
  updateModel: (patch: {
    providerId?: string | null;
    model?: string | null;
    agentType?: string | null;
    llmParams?: ModelParamSettings | null;
  }) => Promise<void>;

  setDraftText: (text: string) => void;
  addFileAttachment: (file: File) => Promise<void>;
  addBlobAttachment: (blobHash: string) => Promise<void>;
  removeDraftAttachment: (id: string) => void;

  send: (overridePrompt?: string) => Promise<void>;
  regenerate: (userMessageId: string) => Promise<void>;
  cancel: () => Promise<void>;
  compactSession: () => Promise<void>;
  deleteMessage: (id: string) => Promise<void>;
  editMessage: (id: string, text: string, resend?: boolean) => Promise<void>;
  requestWithdraw: (id: string) => Promise<void>;
  closeWithdrawConfirm: () => void;
  confirmWithdraw: (rollbackWorkbench: boolean) => Promise<void>;
  withdrawMessage: (id: string, rollbackWorkbench?: boolean) => Promise<void>;
  refreshSnapshots: (sessionId?: string | null) => Promise<void>;
  createSnapshot: (label?: string) => Promise<void>;
  restoreSnapshot: (snapshotId: string, restoreWorkbench: boolean) => Promise<void>;
  deleteSnapshot: (snapshotId: string) => Promise<void>;
  answerAskUser: (answer: string, items?: Array<{ prompt: string; answer: string }>) => Promise<void>;
};

async function syncTabsViewingSession(sessionId: string) {
  const targets = useAgentStore
    .tabIds()
    .filter((tid) => useAgentStore.forTab(tid).getState().activeId === sessionId);
  if (targets.length === 0) return;
  try {
    const loaded = await agentApi.loadSession(sessionId);
    for (const tid of targets) {
      const store = useAgentStore.forTab(tid);
      if (store.getState().activeId === sessionId) {
        store.setState({
          activeSession: loaded.session,
          messages: loaded.messages,
        });
      }
    }
  } catch {
    /* ignore */
  }
}

export const useAgentStore = createTabScopedStore<AgentTabState>((tabId) => (set, get) => {
  const initialLayout = loadTabLayout(tabId);

  const persistTab = (override?: Partial<PersistedAgentTab>) => {
    const s = get();
    saveTabLayout(tabId, {
      open: override?.open ?? s.panelOpen,
      width: override?.width ?? s.panelWidth,
      activeId: override && "activeId" in override ? (override.activeId ?? null) : s.activeId,
    });
  };

  return {
    panelOpen: initialLayout.open,
    panelWidth: initialLayout.width,
    activeId: initialLayout.activeId,
    activeSession: null,
    messages: [],
    parentReturnId: null,
    draftText: "",
    draftAttachments: [],
    snapshots: [],
    withdrawConfirm: null,

    setPanelOpen: (open) => {
      set({ panelOpen: open });
      persistTab({ open });
      if (open) void get().hydrate();
    },

    togglePanel: () => {
      const next = !get().panelOpen;
      get().setPanelOpen(next);
    },

    setPanelWidth: (width) => {
      const clamped = clampAgentWidth(width, typeof window !== "undefined" ? window.innerWidth : undefined);
      set({ panelWidth: clamped });
      persistTab({ width: clamped });
      savePreferredWidth(clamped);
    },

    hydrate: async () => {
      await useAgentSharedStore.getState().hydrateShared();
      const sessions = useAgentSharedStore.getState().sessions;
      const cur = get().activeId;
      if (cur) {
        if (sessions.some((s) => s.id === cur)) {
          if (get().activeSession?.id !== cur) {
            await get().selectSession(cur, get().parentReturnId);
          }
        } else {
          set({ activeId: null, activeSession: null, messages: [], parentReturnId: null });
          persistTab({ activeId: null });
        }
      }
    },

    refreshProviders: () => useAgentSharedStore.getState().refreshProviders(),
    refreshSettings: () => useAgentSharedStore.getState().refreshSettings(),
    refreshSessions: () => useAgentSharedStore.getState().refreshSessions(),

    selectSession: async (id, asChildOf = null) => {
      try {
        const loaded = await agentApi.loadSession(id);
        set({
          activeId: loaded.session.id,
          activeSession: loaded.session,
          messages: loaded.messages,
          parentReturnId: asChildOf,
          draftAttachments: [],
          withdrawConfirm: null,
        });
        if (!asChildOf) {
          persistTab({ activeId: loaded.session.id });
        }
        void get().refreshSnapshots(loaded.session.id);
      } catch (e) {
        pushToast(`加载会话失败：${(e as Error).message}`, "error");
      }
    },

    returnToParent: async () => {
      const pid = get().parentReturnId;
      if (!pid) return;
      await get().selectSession(pid, null);
    },

    createSession: async () => {
      try {
        const cur = get().activeSession;
        const session = await agentApi.createSession({
          providerId: cur?.providerId ?? undefined,
          model: cur?.model ?? undefined,
          agentType: cur?.agentType ?? "general-purpose",
        });
        await useAgentSharedStore.getState().refreshSessions();
        set({
          activeId: session.id,
          activeSession: session,
          messages: [],
          parentReturnId: null,
          draftAttachments: [],
          snapshots: [],
          withdrawConfirm: null,
        });
        persistTab({ activeId: session.id });
        useAgentSharedStore.getState().bindSessionTab(session.id, tabId);
        return session;
      } catch (e) {
        pushToast(`新建对话失败：${(e as Error).message}`, "error");
        return null;
      }
    },

    renameSession: async (id, title) => {
      try {
        await agentApi.renameSession(id, title);
        await useAgentSharedStore.getState().refreshSessions();
        for (const tid of useAgentStore.tabIds()) {
          const store = useAgentStore.forTab(tid);
          const st = store.getState();
          if (st.activeId === id && st.activeSession) {
            store.setState({ activeSession: { ...st.activeSession, title } });
          }
        }
      } catch (e) {
        pushToast(`重命名失败：${(e as Error).message}`, "error");
      }
    },

    deleteSession: async (id) => {
      try {
        await agentApi.deleteSession(id);
        await useAgentSharedStore.getState().refreshSessions();
        for (const tid of useAgentStore.tabIds()) {
          const store = useAgentStore.forTab(tid);
          const st = store.getState();
          if (st.activeId === id) {
            store.setState({
              activeId: null,
              activeSession: null,
              messages: [],
              parentReturnId: null,
            });
            saveTabLayout(tid, {
              open: st.panelOpen,
              width: st.panelWidth,
              activeId: null,
            });
          }
        }
      } catch (e) {
        pushToast(`删除会话失败：${(e as Error).message}`, "error");
      }
    },

    updateModel: async (patch) => {
      let sid = get().activeId;
      if (!sid) {
        const created = await get().createSession();
        if (!created) return;
        sid = created.id;
      }
      try {
        const updated = await agentApi.updateSessionModel({ id: sid, ...patch });
        for (const tid of useAgentStore.tabIds()) {
          const store = useAgentStore.forTab(tid);
          if (store.getState().activeId === sid) {
            store.setState({ activeSession: updated });
          }
        }
        await useAgentSharedStore.getState().refreshSessions();
      } catch (e) {
        pushToast(`切换模型失败：${(e as Error).message}`, "error");
      }
    },

    setDraftText: (draftText) => set({ draftText }),

    addFileAttachment: async (file) => {
      let sid = get().activeId;
      if (!sid) {
        const created = await get().createSession();
        if (!created) return;
        sid = created.id;
      }
      try {
        const buf = new Uint8Array(await file.arrayBuffer());
        const att = await agentApi.uploadAttachment(sid, file.type || "image/png", buf);
        set((s) => ({ draftAttachments: [...s.draftAttachments, att] }));
      } catch (e) {
        pushToast(`添加图片附件失败：${(e as Error).message}`, "error");
      }
    },

    addBlobAttachment: async (blobHash) => {
      let sid = get().activeId;
      if (!sid) {
        const created = await get().createSession();
        if (!created) return;
        sid = created.id;
      }
      try {
        const att = await agentApi.attachBlob(sid, blobHash);
        set((s) => ({ draftAttachments: [...s.draftAttachments, att] }));
      } catch (e) {
        pushToast(`附加工作台图片失败：${(e as Error).message}`, "error");
      }
    },

    removeDraftAttachment: (id) => {
      set((s) => ({ draftAttachments: s.draftAttachments.filter((a) => a.id !== id) }));
    },

    send: async (overridePrompt) => {
      const prompt = (overridePrompt ?? get().draftText).trim();
      const atts = get().draftAttachments;
      if (!prompt && atts.length === 0) return;

      let sid = get().activeId;
      if (!sid) {
        const created = await get().createSession();
        if (!created) return;
        sid = created.id;
      }
      if (useAgentSharedStore.getState().busyBySession[sid]) return;

      useAgentSharedStore.getState().bindSessionTab(sid, tabId);

      const attIds = atts.map((a) => a.id);
      const optimisticUser: AgentMessage = {
        id: `temp-${Date.now()}`,
        sessionId: sid,
        role: "user",
        text: prompt,
        params: {},
        attachments: atts,
        createdAt: Date.now(),
      };

      set((s) => ({
        draftText: overridePrompt !== undefined ? s.draftText : "",
        draftAttachments: [],
        messages: s.activeId === sid ? [...s.messages, optimisticUser] : s.messages,
      }));
      useAgentSharedStore.setState((s) => ({
        busyBySession: { ...s.busyBySession, [sid!]: true },
        streamingBySession: { ...s.streamingBySession, [sid!]: [] },
        pendingAskBySession: { ...s.pendingAskBySession, [sid!]: null },
      }));

      try {
        await agentApi.sendMessage(sid, prompt, attIds);
      } catch (e) {
        const msg = (e as Error).message || "请求失败";
        if (!msg.includes("cancelled") && !msg.includes("已中止")) {
          pushToast(`智能体回复失败：${msg}`, "error");
        }
      } finally {
        pendingDeltas.delete(sid!);
        useAgentSharedStore.setState((s) => {
          const nextBusy = { ...s.busyBySession };
          delete nextBusy[sid!];
          const nextStream = { ...s.streamingBySession };
          delete nextStream[sid!];
          const nextAsk = { ...s.pendingAskBySession };
          delete nextAsk[sid!];
          return {
            busyBySession: nextBusy,
            streamingBySession: nextStream,
            pendingAskBySession: nextAsk,
          };
        });
        await useAgentSharedStore.getState().refreshSessions();
        await syncTabsViewingSession(sid!);
      }
    },

    regenerate: async (userMessageId) => {
      const sid = get().activeId;
      if (!sid || useAgentSharedStore.getState().busyBySession[sid]) return;
      useAgentSharedStore.getState().bindSessionTab(sid, tabId);
      pendingDeltas.delete(sid);
      set((s) => {
        const idx = s.messages.findIndex((m) => m.id === userMessageId);
        const nextMessages = idx >= 0 ? s.messages.slice(0, idx + 1) : s.messages;
        return { messages: nextMessages };
      });
      useAgentSharedStore.setState((s) => ({
        busyBySession: { ...s.busyBySession, [sid]: true },
        streamingBySession: { ...s.streamingBySession, [sid]: [] },
        pendingAskBySession: { ...s.pendingAskBySession, [sid]: null },
      }));
      try {
        await agentApi.regenerate(sid, userMessageId);
      } catch (e) {
        const msg = (e as Error).message || "重试失败";
        if (!msg.includes("cancelled")) pushToast(`重新生成失败：${msg}`, "error");
      } finally {
        pendingDeltas.delete(sid);
        useAgentSharedStore.setState((s) => {
          const nextBusy = { ...s.busyBySession };
          delete nextBusy[sid];
          const nextStream = { ...s.streamingBySession };
          delete nextStream[sid];
          return { busyBySession: nextBusy, streamingBySession: nextStream };
        });
        await syncTabsViewingSession(sid);
      }
    },

    cancel: async () => {
      const sid = get().activeId;
      if (!sid) return;
      try {
        await agentApi.cancel(sid);
      } catch {
        /* ignore */
      }
    },

    compactSession: async () => {
      const sid = get().activeId;
      if (!sid) return;
      const shared = useAgentSharedStore.getState();
      if (shared.busyBySession[sid] || shared.compactingBySession[sid]) return;
      useAgentSharedStore.setState((s) => ({
        compactingBySession: { ...s.compactingBySession, [sid]: true },
      }));
      try {
        await agentApi.compactSession(sid);
        await useAgentSharedStore.getState().refreshSessions();
        await syncTabsViewingSession(sid);
        pushToast("已压缩上下文并开启新窗口");
      } catch (e) {
        pushToast(`压缩上下文失败：${(e as Error).message}`, "error");
      } finally {
        useAgentSharedStore.setState((s) => {
          const next = { ...s.compactingBySession };
          delete next[sid];
          return { compactingBySession: next };
        });
      }
    },

    deleteMessage: async (id) => {
      const sid = get().activeId;
      try {
        await agentApi.deleteMessage(id);
        for (const tid of useAgentStore.tabIds()) {
          const store = useAgentStore.forTab(tid);
          if (!sid || store.getState().activeId === sid) {
            store.setState((s) => ({ messages: s.messages.filter((m) => m.id !== id) }));
          }
        }
      } catch (e) {
        pushToast(`删除消息失败：${(e as Error).message}`, "error");
      }
    },

    editMessage: async (id, text, resend = false) => {
      const trimmed = text.trim();
      if (!trimmed) {
        pushToast("消息内容不能为空", "error");
        return;
      }
      const sid = get().activeId;
      try {
        await agentApi.editMessage(id, trimmed);
        for (const tid of useAgentStore.tabIds()) {
          const store = useAgentStore.forTab(tid);
          if (!sid || store.getState().activeId === sid) {
            store.setState((s) => ({
              messages: s.messages.map((m) => (m.id === id ? { ...m, text: trimmed } : m)),
            }));
          }
        }
        if (resend) {
          await get().regenerate(id);
        } else {
          pushToast("已修改消息");
        }
      } catch (e) {
        pushToast(`修改消息失败：${(e as Error).message}`, "error");
      }
    },

    requestWithdraw: async (id) => {
      const sid = get().activeId;
      if (!sid) return;
      try {
        const preview = await agentApi.previewWithdraw(sid, id);
        set({ withdrawConfirm: { messageId: id, preview, busy: false } });
      } catch (e) {
        pushToast(`获取撤回预览失败：${(e as Error).message}`, "error");
      }
    },

    closeWithdrawConfirm: () => {
      set({ withdrawConfirm: null });
    },

    confirmWithdraw: async (rollbackWorkbench) => {
      const cur = get().withdrawConfirm;
      if (!cur || cur.busy) return;
      set({ withdrawConfirm: { ...cur, busy: true } });
      try {
        await get().withdrawMessage(cur.messageId, rollbackWorkbench);
      } finally {
        set({ withdrawConfirm: null });
      }
    },

    withdrawMessage: async (id, rollbackWorkbench = false) => {
      const sid = get().activeId;
      if (!sid) return;
      try {
        pendingDeltas.delete(sid);
        const { captureStudioSnapshot, applyStudioSnapshot } = await import("./agentBridge");
        const studioState = captureStudioSnapshot(tabId);
        const res = await agentApi.withdrawMessage(sid, id, rollbackWorkbench, studioState);
        if (res.studioRestore) {
          applyStudioSnapshot(res.studioRestore, tabId);
        }
        set((s) => {
          const idx = s.messages.findIndex((m) => m.id === id);
          const nextMessages = idx >= 0 ? s.messages.slice(0, idx) : s.messages;
          return {
            messages: nextMessages,
            draftText: res.text,
            draftAttachments: res.attachments,
            withdrawConfirm: null,
          };
        });
        useAgentSharedStore.setState((s) => {
          const nextBusy = { ...s.busyBySession };
          delete nextBusy[sid];
          const nextStream = { ...s.streamingBySession };
          delete nextStream[sid];
          const nextAsk = { ...s.pendingAskBySession };
          delete nextAsk[sid];
          return {
            busyBySession: nextBusy,
            streamingBySession: nextStream,
            pendingAskBySession: nextAsk,
          };
        });
        if (typeof window !== "undefined" && tabId === activeTab()) {
          window.dispatchEvent(new CustomEvent("wb:agent-focus-composer"));
        }
        await Promise.all([
          useAgentSharedStore.getState().refreshSessions(),
          get().refreshSnapshots(sid),
        ]);
        if (res.rolledBackWorkbench) {
          const warnText = res.rollbackWarnings.length
            ? `（${res.rollbackWarnings.length} 项提示）`
            : "";
          pushToast(`已撤回消息、回滚 ${res.rollbackApplied} 项工作台改动并保存快照${warnText}`);
        } else {
          pushToast("已撤回到输入框，并自动保存撤回前快照");
        }
      } catch (e) {
        pushToast(`撤回消息失败：${(e as Error).message}`, "error");
      }
    },

    refreshSnapshots: async (sessionId) => {
      const sid = sessionId ?? get().activeId;
      if (!sid) {
        set({ snapshots: [] });
        return;
      }
      try {
        const snapshots = await agentApi.listSnapshots(sid);
        if (get().activeId === sid) {
          set({ snapshots });
        }
      } catch {
        /* ignore */
      }
    },

    createSnapshot: async (label) => {
      const sid = get().activeId;
      if (!sid) return;
      try {
        const { captureStudioSnapshot } = await import("./agentBridge");
        const studioState = captureStudioSnapshot(tabId);
        await agentApi.createSnapshot(sid, label, studioState);
        await get().refreshSnapshots(sid);
        pushToast("已保存当前会话快照");
      } catch (e) {
        pushToast(`保存快照失败：${(e as Error).message}`, "error");
      }
    },

    restoreSnapshot: async (snapshotId, restoreWorkbench) => {
      const sid = get().activeId;
      if (!sid) return;
      try {
        pendingDeltas.delete(sid);
        const { captureStudioSnapshot, applyStudioSnapshot } = await import("./agentBridge");
        const currentStudioState = captureStudioSnapshot(tabId);
        const res = await agentApi.restoreSnapshot(
          sid,
          snapshotId,
          restoreWorkbench,
          currentStudioState,
        );
        if (res.studioRestore) {
          applyStudioSnapshot(res.studioRestore, tabId);
        }
        set({
          activeSession: res.session.session,
          messages: res.session.messages,
          withdrawConfirm: null,
        });
        await Promise.all([
          useAgentSharedStore.getState().refreshSessions(),
          get().refreshSnapshots(sid),
        ]);
        if (res.restoredWorkbench && res.restoreApplied > 0) {
          pushToast(`已恢复快照及 ${res.restoreApplied} 项工作台改动（已自动备份恢复前状态）`);
        } else {
          pushToast("已恢复对话快照（已自动备份恢复前状态）");
        }
      } catch (e) {
        pushToast(`恢复快照失败：${(e as Error).message}`, "error");
      }
    },

    deleteSnapshot: async (snapshotId) => {
      const sid = get().activeId;
      if (!sid) return;
      try {
        await agentApi.deleteSnapshot(sid, snapshotId);
        set((s) => ({ snapshots: s.snapshots.filter((x) => x.id !== snapshotId) }));
        pushToast("已删除快照");
      } catch (e) {
        pushToast(`删除快照失败：${(e as Error).message}`, "error");
      }
    },

    answerAskUser: async (answer, items = []) => {
      const sid = get().activeId;
      if (!sid) return;
      const pending = useAgentSharedStore.getState().pendingAskBySession[sid];
      if (!pending) return;
      try {
        await agentApi.answerAskUser({
          sessionId: sid,
          promptId: pending.promptId,
          answer,
          items,
        });
        useAgentSharedStore.setState((s) => ({
          pendingAskBySession: { ...s.pendingAskBySession, [sid]: null },
        }));
      } catch (e) {
        pushToast(`提交回答失败：${(e as Error).message}`, "error");
      }
    },
  };
});
