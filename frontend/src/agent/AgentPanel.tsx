import { useCallback, useEffect, useLayoutEffect, useRef, useState, type DragEvent } from "react";
import { ArrowLeft, BarChart3, ChevronDown, History, PanelRightClose, Plus, RotateCcw, Settings, Trash2 } from "lucide-react";
import { clearStudioShotDrag, fileFromShotRef, hasStudioShotPayload, readStudioShotDrag } from "@/data";
import { useAgentSharedStore, useAgentStore } from "@/state/agentStore";
import { useSession } from "@/state/session";
import { useUiStore } from "@/state/uiStore";
import { AgentAskUserBar } from "./AgentAskUserBar";
import { AgentComposer } from "./AgentComposer";
import { AgentStatsView } from "./AgentStatsView";
import { ActiveStreamMessage, MessageItem } from "./components/MessageItem";
import { WithdrawConfirmModal } from "./components/WithdrawConfirmModal";

const QUICK_PROMPTS = [
  "先查看当前生图室表单和画师串篮子，帮我优化主体提示词并设计双角色提示卡填入生图室。",
  "帮我在本地图库里找找收藏夹，分析画师风格并推荐一组搭配画师串加入篮子。",
  "用 Danbooru 帮我核对「水墨风白发古风少女」相关的常用精准英文标签。",
];

export function AgentPanel() {
  const open = useAgentStore((s) => s.panelOpen);
  const width = useAgentStore((s) => s.panelWidth);
  const providers = useAgentSharedStore((s) => s.providers);
  const sessions = useAgentSharedStore((s) => s.sessions);
  const activeId = useAgentStore((s) => s.activeId);
  const activeSession = useAgentStore((s) => s.activeSession);
  const messages = useAgentStore((s) => s.messages);
  const snapshots = useAgentStore((s) => s.snapshots);
  const parentReturnId = useAgentStore((s) => s.parentReturnId);
  const busy = useAgentSharedStore((s) => (activeId ? Boolean(s.busyBySession[activeId]) : false));
  const pendingAsk = useAgentSharedStore((s) =>
    activeId ? s.pendingAskBySession[activeId] ?? null : null,
  );

  const hydrate = useAgentStore((s) => s.hydrate);
  const setPanelOpen = useAgentStore((s) => s.setPanelOpen);
  const createSession = useAgentStore((s) => s.createSession);
  const selectSession = useAgentStore((s) => s.selectSession);
  const deleteSession = useAgentStore((s) => s.deleteSession);
  const returnToParent = useAgentStore((s) => s.returnToParent);
  const send = useAgentStore((s) => s.send);
  const addBlobAttachment = useAgentStore((s) => s.addBlobAttachment);
  const addFileAttachment = useAgentStore((s) => s.addFileAttachment);
  const createSnapshot = useAgentStore((s) => s.createSnapshot);
  const restoreSnapshot = useAgentStore((s) => s.restoreSnapshot);
  const deleteSnapshot = useAgentStore((s) => s.deleteSnapshot);
  const refreshSnapshots = useAgentStore((s) => s.refreshSnapshots);
  const setView = useSession((s) => s.setView);

  const [sessOpen, setSessOpen] = useState(false);
  const [snapOpen, setSnapOpen] = useState(false);
  const [statsOpen, setStatsOpen] = useState(false);
  const popRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const stickBottomRef = useRef(true);
  const scrollRafRef = useRef<number | null>(null);

  const scheduleStickBottom = useCallback(() => {
    if (!stickBottomRef.current || scrollRafRef.current !== null) return;
    scrollRafRef.current = requestAnimationFrame(() => {
      scrollRafRef.current = null;
      const el = scrollRef.current;
      if (el && stickBottomRef.current) {
        el.scrollTop = el.scrollHeight;
      }
    });
  }, []);

  useEffect(() => {
    return () => {
      if (scrollRafRef.current !== null) cancelAnimationFrame(scrollRafRef.current);
    };
  }, []);

  useLayoutEffect(() => {
    const app = document.getElementById("app");
    if (app) app.style.setProperty("--wb-agent-w", `${width}px`);
  }, [width]);

  useEffect(() => {
    if (!open) return;
    void hydrate();
  }, [open, hydrate]);

  useEffect(() => {
    if (!sessOpen && !snapOpen) return;
    const onDoc = (e: MouseEvent) => {
      if (popRef.current && !popRef.current.contains(e.target as Node)) {
        setSessOpen(false);
        setSnapOpen(false);
      }
    };
    window.addEventListener("mousedown", onDoc);
    return () => window.removeEventListener("mousedown", onDoc);
  }, [sessOpen, snapOpen]);

  // 切换会话或新消息落袋时贴底（使用 rAF 避免同步触发布局重排）
  useEffect(() => {
    scheduleStickBottom();
  }, [messages.length, busy, activeId, scheduleStickBottom]);

  if (!open) return null;

  const hasConfiguredProvider = providers.some((p) => p.enabled && p.hasApiKey && p.models.length > 0);
  const title = activeSession?.title || "新对话";

  const canAcceptPanelDrop = (dt: DataTransfer | null) => {
    if (!dt || parentReturnId) return false;
    const types = [...dt.types];
    return (
      hasStudioShotPayload(dt) ||
      types.includes("Files") ||
      types.includes("text/uri-list") ||
      types.includes("text/html")
    );
  };

  const onPanelDragOver = (e: DragEvent<HTMLElement>) => {
    if (!canAcceptPanelDrop(e.dataTransfer)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    useUiStore.getState().hideOverlay();
  };

  const onPanelDrop = async (e: DragEvent<HTMLElement>) => {
    if (!canAcceptPanelDrop(e.dataTransfer)) return;
    e.preventDefault();
    e.stopPropagation();
    useUiStore.getState().hideOverlay();
    const shot = readStudioShotDrag(e.dataTransfer);
    clearStudioShotDrag();
    if (shot) {
      const m = String(shot.url || "").match(/\/blobs\/([a-f0-9]{64})/i);
      const hash = shot.blobHash || (m ? m[1].toLowerCase() : "");
      if (hash) {
        void addBlobAttachment(hash);
      } else if (shot.url) {
        const file = await fileFromShotRef(shot);
        if (file) void addFileAttachment(file);
      }
      window.dispatchEvent(new CustomEvent("wb:agent-focus-composer"));
      return;
    }
    for (const mime of ["text/uri-list", "text/html", "text/plain"]) {
      const m = String(e.dataTransfer.getData(mime) || "").match(/\/blobs\/([a-f0-9]{64})/i);
      if (m) {
        void addBlobAttachment(m[1].toLowerCase());
        window.dispatchEvent(new CustomEvent("wb:agent-focus-composer"));
        return;
      }
    }
    const files = Array.from(e.dataTransfer.files || []).filter((f) => f.type.startsWith("image/"));
    for (const f of files) void addFileAttachment(f);
    if (files.length) window.dispatchEvent(new CustomEvent("wb:agent-focus-composer"));
  };

  return (
    <aside
      className="ag-panel"
      aria-label="当前标签页智能体面板"
      onDragOver={onPanelDragOver}
      onDrop={(e) => void onPanelDrop(e)}
    >
      <header className="ag-head" ref={popRef}>
        <span className="pane-no" aria-hidden="true">
          靈
        </span>
        <div className="ag-head-title">
          <button
            type="button"
            className="ag-sess-trigger"
            title="切换或管理对话"
            onClick={() => setSessOpen((v) => !v)}
          >
            <span>{title}</span>
            <ChevronDown />
          </button>
        </div>
        <div className="ag-head-ops">
          <button
            type="button"
            className="icon-btn"
            title="新建对话"
            onClick={() => {
              setSessOpen(false);
              setSnapOpen(false);
              setStatsOpen(false);
              void createSession();
            }}
          >
            <Plus />
          </button>
          <button
            type="button"
            className={`icon-btn ag-snap-btn${snapOpen ? " active" : ""}`}
            title="会话快照与恢复"
            disabled={!activeId}
            onClick={() => {
              setSessOpen(false);
              setStatsOpen(false);
              const next = !snapOpen;
              setSnapOpen(next);
              if (next && activeId) void refreshSnapshots(activeId);
            }}
          >
            <History />
            {snapshots.length > 0 ? <span className="ag-snap-badge">{snapshots.length}</span> : null}
          </button>
          <button
            type="button"
            className={`icon-btn${statsOpen ? " active" : ""}`}
            title={statsOpen ? "返回对话" : "Token 消耗统计"}
            onClick={() => {
              setSessOpen(false);
              setSnapOpen(false);
              setStatsOpen((v) => !v);
            }}
          >
            <BarChart3 />
          </button>
          <button
            type="button"
            className="icon-btn"
            title="打开智能体与模型设置"
            onClick={() => setView("settings")}
          >
            <Settings />
          </button>
          <button
            type="button"
            className="icon-btn"
            title="收起智能体面板 (Ctrl+J)"
            onClick={() => setPanelOpen(false)}
          >
            <PanelRightClose />
          </button>
        </div>

        {sessOpen ? (
          <div className="ag-sess-pop">
            <div className="ag-sess-list">
              {sessions.length === 0 ? (
                <div style={{ padding: "12px 8px", color: "var(--ink-4)", fontSize: 12, textAlign: "center" }}>
                  暂无历史对话
                </div>
              ) : (
                sessions.map((s) => (
                  <div
                    key={s.id}
                    className={`ag-sess-item${s.id === activeId ? " active" : ""}`}
                    onClick={() => {
                      setSessOpen(false);
                      setStatsOpen(false);
                      void selectSession(s.id, null);
                    }}
                  >
                    <span className="ag-sess-item-title">{s.title}</span>
                    <span className="ag-sess-item-meta">{s.messageCount}</span>
                    <button
                      type="button"
                      className="ag-sess-item-del"
                      title="删除会话"
                      onClick={(e) => {
                        e.stopPropagation();
                        void deleteSession(s.id);
                      }}
                    >
                      <Trash2 />
                    </button>
                  </div>
                ))
              )}
            </div>
          </div>
        ) : null}
        {snapOpen ? (
          <div className="ag-sess-pop ag-snap-pop">
            <div className="ag-snap-pop-head">
              <span>会话快照（{snapshots.length}）</span>
              <button
                type="button"
                className="mini"
                disabled={!activeId || busy}
                onClick={() => void createSnapshot()}
              >
                <Plus /> 保存当前快照
              </button>
            </div>
            <div className="ag-sess-list">
              {snapshots.length === 0 ? (
                <div style={{ padding: "14px 8px", color: "var(--ink-4)", fontSize: 12, textAlign: "center" }}>
                  暂无快照（撤回消息时会自动创建，也可手动保存）
                </div>
              ) : (
                snapshots.map((sn) => {
                  const tagText =
                    sn.triggerKind === "manual"
                      ? "手动"
                      : sn.triggerKind === "auto_before_restore"
                        ? "恢复前"
                        : "撤回前";
                  const timeStr = new Date(sn.createdAt).toLocaleString("zh-CN", {
                    month: "2-digit",
                    day: "2-digit",
                    hour: "2-digit",
                    minute: "2-digit",
                  });
                  return (
                    <div key={sn.id} className="ag-snap-item">
                      <div className="ag-snap-item-top">
                        <span className={`ag-snap-tag kind-${sn.triggerKind}`}>{tagText}</span>
                        <span className="ag-snap-label" title={sn.label}>
                          {sn.label}
                        </span>
                        <button
                          type="button"
                          className="ag-sess-item-del"
                          title="删除快照"
                          onClick={() => void deleteSnapshot(sn.id)}
                        >
                          <Trash2 />
                        </button>
                      </div>
                      <div className="ag-snap-item-meta">
                        <span>{sn.messageCount} 条消息</span>
                        {sn.workbenchChangeCount > 0 ? (
                          <span>· {sn.workbenchChangeCount} 项工作台记录</span>
                        ) : null}
                        <span>· {timeStr}</span>
                      </div>
                      <div className="ag-snap-item-ops">
                        <button
                          type="button"
                          className="mini"
                          disabled={busy}
                          onClick={() => {
                            setSnapOpen(false);
                            void restoreSnapshot(sn.id, false);
                          }}
                        >
                          <RotateCcw /> 仅恢复对话
                        </button>
                        {sn.rolledBackWorkbench || sn.workbenchChangeCount > 0 ? (
                          <button
                            type="button"
                            className="mini primary"
                            disabled={busy}
                            onClick={() => {
                              setSnapOpen(false);
                              void restoreSnapshot(sn.id, true);
                            }}
                          >
                            <RotateCcw /> 恢复对话+工作台
                          </button>
                        ) : null}
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          </div>
        ) : null}
      </header>

      {statsOpen ? (
        <AgentStatsView
          activeSessionId={activeId}
          onBack={() => setStatsOpen(false)}
          onOpenSession={(sid) => {
            setStatsOpen(false);
            void selectSession(sid, null);
          }}
        />
      ) : (
        <>
          {parentReturnId ? (
            <div className="ag-sub-banner">
              <button type="button" className="mini" onClick={() => void returnToParent()}>
                <ArrowLeft style={{ width: 12, height: 12, verticalAlign: "middle", marginRight: 4 }} />
                返回主会话
              </button>
              <span>正在查看子代理执行记录</span>
            </div>
          ) : null}

          <div
            className="ag-body"
            ref={scrollRef}
            onScroll={(e) => {
              const el = e.currentTarget;
              stickBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 100;
            }}
          >
            {messages.length === 0 && !busy ? (
              <div className="ag-empty">
                <div className="ag-empty-seal">靈</div>
                <h3>灵枢创作助手</h3>
                {hasConfiguredProvider ? (
                  <>
                    <p>
                      可直接读写生图室提示词与角色卡、管理画师串篮子、检索本地图库与 Danbooru 标签，或通过多账号队列出图。
                    </p>
                    <div className="ag-prompts">
                      {QUICK_PROMPTS.map((q) => (
                        <button
                          key={q}
                          type="button"
                          className="ag-prompt-chip"
                          onClick={() => void send(q)}
                        >
                          {q}
                        </button>
                      ))}
                    </div>
                  </>
                ) : (
                  <>
                    <p>尚未配置可用的大语言模型供应商。请先前往设置页填写 API Key 并启用至少一个模型。</p>
                    <button
                      type="button"
                      className="btn btn-primary"
                      onClick={() => setView("settings")}
                    >
                      前往配置模型服务
                    </button>
                  </>
                )}
              </div>
            ) : (
              <>
                {messages.map((m) => (
                  <MessageItem key={m.id} msg={m} />
                ))}
                {busy && activeId ? (
                  <ActiveStreamMessage sessionId={activeId} onTick={scheduleStickBottom} />
                ) : null}
              </>
            )}
          </div>

          {pendingAsk ? <AgentAskUserBar pending={pendingAsk} /> : null}

          {!parentReturnId ? <AgentComposer /> : null}
        </>
      )}
      <WithdrawConfirmModal />
    </aside>
  );
}
