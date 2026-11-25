import { useEffect, useMemo, useRef, useState } from "react";
import { RefreshCw, Search, X } from "lucide-react";
import type { RemoteModelInfo } from "@/api/agent";

const CAP_LABELS: Record<string, string> = {
  vision: "视觉",
  reasoning: "推理",
  tools: "工具",
  web: "联网",
  image: "生图",
  text: "文本",
};

function formatCtx(n?: number | null): string {
  if (!n || n <= 0) return "";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n % 1_000_000 === 0 ? 0 : 1)}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}K`;
  return String(n);
}

type FilterTab = "all" | "new" | "added";

export function RemoteModelsModal({
  open,
  providerName,
  existingIds,
  loading,
  error,
  remoteModels,
  onRefresh,
  onClose,
  onConfirm,
}: {
  open: boolean;
  providerName: string;
  existingIds: Set<string>;
  loading: boolean;
  error: string;
  remoteModels: RemoteModelInfo[];
  onRefresh: () => void;
  onClose: () => void;
  onConfirm: (selected: RemoteModelInfo[]) => void;
}) {
  const dlgRef = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState("");
  const [tab, setTab] = useState<FilterTab>("all");
  const [selected, setSelected] = useState<Set<string>>(() => new Set());

  useEffect(() => {
    const dlg = dlgRef.current;
    if (!dlg) return;
    if (open) {
      setQuery("");
      setTab("all");
      setSelected(new Set());
      if (!dlg.open) dlg.showModal();
    } else if (dlg.open) {
      dlg.close();
    }
  }, [open]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return remoteModels.filter((m) => {
      const added = existingIds.has(m.id);
      if (tab === "new" && added) return false;
      if (tab === "added" && !added) return false;
      if (!q) return true;
      return (
        m.id.toLowerCase().includes(q) ||
        (m.name ? m.name.toLowerCase().includes(q) : false)
      );
    });
  }, [remoteModels, existingIds, query, tab]);

  const selectableInView = useMemo(
    () => filtered.filter((m) => !existingIds.has(m.id)),
    [filtered, existingIds],
  );

  const toggleOne = (id: string) => {
    if (existingIds.has(id)) return;
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const selectAllFiltered = () => {
    setSelected((prev) => {
      const next = new Set(prev);
      for (const m of selectableInView) next.add(m.id);
      return next;
    });
  };

  const clearSelection = () => setSelected(new Set());

  const handleConfirm = () => {
    const chosen = remoteModels.filter((m) => selected.has(m.id));
    if (chosen.length > 0) onConfirm(chosen);
    onClose();
  };

  return (
    <dialog
      ref={dlgRef}
      className="modal ag-models-dialog"
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onClick={(e) => {
        if (e.target === dlgRef.current) onClose();
      }}
    >
      <div className="ag-mdlg-wrap">
        <div className="ag-mdlg-head">
          <div>
            <h3>选择远程模型</h3>
            <span className="ag-mdlg-sub">
              {providerName || "当前供应商"} · 共 {remoteModels.length} 个模型
            </span>
          </div>
          <div className="ag-mdlg-head-ops">
            <button
              type="button"
              className="mini"
              disabled={loading}
              onClick={onRefresh}
              title="重新拉取"
            >
              <RefreshCw style={{ width: 12, height: 12, verticalAlign: "middle", marginRight: 4 }} />
              {loading ? "拉取中…" : "刷新"}
            </button>
            <button type="button" className="icon-btn" aria-label="关闭" onClick={onClose}>
              <X />
            </button>
          </div>
        </div>

        <div className="ag-mdlg-bar">
          <div className="ag-mdlg-search">
            <Search />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索模型 ID 或名称…"
              autoFocus
            />
          </div>
          <div className="ag-seg" role="tablist">
            <button
              type="button"
              className={tab === "all" ? "active" : ""}
              onClick={() => setTab("all")}
            >
              全部
            </button>
            <button
              type="button"
              className={tab === "new" ? "active" : ""}
              onClick={() => setTab("new")}
            >
              未添加
            </button>
            <button
              type="button"
              className={tab === "added" ? "active" : ""}
              onClick={() => setTab("added")}
            >
              已添加
            </button>
          </div>
          <button
            type="button"
            className="mini"
            disabled={selectableInView.length === 0}
            onClick={selectAllFiltered}
          >
            全选当前 ({selectableInView.length})
          </button>
          {selected.size > 0 ? (
            <button type="button" className="mini" onClick={clearSelection}>
              清空已选
            </button>
          ) : null}
        </div>

        <div className="ag-mdlg-list">
          {loading ? (
            <div className="ag-mdlg-empty">正在从远程接口拉取模型列表…</div>
          ) : error ? (
            <div className="ag-mdlg-empty err">{error}</div>
          ) : filtered.length === 0 ? (
            <div className="ag-mdlg-empty">
              {remoteModels.length === 0 ? "未拉取到可用模型。" : "没有匹配当前筛选条件的模型。"}
            </div>
          ) : (
            filtered.map((m) => {
              const isAdded = existingIds.has(m.id);
              const isChecked = isAdded || selected.has(m.id);
              const ctx = formatCtx(m.context_window);
              const showName = m.name && m.name !== m.id;
              return (
                <label
                  key={m.id}
                  className={`ag-mdlg-row${isAdded ? " added" : ""}${!isAdded && isChecked ? " picked" : ""}`}
                >
                  <input
                    type="checkbox"
                    checked={isChecked}
                    disabled={isAdded}
                    onChange={() => toggleOne(m.id)}
                  />
                  <div className="ag-mdlg-main">
                    <div className="ag-mdlg-id">{m.id}</div>
                    {showName ? <div className="ag-mdlg-name">{m.name}</div> : null}
                  </div>
                  <div className="ag-mdlg-tags">
                    {ctx ? <span className="ag-mdlg-tag">{ctx}</span> : null}
                    {(m.capabilities || []).slice(0, 3).map((c) => (
                      <span key={c} className="ag-mdlg-tag">
                        {CAP_LABELS[c] || c}
                      </span>
                    ))}
                    {isAdded ? <span className="ag-mdlg-tag on">已添加</span> : null}
                  </div>
                </label>
              );
            })
          )}
        </div>

        <div className="ag-mdlg-foot">
          <span className="ag-field-hint">
            已选中 <strong>{selected.size}</strong> 个模型（确认后请记得点击「保存供应商」）
          </span>
          <div style={{ display: "flex", gap: 8 }}>
            <button type="button" className="btn" onClick={onClose}>
              取消
            </button>
            <button
              type="button"
              className="btn btn-primary"
              disabled={selected.size === 0}
              onClick={handleConfirm}
            >
              添加选中模型 ({selected.size})
            </button>
          </div>
        </div>
      </div>
    </dialog>
  );
}
