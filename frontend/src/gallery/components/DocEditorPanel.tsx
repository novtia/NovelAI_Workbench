import { useEffect, useState } from "react";
import { ArrowLeft, Copy, Eye, Columns2, Pencil, Save, Trash2 } from "lucide-react";
import type { GalleryDoc, GalleryDocType } from "@/data/types";
import { pushToast, useCommands } from "@/state";
import { ChatMarkdown } from "@/agent/components/ChatMarkdown";

const DOC_TYPES: Array<{ value: GalleryDocType; label: string }> = [
  { value: "script", label: "脚本" },
  { value: "storyboard", label: "分镜" },
  { value: "character", label: "角色设定" },
  { value: "note", label: "笔记" },
];

type Mode = "edit" | "split" | "preview";

export function DocEditorPanel({ doc }: { doc: GalleryDoc }) {
  const { saveDocById, deleteDocById, openDocById } = useCommands();
  const [name, setName] = useState(doc.name);
  const [docType, setDocType] = useState<GalleryDocType>(doc.docType);
  const [content, setContent] = useState(doc.content);
  const [mode, setMode] = useState<Mode>("split");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setName(doc.name);
    setDocType(doc.docType);
    setContent(doc.content);
  }, [doc.id, doc.version]);

  const dirty = name !== doc.name || docType !== doc.docType || content !== doc.content;

  const handleSave = async () => {
    if (!dirty || saving) return;
    setSaving(true);
    try {
      await saveDocById(doc.id, { name: name.trim() || doc.name, docType, content }, doc.albumId);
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
