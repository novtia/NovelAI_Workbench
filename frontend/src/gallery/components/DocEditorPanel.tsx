import { useEffect, useRef, useState } from "react";
import { AlertTriangle, ArrowLeft, Copy, Eye, Columns2, Pencil, Save, ShieldCheck, ShieldOff, Trash2 } from "lucide-react";
import type { GalleryDoc, GalleryDocType } from "@/data/types";
import { pushToast, useCommands } from "@/state";
import { useProjectSyncStore } from "@/state/projectSync";
import { ChatMarkdown } from "@/agent/components/ChatMarkdown";

const DOC_TYPES: Array<{ value: GalleryDocType; label: string }> = [
  { value: "script", label: "脚本" },
  { value: "storyboard", label: "分镜" },
  { value: "character", label: "角色设定" },
  { value: "rule", label: "项目规则" },
  { value: "note", label: "笔记" },
];

function parseRuleEnabled(raw: string): boolean {
  const norm = raw.replace(/\r\n/g, "\n").replace(/^\uFEFF/, "");
  const m = norm.match(/^---\s*\n([\s\S]*?)\n---/);
  if (!m) return true;
  for (const line of m[1].split("\n")) {
    const kv = line.match(/^\s*enabled\s*:\s*(.+?)\s*$/i);
    if (kv) {
      const v = kv[1].replace(/^["']|["']$/g, "").trim().toLowerCase();
      if (v === "false" || v === "no" || v === "off" || v === "0") return false;
      if (v === "true" || v === "yes" || v === "on" || v === "1") return true;
    }
  }
  return true;
}

function setRuleEnabledInContent(raw: string, enabled: boolean): string {
  const norm = raw.replace(/\r\n/g, "\n");
  const m = norm.match(/^---\s*\n([\s\S]*?)\n---(\n*)/);
  if (m) {
    const lines = m[1].split("\n");
    let found = false;
    const nextLines = lines.map((line) => {
      if (/^\s*enabled\s*:/i.test(line)) {
        found = true;
        return `enabled: ${enabled}`;
      }
      return line;
    });
    if (!found) nextLines.unshift(`enabled: ${enabled}`);
    const rest = norm.slice(m[0].length);
    return `---\n${nextLines.join("\n")}\n---\n${rest}`;
  }
  if (enabled) return norm;
  return `---\nenabled: false\n---\n\n${norm}`;
}

type Mode = "edit" | "split" | "preview";

export function DocEditorPanel({ doc }: { doc: GalleryDoc }) {
  const { saveDocById, deleteDocById, openDocById } = useCommands();
  const externalNotice = useProjectSyncStore((s) => s.externalDocNotices[doc.id] ?? null);
  const clearExternalDocNotice = useProjectSyncStore((s) => s.clearExternalDocNotice);

  const [name, setName] = useState(doc.name);
  const [docType, setDocType] = useState<GalleryDocType>(doc.docType);
  const [content, setContent] = useState(doc.content);
  const [mode, setMode] = useState<Mode>("split");
  const [saving, setSaving] = useState(false);
  const [hasConflict, setHasConflict] = useState(false);

  const baseRef = useRef({
    id: doc.id,
    version: doc.version,
    name: doc.name,
    docType: doc.docType,
    content: doc.content,
  });

  useEffect(() => {
    const prev = baseRef.current;
    // 切换了不同文档：直接重置编辑器
    if (prev.id !== doc.id) {
      baseRef.current = {
        id: doc.id,
        version: doc.version,
        name: doc.name,
        docType: doc.docType,
        content: doc.content,
      };
      setName(doc.name);
      setDocType(doc.docType);
      setContent(doc.content);
      setHasConflict(false);
      return;
    }

    const remoteChanged =
      prev.version !== doc.version ||
      prev.name !== doc.name ||
      prev.docType !== doc.docType ||
      prev.content !== doc.content;
    if (!remoteChanged) return;

    const localDirty =
      name !== prev.name || docType !== prev.docType || content !== prev.content;

    baseRef.current = {
      id: doc.id,
      version: doc.version,
      name: doc.name,
      docType: doc.docType,
      content: doc.content,
    };

    if (localDirty) {
      // 用户本地有未保存改动：绝不静默覆盖，显示冲突提示条
      setHasConflict(true);
    } else {
      setName(doc.name);
      setDocType(doc.docType);
      setContent(doc.content);
      setHasConflict(false);
      if (externalNotice) {
        pushToast(`已实时同步外部更新（${externalNotice.summary}）`, "ok");
        clearExternalDocNotice(doc.id);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc.id, doc.version, doc.name, doc.docType, doc.content]);

  const dirty = name !== doc.name || docType !== doc.docType || content !== doc.content;

  const acceptLatest = () => {
    setName(doc.name);
    setDocType(doc.docType);
    setContent(doc.content);
    setHasConflict(false);
    clearExternalDocNotice(doc.id);
    pushToast("已采用最新版本", "ok");
  };

  const keepMine = () => {
    setHasConflict(false);
    clearExternalDocNotice(doc.id);
  };

  const handleSave = async () => {
    if (!dirty || saving) return;
    setSaving(true);
    try {
      await saveDocById(doc.id, { name: name.trim() || doc.name, docType, content }, doc.albumId);
      setHasConflict(false);
      clearExternalDocNotice(doc.id);
      pushToast("文档已保存", "ok");
    } finally {
      setSaving(false);
    }
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void handleSave();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const handleCopy = () => {
    void navigator.clipboard.writeText(content).then(() => pushToast("已复制文档全文", "ok"));
  };

  return (
    <div className="wb-doc-editor">
      <div className="wb-doc-head">
        <button
          type="button"
          className="btn"
          onClick={() => openDocById(null)}
          title="返回目录列表"
        >
          <ArrowLeft size={14} /> 返回
        </button>
        <input
          className="wb-doc-title"
          type="text"
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="文档标题…"
        />
        <select
          className="wb-doc-type"
          value={docType}
          onChange={(e) => setDocType(e.target.value as GalleryDocType)}
          aria-label="文档类型"
        >
          {DOC_TYPES.map((t) => (
            <option key={t.value} value={t.value}>
              {t.label}
            </option>
          ))}
        </select>
        <div className="wb-seg">
          <button
            type="button"
            className={mode === "edit" ? "active" : ""}
            onClick={() => setMode("edit")}
            title="纯编辑"
          >
            <Pencil size={13} />
          </button>
          <button
            type="button"
            className={mode === "split" ? "active" : ""}
            onClick={() => setMode("split")}
            title="分栏对照"
          >
            <Columns2 size={13} />
          </button>
          <button
            type="button"
            className={mode === "preview" ? "active" : ""}
            onClick={() => setMode("preview")}
            title="纯预览"
          >
            <Eye size={13} />
          </button>
        </div>
        <button type="button" className="btn" onClick={handleCopy} title="复制全文">
          <Copy size={13} /> 复制
        </button>
        <button
          type="button"
          className="btn btn-primary"
          disabled={!dirty || saving}
          onClick={() => void handleSave()}
        >
          <Save size={13} /> {saving ? "保存中…" : dirty ? "保存" : "已保存"}
        </button>
        <button
          type="button"
          className="btn"
          title="删除文档"
          onClick={() => void deleteDocById(doc.id, doc.name, doc.albumId)}
        >
          <Trash2 size={13} />
        </button>
      </div>

      {hasConflict ? (
        <div
          className="wb-doc-conflict-bar"
          role="alert"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "6px 12px",
            borderBottom: "1px solid var(--line-2)",
            background: "rgba(217, 119, 6, 0.14)",
            fontSize: 12,
          }}
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <AlertTriangle size={14} style={{ color: "#d97706" }} />
            <span>
              {externalNotice
                ? `检测到外部更新（${externalNotice.summary}），与你当前的未保存编辑存在冲突。`
                : "检测到文档在外部被更新，与你当前的未保存编辑存在冲突。"}
            </span>
          </span>
          <div style={{ display: "inline-flex", gap: 6 }}>
            <button type="button" className="mini" onClick={acceptLatest}>
              采用最新版本
            </button>
            <button type="button" className="mini" onClick={keepMine}>
              保留我的编辑
            </button>
          </div>
        </div>
      ) : null}

      {docType === "rule" ? (
        <div
          className="wb-doc-rule-bar"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "6px 12px",
            borderBottom: "1px solid var(--line-2)",
            background: parseRuleEnabled(content) ? "var(--zhu-soft)" : "var(--paper-3)",
            fontSize: 12,
          }}
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            {parseRuleEnabled(content) ? (
              <ShieldCheck size={14} style={{ color: "var(--zhu)" }} />
            ) : (
              <ShieldOff size={14} style={{ color: "var(--ink-3)" }} />
            )}
            <span>
              {parseRuleEnabled(content)
                ? "项目规则已启用 · 在 Agent 输入框绑定该项目对话时将自动注入系统提示词"
                : "项目规则已停用 · 暂不会注入 Agent 系统提示词"}
            </span>
          </span>
          <button
            type="button"
            className="mini"
            onClick={() => setContent((cur) => setRuleEnabledInContent(cur, !parseRuleEnabled(cur)))}
          >
            {parseRuleEnabled(content) ? "停用规则" : "启用规则"}
          </button>
        </div>
      ) : null}

      <div className={`wb-doc-body mode-${mode}`}>
        {mode !== "preview" && (
          <textarea
            className="wb-doc-textarea"
            value={content}
            onChange={(e) => setContent(e.target.value)}
            placeholder="在此编写漫画脚本、分镜表、角色设定或创作笔记（支持 Markdown，Ctrl+S 保存）…"
          />
        )}
        {mode !== "edit" && (
          <div className="wb-doc-preview">
            {content.trim() ? (
              <ChatMarkdown text={content} />
            ) : (
              <p className="wb-doc-placeholder">暂无内容</p>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
