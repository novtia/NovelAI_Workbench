import { useEffect, useRef, useState, type ClipboardEvent, type DragEvent } from "react";
import { Brain, ImagePlus, Send, Square } from "lucide-react";
import { readStudioShotDrag } from "@/data";
import { useAgentStore } from "@/state/agentStore";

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

  const configuredProviders = providers.filter((p) => p.enabled && p.hasApiKey && p.models.length > 0);
  const currentProviderId =
    activeSession?.providerId || settings?.defaultProviderId || configuredProviders[0]?.id || "";
  const currentModel =
    activeSession?.model ||
    settings?.defaultModel ||
    configuredProviders.find((p) => p.id === currentProviderId)?.models[0]?.id ||
    "";
  const currentValue = currentProviderId && currentModel ? `${currentProviderId}::${currentModel}` : "";
  const agentType = activeSession?.agentType || "general-purpose";
  const thinkingOn = Boolean(activeSession?.llmParams?.thinkingEnabled);

  const onModelChange = (val: string) => {
    const [pid, ...rest] = val.split("::");
    const mid = rest.join("::");
    if (pid && mid) {
      void updateModel({ providerId: pid, model: mid });
    }
  };

  const toggleThinking = () => {
    const cur = activeSession?.llmParams ?? {};
    void updateModel({
      llmParams: {
        ...cur,
        thinkingEnabled: !thinkingOn,
        thinkingEffort: cur.thinkingEffort || "high",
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

  const onDrop = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setDragOver(false);
    const shot = readStudioShotDrag(e.dataTransfer);
    if (shot?.blobHash) {
      void addBlobAttachment(shot.blobHash);
      return;
    }
    const files = Array.from(e.dataTransfer.files || []).filter((f) => f.type.startsWith("image/"));
    for (const f of files) void addFileAttachment(f);
  };

  return (
    <div
      className={`ag-composer${dragOver ? " drag-over" : ""}`}
      onDragOver={(e) => {
        e.preventDefault();
        setDragOver(true);
      }}
      onDragLeave={() => setDragOver(false)}
      onDrop={onDrop}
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

      <div className="ag-controls">
        <select
          className="ag-select"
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
          className="ag-select"
          style={{ maxWidth: 82 }}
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

        <button
          type="button"
          className={`ag-pill-btn${thinkingOn ? " active" : ""}`}
          title="切换深度思考"
          onClick={toggleThinking}
        >
          <Brain />
          <span>思考</span>
        </button>

        <button
          type="button"
          className="ag-pill-btn"
          style={{ marginLeft: "auto" }}
          title="添加参考图（也支持粘贴或从生图室拖入）"
          onClick={() => fileRef.current?.click()}
        >
          <ImagePlus />
        </button>
      </div>

      <div className="ag-input-box">
        <textarea
          ref={textareaRef}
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
  );
}
