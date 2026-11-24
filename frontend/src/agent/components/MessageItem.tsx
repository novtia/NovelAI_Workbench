import { useState } from "react";
import { Brain, ChevronDown, ChevronRight, Copy, RotateCcw, Trash2 } from "lucide-react";
import type { AgentMessage, AssistantBlock } from "@/api/agent";
import { useAgentStore } from "@/state/agentStore";
import { pushToast } from "@/state/toast";
import { ChatMarkdown } from "./ChatMarkdown";
import { ToolCallCard } from "./ToolCallCard";

function ThinkingCard({ content, durationMs, streaming }: { content: string; durationMs?: number; streaming?: boolean }) {
  const [open, setOpen] = useState(Boolean(streaming));
  const secs = durationMs && durationMs > 0 ? `${(durationMs / 1000).toFixed(1)}s` : "";
  return (
    <div className="ag-think">
      <button type="button" className="ag-think-head" onClick={() => setOpen((v) => !v)}>
        {open ? <ChevronDown /> : <ChevronRight />}
        <Brain />
        <span>{streaming ? "正在思考…" : "思考过程"}</span>
        {secs ? <span style={{ marginLeft: "auto", fontFamily: "var(--mono)" }}>{secs}</span> : null}
      </button>
      {open ? <div className="ag-think-body">{content}</div> : null}
    </div>
  );
}

export function StreamingMessage({ blocks }: { blocks: AssistantBlock[] }) {
  return (
    <div className="ag-msg assistant">
      <div className="ag-msg-head">
        <span className="ag-msg-role">灵枢</span>
        <span>生成中…</span>
      </div>
      {blocks.length === 0 ? (
        <div className="ag-md" style={{ color: "var(--ink-4)" }}>
          正在连接模型…
        </div>
      ) : (
        blocks.map((b, i) => {
          if (b.type === "thinking") {
            return <ThinkingCard key={`th-${i}`} content={b.content} durationMs={b.duration_ms} streaming />;
          }
          if (b.type === "text") {
            return <ChatMarkdown key={`tx-${i}`} text={b.content} />;
          }
          return <ToolCallCard key={b.id || `tl-${i}`} block={b} />;
        })
      )}
    </div>
  );
}

export function MessageItem({ msg }: { msg: AgentMessage }) {
  const regenerate = useAgentStore((s) => s.regenerate);
  const deleteMessage = useAgentStore((s) => s.deleteMessage);
  const busy = useAgentStore((s) => (s.activeId ? Boolean(s.busyBySession[s.activeId]) : false));

  const copyText = () => {
    const t = msg.text || "";
    if (!t) return;
    void navigator.clipboard.writeText(t).then(() => pushToast("已复制消息"));
  };

  if (msg.role === "user") {
    return (
      <div className="ag-msg user">
        <div className="ag-msg-head">
          <span className="ag-msg-role">你</span>
          <div className="ag-msg-actions">
            <button type="button" title="复制" onClick={copyText}>
              <Copy />
            </button>
            <button
              type="button"
              title="从此消息重新生成"
              disabled={busy}
              onClick={() => void regenerate(msg.id)}
            >
              <RotateCcw />
            </button>
            <button type="button" title="删除" disabled={busy} onClick={() => void deleteMessage(msg.id)}>
              <Trash2 />
            </button>
          </div>
        </div>
        {msg.attachments.length > 0 ? (
          <div className="ag-att-row">
            {msg.attachments.map((att) => (
              <div key={att.id} className="ag-att-thumb">
                <img src={att.url} alt="" loading="lazy" />
              </div>
            ))}
          </div>
        ) : null}
        {msg.text ? <div className="ag-msg-card">{msg.text}</div> : null}
      </div>
    );
  }

  if (msg.role === "error") {
    return (
      <div className="ag-msg error">
        <div className="ag-msg-head">
          <span className="ag-msg-role">异常</span>
          <div className="ag-msg-actions">
            <button type="button" title="删除" onClick={() => void deleteMessage(msg.id)}>
              <Trash2 />
            </button>
          </div>
        </div>
        <div className="ag-msg-card">{msg.text || "发生未知错误"}</div>
      </div>
    );
  }

  const blocks = Array.isArray(msg.params?.blocks) ? msg.params.blocks : [];
  const hasBlocks = blocks.length > 0;

  return (
    <div className="ag-msg assistant">
      <div className="ag-msg-head">
        <span className="ag-msg-role">灵枢</span>
        {msg.params?.model ? (
          <span style={{ fontFamily: "var(--mono)", fontSize: 10.5 }}>{msg.params.model}</span>
        ) : null}
        <div className="ag-msg-actions">
          {msg.text ? (
            <button type="button" title="复制正文" onClick={copyText}>
              <Copy />
            </button>
          ) : null}
          <button type="button" title="删除" disabled={busy} onClick={() => void deleteMessage(msg.id)}>
            <Trash2 />
          </button>
        </div>
      </div>

      {hasBlocks ? (
        blocks.map((b, i) => {
          if (b.type === "thinking") {
            return <ThinkingCard key={`th-${i}`} content={b.content} durationMs={b.duration_ms} />;
          }
          if (b.type === "text") {
            return <ChatMarkdown key={`tx-${i}`} text={b.content} />;
          }
          return <ToolCallCard key={b.id || `tl-${i}`} block={b} />;
        })
      ) : (
        <>
          {msg.params?.thinking_content ? (
            <ThinkingCard content={msg.params.thinking_content} />
          ) : null}
          {msg.text ? <ChatMarkdown text={msg.text} /> : null}
        </>
      )}
    </div>
  );
}
