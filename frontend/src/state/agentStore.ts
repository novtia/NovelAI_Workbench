import { create } from "zustand";
import {
  agentApi,
  type AgentAttachment,
  type AgentMessage,
  type AgentSession,
  type AgentSessionSummary,
  type AgentSettings,
  type AssistantBlock,
  type AskUserQuestion,
  type ModelParamSettings,
  type PendingAskUser,
  type PublicModelProvider,
} from "@/api/agent";
import { pushToast } from "./toast";

export const AGENT_LAYOUT_KEY = "wb.agent.layout";
export const AGENT_PANEL_MIN = 320;
export const AGENT_PANEL_MAX = 680;
export const AGENT_PANEL_DEFAULT = 400;

export function clampAgentWidth(width: number, viewportWidth?: number): number {
  const maxByViewport = viewportWidth ? Math.max(AGENT_PANEL_MIN, viewportWidth - 520) : AGENT_PANEL_MAX;
  const hi = Math.min(AGENT_PANEL_MAX, maxByViewport);
  return Math.round(Math.max(AGENT_PANEL_MIN, Math.min(hi, width)));
}

function loadLayout(): { open: boolean; width: number } {
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(AGENT_LAYOUT_KEY);
    if (!raw) return { open: false, width: AGENT_PANEL_DEFAULT };
    const parsed = JSON.parse(raw) as { open?: unknown; width?: unknown };
    return {
      open: Boolean(parsed.open),
      width: typeof parsed.width === "number" && Number.isFinite(parsed.width) ? clampAgentWidth(parsed.width) : AGENT_PANEL_DEFAULT,
    };
  } catch {
    return { open: false, width: AGENT_PANEL_DEFAULT };
  }
}

function saveLayout(open: boolean, width: number) {
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(AGENT_LAYOUT_KEY, JSON.stringify({ open, width }));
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
      if (next[i].type === "tool_use") {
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
    kind: "use" | "result" | "progress";
    id: string;
    tool: string;
    input?: Record<string, unknown>;
    output?: unknown;
    isError?: boolean;
  },
): AssistantBlock[] {
  const next = blocks.slice();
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

type AgentState = {
  panelOpen: boolean;
  panelWidth: number;
  ready: boolean;
  settings: AgentSettings | null;
  providers: PublicModelProvider[];
  sessions: AgentSessionSummary[];
  activeId: string | null;
  activeSession: AgentSession | null;
  messages: AgentMessage[];
  /** 点击子代理卡片下钻查看临时子会话时记录返回栈 */
  parentReturnId: string | null;
  busyBySession: Record<string, boolean>;
  phaseBySession: Record<string, string>;
  streamingBySession: Record<string, AssistantBlock[]>;
  pendingAskBySession: Record<string, PendingAskUser | null>;
  draftText: string;
  draftAttachments: AgentAttachment[];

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
  deleteMessage: (id: string) => Promise<void>;
  editMessage: (id: string, text: string, resend?: boolean) => Promise<void>;
  withdrawMessage: (id: string) => Promise<void>;
  answerAskUser: (answer: string, items?: Array<{ prompt: string; answer: string }>) => Promise<void>;

  onStreamEvent: (payload: {
    sessionId: string;
    textDelta?: string | null;
    thinkingDelta?: string | null;
  }) => void;
  onToolEvent: (payload: {
    sessionId: string;
    kind: "use" | "result" | "progress";
    id: string;
    tool: string;
    input?: Record<string, unknown>;
    output?: unknown;
    isError?: boolean;
  }) => void;
  onStatusEvent: (payload: {
    sessionId: string;
    phase: string;
    attempt?: number;
    max?: number;
  }) => void;
};

const initialLayout = loadLayout();

// 前端二次合帧缓冲：即便高频流式事件涌入，也最多每帧合并提交一次 Zustand 更新，避免阻塞 UI 主线程。
type BufferedDelta = { text: string; thinking: string };
const pendingDeltas = new Map<string, BufferedDelta>();
let deltaFlushHandle: number | null = null;

function flushPendingDeltas(set: (fn: (s: AgentState) => Partial<AgentState>) => void) {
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

export const useAgentStore = create<AgentState>((set, get) => ({
  panelOpen: initialLayout.open,
  panelWidth: initialLayout.width,
  ready: false,
  settings: null,
  providers: [],
  sessions: [],
  activeId: null,
  activeSession: null,
  messages: [],
  parentReturnId: null,
  busyBySession: {},
  phaseBySession: {},
  streamingBySession: {},
  pendingAskBySession: {},
  draftText: "",
  draftAttachments: [],

  setPanelOpen: (open) => {
    set({ panelOpen: open });
    saveLayout(open, get().panelWidth);
    if (open && !get().ready) void get().hydrate();
  },

  togglePanel: () => {
    const next = !get().panelOpen;
    get().setPanelOpen(next);
  },

  setPanelWidth: (width) => {
    const clamped = clampAgentWidth(width, typeof window !== "undefined" ? window.innerWidth : undefined);
    set({ panelWidth: clamped });
    saveLayout(get().panelOpen, clamped);
  },

  hydrate: async () => {
    try {
      const [settings, providers, sessions] = await Promise.all([
        agentApi.getSettings(),
        agentApi.listProviders(),
        agentApi.listSessions(),
      ]);
      set({ settings, providers, sessions, ready: true });
      const cur = get().activeId;
      if (cur && sessions.some((s) => s.id === cur)) {
        await get().selectSession(cur);
      } else if (sessions.length > 0) {
        await get().selectSession(sessions[0].id);
      }
    } catch (e) {
      set({ ready: true });
      console.warn("[agent] hydrate failed:", e);
    }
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

  selectSession: async (id, asChildOf = null) => {
    try {
      const loaded = await agentApi.loadSession(id);
      set({
        activeId: loaded.session.id,
        activeSession: loaded.session,
        messages: loaded.messages,
        parentReturnId: asChildOf,
        draftAttachments: [],
      });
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
      await get().refreshSessions();
      set({
        activeId: session.id,
        activeSession: session,
        messages: [],
        parentReturnId: null,
        draftAttachments: [],
      });
      return session;
    } catch (e) {
      pushToast(`新建对话失败：${(e as Error).message}`, "error");
      return null;
    }
  },

  renameSession: async (id, title) => {
    try {
      await agentApi.renameSession(id, title);
      await get().refreshSessions();
      if (get().activeId === id && get().activeSession) {
        set({ activeSession: { ...get().activeSession!, title } });
      }
    } catch (e) {
      pushToast(`重命名失败：${(e as Error).message}`, "error");
    }
  },

  deleteSession: async (id) => {
    try {
      await agentApi.deleteSession(id);
      await get().refreshSessions();
      if (get().activeId === id) {
        const next = get().sessions[0];
        if (next) {
          await get().selectSession(next.id);
        } else {
          set({ activeId: null, activeSession: null, messages: [] });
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
      set({ activeSession: updated });
      await get().refreshSessions();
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
    if (get().busyBySession[sid]) return;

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
      set((s) => {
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
      await get().refreshSessions();
      if (get().activeId === sid) {
        await get().selectSession(sid, get().parentReturnId);
      }
    }
  },

  regenerate: async (userMessageId) => {
    const sid = get().activeId;
    if (!sid || get().busyBySession[sid]) return;
    pendingDeltas.delete(sid);
    set((s) => {
      const idx = s.messages.findIndex((m) => m.id === userMessageId);
      const nextMessages = idx >= 0 ? s.messages.slice(0, idx + 1) : s.messages;
      return {
        messages: nextMessages,
        busyBySession: { ...s.busyBySession, [sid]: true },
        streamingBySession: { ...s.streamingBySession, [sid]: [] },
        pendingAskBySession: { ...s.pendingAskBySession, [sid]: null },
      };
    });
    try {
      await agentApi.regenerate(sid, userMessageId);
    } catch (e) {
      const msg = (e as Error).message || "重试失败";
      if (!msg.includes("cancelled")) pushToast(`重新生成失败：${msg}`, "error");
    } finally {
      pendingDeltas.delete(sid!);
      set((s) => {
        const nextBusy = { ...s.busyBySession };
        delete nextBusy[sid];
        const nextStream = { ...s.streamingBySession };
        delete nextStream[sid];
        return { busyBySession: nextBusy, streamingBySession: nextStream };
      });
      if (get().activeId === sid) await get().selectSession(sid, get().parentReturnId);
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

  deleteMessage: async (id) => {
    try {
      await agentApi.deleteMessage(id);
      set((s) => ({ messages: s.messages.filter((m) => m.id !== id) }));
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
    try {
      await agentApi.editMessage(id, trimmed);
      set((s) => ({
        messages: s.messages.map((m) => (m.id === id ? { ...m, text: trimmed } : m)),
      }));
      if (resend) {
        await get().regenerate(id);
      } else {
        pushToast("已修改消息");
      }
    } catch (e) {
      pushToast(`修改消息失败：${(e as Error).message}`, "error");
    }
  },

  withdrawMessage: async (id) => {
    const sid = get().activeId;
    if (!sid) return;
    try {
      pendingDeltas.delete(sid);
      const { text, attachments } = await agentApi.withdrawMessage(sid, id);
      set((s) => {
        const idx = s.messages.findIndex((m) => m.id === id);
        const nextMessages = idx >= 0 ? s.messages.slice(0, idx) : s.messages;
        const nextBusy = { ...s.busyBySession };
        delete nextBusy[sid];
        const nextStream = { ...s.streamingBySession };
        delete nextStream[sid];
        const nextAsk = { ...s.pendingAskBySession };
        delete nextAsk[sid];
        return {
          messages: nextMessages,
          draftText: text,
          draftAttachments: attachments,
          busyBySession: nextBusy,
          streamingBySession: nextStream,
          pendingAskBySession: nextAsk,
        };
      });
      if (typeof window !== "undefined") {
        window.dispatchEvent(new CustomEvent("wb:agent-focus-composer"));
      }
      await get().refreshSessions();
      pushToast("已撤回到输入框，可修改后重新发送");
    } catch (e) {
      pushToast(`撤回消息失败：${(e as Error).message}`, "error");
    }
  },

  answerAskUser: async (answer, items = []) => {
    const sid = get().activeId;
    if (!sid) return;
    const pending = get().pendingAskBySession[sid];
    if (!pending) return;
    try {
      await agentApi.answerAskUser({
        sessionId: sid,
        promptId: pending.promptId,
        answer,
        items,
      });
      set((s) => ({
        pendingAskBySession: { ...s.pendingAskBySession, [sid]: null },
      }));
    } catch (e) {
      pushToast(`提交回答失败：${(e as Error).message}`, "error");
    }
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
    if (phase === "compacted") {
      const st = get();
      if (st.activeId === sessionId && !st.busyBySession[sessionId]) {
        void agentApi
          .loadSession(sessionId)
          .then((data) => {
            if (get().activeId === sessionId) {
              set({ activeSession: data.session, messages: data.messages });
            }
          })
          .catch(() => {});
      }
    }
  },
}));
