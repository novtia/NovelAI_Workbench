import { memo, useEffect, useRef, useState } from "react";
import { Brain, ChevronDown, ChevronRight, Copy, Pencil, RotateCcw, Scissors, Trash2, Undo2 } from "lucide-react";
import type { AgentMessage } from "@/api/agent";
import { useAgentSharedStore, useAgentStore } from "@/state/agentStore";
import { pushToast } from "@/state/toast";
import { ChatMarkdown } from "./ChatMarkdown";
import { ImageLightbox } from "./ImageLightbox";
import { SystemUpdateCard } from "./SystemUpdateCard";
import { ToolCallCard } from "./ToolCallCard";

function useThrottledText(value: string, intervalMs = 90): string {
  const [shown, setShown] = useState(value);
  const lastRef = useRef(0);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    const now = Date.now();
    const wait = intervalMs - (now - lastRef.current);
    if (wait <= 0) {
      lastRef.current = now;
      setShown(value);
      return;
    }
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => {
      lastRef.current = Date.now();
      timerRef.current = null;
      setShown(value);
    }, wait);
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [value, intervalMs]);

  return shown;
}

const StreamingMarkdown = memo(function StreamingMarkdown({ text }: { text: string }) {
  const throttled = useThrottledText(text, 90);
  return <ChatMarkdown text={throttled} />;
});

function CompactionCard({ msg }: { msg: AgentMessage }) {
  const editMessage = useAgentStore((s) => s.editMessage);
  const activeId = useAgentStore((s) => s.activeId);
  const busy = useAgentSharedStore((s) => (activeId ? Boolean(s.busyBySession[activeId]) : false));

  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);

  const rawTokens = typeof msg.params?.triggerTokens === "number" ? msg.params.triggerTokens : 0;
  const tokens = rawTokens >= 1000 ? `${Math.round(rawTokens / 1000)}K` : rawTokens > 0 ? `${rawTokens}` : "";
  const count = typeof msg.params?.compactedMessages === "number" ? msg.params.compactedMessages : 0;
  const model = msg.params?.model || "快速模型";
  const metaParts: string[] = [];
  if (count > 0) metaParts.push(`${count} 条`);
  if (tokens) metaParts.push(`${tokens} tok`);
  metaParts.push(model);

  const startEdit = () => {
    setDraft(msg.text || "");
    setEditing(true);
    setOpen(true);
  };

  const commitEdit = async () => {
    const next = draft.trim();
    if (!next || saving) return;
    setSaving(true);
    try {
      await editMessage(msg.id, next, false);
      setEditing(false);
    } finally {
      setSaving(false);
    }
  };

  const copySummary = () => {
    const t = msg.text || "";
    if (!t) return;
    void navigator.clipboard.writeText(t).then(() => pushToast("已复制交接摘要"));
  };

  return (
    <div className="ag-compact-wrap" role="separator" aria-label="上下文已压缩换窗分隔线">
      <div className="ag-compact-divider">
        <span className="ag-compact-line" aria-hidden="true" />
        <button
          type="button"
          className={`ag-compact-pill${open ? " open" : ""}`}
          title="点击展开或收起上下文交接摘要"
          onClick={() => {
            if (open && editing) setEditing(false);
            setOpen((v) => !v);
          }}
        >
          <Scissors />
          <span className="ag-compact-title">上下文已压缩 · 新窗口起点</span>
          <span className="ag-compact-meta">{metaParts.join(" · ")}</span>
          {open ? <ChevronDown /> : <ChevronRight />}
        </button>
        <span className="ag-compact-line" aria-hidden="true" />
      </div>
      {open ? (
        <div className="ag-compact">
          <div className="ag-compact-bar">
            <span className="ag-compact-bar-label">
              {editing ? "编辑交接摘要（保存后将作为新窗口上下文生效）" : "交接摘要"}
            </span>
            {!editing ? (
              <div className="ag-compact-bar-ops">
                <button
                  type="button"
                  className="mini"
                  title="复制摘要内容"
                  onClick={copySummary}
                >
                  <Copy style={{ width: 11, height: 11, verticalAlign: "-1px", marginRight: 3 }} />
                  复制
                </button>
                <button
                  type="button"
                  className="mini"
                  title="编辑交接摘要"
                  disabled={busy}
                  onClick={startEdit}
                >
                  <Pencil style={{ width: 11, height: 11, verticalAlign: "-1px", marginRight: 3 }} />
                  编辑
                </button>
              </div>
            ) : null}
          </div>
          <div className="ag-compact-body">
            {editing ? (
              <div className="ag-compact-edit">
                <textarea
                  className="ag-compact-editor"
                  rows={12}
                  value={draft}
                  onChange={(e) => setDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                      e.preventDefault();
                      void commitEdit();
                    } else if (e.key === "Escape") {
                      e.preventDefault();
                      setEditing(false);
                    }
                  }}
                  autoFocus
                />
                <div className="ag-compact-edit-ops">
                  <span className="ag-compact-edit-hint">Ctrl+Enter 保存 · Esc 取消</span>
                  <button
                    type="button"
                    className="mini"
                    disabled={saving}
                    onClick={() => setEditing(false)}
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    className="btn btn-primary mini"
                    disabled={saving || !draft.trim()}
                    onClick={() => void commitEdit()}
                  >
                    {saving ? "保存中…" : "保存摘要"}
                  </button>
                </div>
              </div>
            ) : msg.text ? (
              <ChatMarkdown text={msg.text} />
            ) : null}
          </div>
        </div>
      ) : null}
    </div>
  );
}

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

/** 独立订阅当前会话的流式块，避免 token 流触发整个 AgentPanel 和历史消息列表重渲染。 */
export const ActiveStreamMessage = memo(function ActiveStreamMessage({
  sessionId,
  onTick,
}: {
  sessionId: string;
  onTick?: () => void;
}) {
  const blocks = useAgentSharedStore((s) => s.streamingBySession[sessionId] ?? null);

  useEffect(() => {
    if (onTick && blocks) onTick();
  }, [blocks, onTick]);

  const list = blocks ?? [];
  const lastIdx = list.length - 1;

  return (
    <div className="ag-msg assistant">
      <div className="ag-msg-head">
        <span className="ag-msg-role">灵枢</span>
        <span>生成中…</span>
      </div>
      {list.length === 0 ? (
        <div className="ag-md" style={{ color: "var(--ink-4)" }}>
          正在连接模型…
        </div>
      ) : (
        list.map((b, i) => {
          if (b.type === "thinking") {
            return <ThinkingCard key={`th-${i}`} content={b.content} durationMs={b.duration_ms} streaming />;
          }
          if (b.type === "text") {
            return i === lastIdx ? (
              <StreamingMarkdown key={`tx-${i}`} text={b.content} />
            ) : (
              <ChatMarkdown key={`tx-${i}`} text={b.content} />
            );
          }
          if (b.type === "system_update") {
            return (
              <SystemUpdateCard
                key={b.id || `su-${i}`}
                reason={b.reason}
                text={b.text}
                addedTools={b.addedTools}
                removedToolNames={b.removedToolNames}
              />
            );
          }
          return <ToolCallCard key={b.id || `tl-${i}`} block={b} />;
        })
      )}
    </div>
  );
});

export const MessageItem = memo(function MessageItem({ msg }: { msg: AgentMessage }) {
  const regenerate = useAgentStore((s) => s.regenerate);
  const deleteMessage = useAgentStore((s) => s.deleteMessage);
  const editMessage = useAgentStore((s) => s.editMessage);
  const requestWithdraw = useAgentStore((s) => s.requestWithdraw);
  const activeId = useAgentStore((s) => s.activeId);
  const busy = useAgentSharedStore((s) => (activeId ? Boolean(s.busyBySession[activeId]) : false));
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [editDraft, setEditDraft] = useState("");

  const copyText = () => {
    const t = msg.text || "";
    if (!t) return;
    void navigator.clipboard.writeText(t).then(() => pushToast("已复制消息"));
  };

  const startEdit = () => {
    setEditDraft(msg.text || "");
    setEditing(true);
  };

  const commitEdit = async (resend: boolean) => {
    const next = editDraft.trim();
    if (!next) return;
    setEditing(false);
    await editMessage(msg.id, next, resend);
  };

  if (msg.role === "user") {
    const preUpdates = Array.isArray(msg.params?.pre_system_updates)
      ? msg.params.pre_system_updates
      : [];
    return (
      <>
        {preUpdates.length > 0 ? (
          <div className="ag-sys-upd-list">
            {preUpdates.map((upd, idx) => (
              <SystemUpdateCard
                key={`pre-${msg.id}-${idx}`}
                reason={upd.reason}
                text={upd.text}
                addedTools={(upd.addedTools || []).map((t) =>
                  typeof t === "string" ? t : t.name,
                )}
                removedToolNames={upd.removedToolNames}
                preTurn
              />
            ))}
          </div>
        ) : null}
        <div className="ag-msg user">
        <div className="ag-msg-head">
          <span className="ag-msg-role">你</span>
          <div className="ag-msg-actions">
            <button type="button" title="复制" onClick={copyText}>
              <Copy />
            </button>
            <button
              type="button"
              title="撤回并放回输入框修改（自动保存快照，可选回滚工作台改动）"
              onClick={() => void requestWithdraw(msg.id)}
            >
              <Undo2 />
            </button>
            <button
              type="button"
              title="直接修改消息"
              disabled={busy}
              onClick={startEdit}
            >
              <Pencil />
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
              <button
                key={att.id}
                type="button"
                className="ag-att-thumb"
                title="点击查看大图"
                onClick={() => setPreviewUrl(att.url)}
              >
                <img src={att.url} alt="" loading="lazy" />
              </button>
            ))}
          </div>
        ) : null}
        {previewUrl ? <ImageLightbox src={previewUrl} onClose={() => setPreviewUrl(null)} /> : null}
        {editing ? (
          <div className="ag-edit-box">
            <textarea
              className="ag-edit-textarea"
              rows={3}
              autoFocus
              value={editDraft}
              onChange={(e) => setEditDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  setEditing(false);
                } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                  e.preventDefault();
                  void commitEdit(true);
                }
              }}
            />
            <div className="ag-edit-ops">
              <button type="button" className="mini" onClick={() => setEditing(false)}>
                取消
              </button>
              <button
                type="button"
                className="mini"
                disabled={!editDraft.trim()}
                onClick={() => void commitEdit(false)}
              >
                仅保存
              </button>
              <button
                type="button"
                className="mini ag-edit-primary"
                disabled={!editDraft.trim() || busy}
                onClick={() => void commitEdit(true)}
              >
                保存并重发
              </button>
            </div>
          </div>
        ) : msg.text ? (
          <div className="ag-msg-card">{msg.text}</div>
        ) : null}
        </div>
      </>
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

  if (msg.params?.compaction) {
    return <CompactionCard msg={msg} />;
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
          if (b.type === "system_update") {
            return (
              <SystemUpdateCard
                key={b.id || `su-${i}`}
                reason={b.reason}
                text={b.text}
                addedTools={b.addedTools}
                removedToolNames={b.removedToolNames}
              />
            );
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

      {(() => {
        const u = msg.params?.usage;
        const t = msg.params?.timing;
        const inp = typeof u?.prompt_tokens === "number" ? u.prompt_tokens : 0;
        const out = typeof u?.completion_tokens === "number" ? u.completion_tokens : 0;
        const cache = typeof u?.cache_read_tokens === "number" ? u.cache_read_tokens : 0;
        const ttftMs = typeof t?.ttft_ms === "number" && t.ttft_ms >= 0 ? t.ttft_ms : null;
        const tps = typeof t?.tps === "number" && t.tps > 0 ? t.tps : null;
        if (inp <= 0 && out <= 0 && ttftMs === null && tps === null) return null;
        const pct = inp > 0 && cache > 0 ? Math.min(100, Math.round((cache / inp) * 100)) : null;
        const ttftLabel =
          ttftMs === null
            ? null
            : ttftMs < 1000
              ? `${Math.round(ttftMs)}ms`
              : `${(ttftMs / 1000).toFixed(2)}s`;
        const parts: string[] = [];
        if (ttftLabel) parts.push(`首字 ${ttftLabel}`);
        if (tps !== null) parts.push(`${tps.toFixed(1)} tok/s`);
        if (inp > 0) parts.push(`输入 ${inp.toLocaleString()}`);
        if (out > 0) parts.push(`输出 ${out.toLocaleString()}`);
        if (cache > 0) parts.push(`缓存 ${cache.toLocaleString()}${pct !== null ? ` (${pct}%)` : ""}`);
        return (
          <div className="ag-msg-usage">
            {parts.map((p, idx) => (
              <span key={idx}>
                {idx > 0 ? "· " : ""}
                {p}
              </span>
            ))}
          </div>
        );
      })()}
    </div>
  );
});
