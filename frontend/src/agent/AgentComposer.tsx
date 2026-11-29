import { useEffect, useLayoutEffect, useRef, useState, type ClipboardEvent, type DragEvent } from "react";
import { Brain, ImagePlus, Send, Square } from "lucide-react";
import { clearStudioShotDrag, fileFromShotRef, hasStudioShotPayload, readStudioShotDrag } from "@/data";
import { useAgentStore } from "@/state/agentStore";
import { useUiStore } from "@/state/uiStore";
import { getThinkingControlSpec, resolveEffortForSpec } from "./thinkingCapabilities";

const AGENT_MODES = [
  { id: "general-purpose", label: "Agent" },
  { id: "chat", label: "对话" },
  { id: "Plan", label: "规划" },
];

export function AgentComposer() {
  const providers = useAgentStore((s) => s.providers);
  const settings = useAgentStore((s) => s.settings);
  const activeSession = useAgentStore((s) => s.activeSession);
  const activeId = useAgentStore((s) => s.activeId);
  const busy = useAgentStore((s) => (s.activeId ? Boolean(s.busyBySession[s.activeId]) : false));
  const draftText = useAgentStore((s) => s.draftText);
  const draftAttachments = useAgentStore((s) => s.draftAttachments);
  const setDraftText = useAgentStore((s) => s.setDraftText);
  const addFileAttachment = useAgentStore((s) => s.addFileAttachment);
  const addBlobAttachment = useAgentStore((s) => s.addBlobAttachment);
  const removeDraftAttachment = useAgentStore((s) => s.removeDraftAttachment);
  const updateModel = useAgentStore((s) => s.updateModel);
  const send = useAgentStore((s) => s.send);
  const cancel = useAgentStore((s) => s.cancel);

  const [dragOver, setDragOver] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    const onFocusReq = () => {
      requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        const end = el.value.length;
        el.setSelectionRange(end, end);
      });
    };
    window.addEventListener("wb:agent-focus-composer", onFocusReq);
    return () => window.removeEventListener("wb:agent-focus-composer", onFocusReq);
  }, []);

  // 自适应高度：随输入内容（含粘贴、清空、撤回）平滑伸缩，无固定高度
  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [draftText]);

  const configuredProviders = providers.filter((p) => p.enabled && p.hasApiKey && p.models.length > 0);
  const currentProviderId =
    activeSession?.providerId || settings?.defaultProviderId || configuredProviders[0]?.id || "";
  const currentProvider = configuredProviders.find((p) => p.id === currentProviderId);
  const currentModel =
    activeSession?.model ||
    settings?.defaultModel ||
    currentProvider?.models[0]?.id ||
    "";
  const currentValue = currentProviderId && currentModel ? `${currentProviderId}::${currentModel}` : "";
  const agentType = activeSession?.agentType || "general-purpose";

  const thinkingSpec = getThinkingControlSpec(currentProvider, currentModel);
  const thinkingOn = Boolean(activeSession?.llmParams?.thinkingEnabled);
  const currentEffort = resolveEffortForSpec(thinkingSpec, activeSession?.llmParams?.thinkingEffort);

  const onModelChange = (val: string) => {
    const [pid, ...rest] = val.split("::");
    const mid = rest.join("::");
    if (!pid || !mid) return;
    const nextProv = configuredProviders.find((p) => p.id === pid);
    const nextSpec = getThinkingControlSpec(nextProv, mid);
    const cur = activeSession?.llmParams ?? {};
    const nextEffort = resolveEffortForSpec(nextSpec, cur.thinkingEffort);
    const effortChanged = (cur.thinkingEffort || "default") !== nextEffort;
    void updateModel({
      providerId: pid,
      model: mid,
      ...(effortChanged ? { llmParams: { ...cur, thinkingEffort: nextEffort } } : {}),
    });
  };

  const toggleThinking = () => {
    const cur = activeSession?.llmParams ?? {};
    const nextOn = !thinkingOn;
    const nextEffort =
      thinkingSpec.mode === "effort"
        ? resolveEffortForSpec(thinkingSpec, cur.thinkingEffort)
        : cur.thinkingEffort || "default";
    void updateModel({
      llmParams: {
        ...cur,
        thinkingEnabled: nextOn,
        thinkingEffort: nextEffort,
      },
    });
  };

  const onEffortChange = (nextEffort: string) => {
    const cur = activeSession?.llmParams ?? {};
    void updateModel({
      llmParams: {
        ...cur,
        thinkingEnabled: true,
        thinkingEffort: nextEffort,
      },
    });
  };

  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const items = Array.from(e.clipboardData?.items || []);
    for (const item of items) {
      if (item.type.startsWith("image/")) {
        const f = item.getAsFile();
        if (f) void addFileAttachment(f);
      }
    }
  };

  const extractBlobHash = (raw: string | null | undefined): string | null => {
    const text = String(raw || "");
    const m = text.match(/\/blobs\/([a-f0-9]{64})/i);
    return m ? m[1].toLowerCase() : null;
  };

  const extractBlobHashFromDataTransfer = (dt: DataTransfer): string | null => {
    for (const mime of ["text/uri-list", "text/html", "text/plain"]) {
      const hit = extractBlobHash(dt.getData(mime));
      if (hit) return hit;
    }
    return null;
  };

  const canAcceptDrop = (dt: DataTransfer | null) => {
    if (!dt) return false;
    const types = [...dt.types];
    return (
      hasStudioShotPayload(dt) ||
      types.includes("Files") ||
      types.includes("text/uri-list") ||
      types.includes("text/html")
    );
  };

  const onDragEnter = (e: DragEvent<HTMLDivElement>) => {
    if (!canAcceptDrop(e.dataTransfer)) return;
    e.preventDefault();
    e.stopPropagation();
    useUiStore.getState().hideOverlay();
    setDragOver(true);
  };

  const onDragOver = (e: DragEvent<HTMLDivElement>) => {
    if (!canAcceptDrop(e.dataTransfer)) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = "copy";
    if (!dragOver) setDragOver(true);
  };

  const onDragLeave = (e: DragEvent<HTMLDivElement>) => {
    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
      setDragOver(false);
    }
  };

  const onDrop = async (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    setDragOver(false);
    useUiStore.getState().hideOverlay();
    const shot = readStudioShotDrag(e.dataTransfer);
    clearStudioShotDrag();
    if (shot) {
      const hash = shot.blobHash || extractBlobHash(shot.url);
      if (hash) {
        void addBlobAttachment(hash);
      } else if (shot.url) {
        const file = await fileFromShotRef(shot);
        if (file) void addFileAttachment(file);
      }
      textareaRef.current?.focus();
      return;
    }
    const blobFromDrag = extractBlobHashFromDataTransfer(e.dataTransfer);
    if (blobFromDrag) {
      void addBlobAttachment(blobFromDrag);
      textareaRef.current?.focus();
      return;
    }
    const files = Array.from(e.dataTransfer.files || []).filter((f) => f.type.startsWith("image/"));
    for (const f of files) void addFileAttachment(f);
    if (files.length) textareaRef.current?.focus();
  };

  return (
    <div
      className={`ag-composer${dragOver ? " drag-over" : ""}`}
      onDragEnter={onDragEnter}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={(e) => void onDrop(e)}
    >
      <input
        ref={fileRef}
        type="file"
        hidden
        multiple
        accept="image/png,image/jpeg,image/webp,image/gif"
        onChange={(e) => {
          for (const f of Array.from(e.target.files || [])) void addFileAttachment(f);
          e.target.value = "";
        }}
      />

      {draftAttachments.length > 0 ? (
        <div className="ag-att-row">
          {draftAttachments.map((att) => (
            <div key={att.id} className="ag-att-thumb">
              <img src={att.url} alt="" />
              <button
                type="button"
                className="ag-att-rm"
                title="移除附件"
                onClick={() => removeDraftAttachment(att.id)}
              >
                ×
              </button>
            </div>
          ))}
        </div>
      ) : null}

      <div className="ag-input-box">
        <textarea
          ref={textareaRef}
          rows={1}
          className="ag-textarea"
          placeholder={
            activeId && busy
              ? "智能体正在执行中…"
              : "输入创作想法、改词指令或拖入参考图… (Enter 发送，Shift+Enter 换行)"
          }
          value={draftText}
          onChange={(e) => setDraftText(e.target.value)}
          onPaste={onPaste}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              if (!busy) void send();
            }
          }}
        />

        <div className="ag-composer-bar">
          <select
            className="ag-select ag-model-select"
            value={currentValue}
            onChange={(e) => onModelChange(e.target.value)}
            title="选择对话模型"
          >
            {configuredProviders.length === 0 ? (
              <option value="">请先在设置配置模型</option>
            ) : (
              configuredProviders.map((p) => (
                <optgroup key={p.id} label={p.name}>
                  {p.models.map((m) => (
                    <option key={`${p.id}::${m.id}`} value={`${p.id}::${m.id}`}>
                      {m.name || m.id}
                    </option>
                  ))}
                </optgroup>
              ))
            )}
          </select>

          <select
            className="ag-select ag-mode-select"
            value={agentType}
            onChange={(e) => void updateModel({ agentType: e.target.value })}
            title="切换 Agent 模式"
          >
            {AGENT_MODES.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </select>

          {activeSession?.llmParams?.nsfwInputMode ? (
            <button
              type="button"
              className="mini"
              style={{
                borderColor: "var(--zhu)",
                color: "var(--zhu)",
                fontFamily: "var(--mono)",
                fontSize: 10.5,
                padding: "2px 6px",
              }}
              title="已开启 /NSFW 文件阅读模式（点击退出）"
              onClick={() =>
                void updateModel({
                  llmParams: { ...(activeSession.llmParams || {}), nsfwInputMode: false },
                })
              }
            >
              /NSFW ×
            </button>
          ) : null}

          {thinkingSpec.mode !== "none" ? (
            <div className={`ag-think-group${thinkingOn ? " active" : ""}`}>
              <button
                type="button"
                className="ag-think-btn"
                title={
                  thinkingOn
                    ? `关闭深度思考（${thinkingSpec.fieldHint}）`
                    : `开启深度思考（${thinkingSpec.fieldHint}）`
                }
                onClick={toggleThinking}
              >
                <Brain />
                {thinkingSpec.mode === "toggle" || !thinkingOn ? <span>思考</span> : null}
              </button>
              {thinkingSpec.mode === "effort" && thinkingOn ? (
                <select
                  className="ag-effort-select"
                  value={currentEffort}
                  onChange={(e) => onEffortChange(e.target.value)}
                  title={`思考强度（${thinkingSpec.fieldHint}）`}
                >
                  {thinkingSpec.options.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              ) : null}
            </div>
          ) : null}

          <div className="ag-composer-right">
            <button
              type="button"
              className="ag-icon-btn"
              title="添加参考图（也支持粘贴或从生图历史、图库、媒体等界面拖入）"
              onClick={() => fileRef.current?.click()}
            >
              <ImagePlus />
            </button>

            {busy ? (
              <button
                type="button"
                className="ag-send-btn"
                title="停止生成"
                onClick={() => void cancel()}
              >
                <Square />
              </button>
            ) : (
              <button
                type="button"
                className="ag-send-btn"
                title="发送"
                disabled={!draftText.trim() && draftAttachments.length === 0}
                onClick={() => void send()}
              >
                <Send />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
