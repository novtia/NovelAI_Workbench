import { useEffect, useState } from "react";
import { BookmarkCheck, RotateCcw, Undo2, X } from "lucide-react";
import { useAgentStore } from "@/state/agentStore";

const MAX_VISIBLE_CHANGES = 8;

export function WithdrawConfirmModal() {
  const withdrawConfirm = useAgentStore((s) => s.withdrawConfirm);
  const closeWithdrawConfirm = useAgentStore((s) => s.closeWithdrawConfirm);
  const confirmWithdraw = useAgentStore((s) => s.confirmWithdraw);
  const [showAll, setShowAll] = useState(false);

  useEffect(() => {
    setShowAll(false);
  }, [withdrawConfirm?.messageId]);

  useEffect(() => {
    if (!withdrawConfirm) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !withdrawConfirm.busy) {
        closeWithdrawConfirm();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [withdrawConfirm, closeWithdrawConfirm]);

  if (!withdrawConfirm) return null;

  const { preview, busy } = withdrawConfirm;
  const changes = preview.changes || [];
  const visibleChanges = showAll ? changes : changes.slice(0, MAX_VISIBLE_CHANGES);
  const hiddenCount = Math.max(0, changes.length - visibleChanges.length);

  return (
    <div
      className="ag-modal-mask"
      role="dialog"
      aria-modal="true"
      aria-label="撤回消息确认"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) closeWithdrawConfirm();
      }}
    >
      <div className="ag-modal-card">
        <div className="ag-modal-head">
          <div className="ag-modal-title">
            <Undo2 />
            <span>撤回消息并保存快照</span>
          </div>
          <button
            type="button"
            className="ag-modal-close"
            disabled={Boolean(busy)}
            onClick={closeWithdrawConfirm}
            aria-label="关闭"
          >
            <X />
          </button>
        </div>

        <div className="ag-modal-body">
          <p className="ag-modal-desc">
            将撤回此条消息及后续共 <strong>{preview.removedMessageCount}</strong> 条消息，原文与图片附件将放回输入框以便修改。
          </p>
          <div className="ag-modal-tip">
            <BookmarkCheck />
            <span>撤回前会自动保存当前会话完整快照，随时可从顶栏「快照」恢复。</span>
          </div>

          {preview.hasWorkbenchChanges ? (
            <div className="ag-modal-changes">
              <div className="ag-modal-changes-head">
                <span>检测到该轮及后续共 {changes.length} 项工作台改动：</span>
              </div>
              <ul className="ag-modal-changes-list">
                {visibleChanges.map((c, idx) => (
                  <li key={`${c.opKind}-${idx}`}>
                    <span className="ag-modal-change-tool">{c.toolName}</span>
                    <span className="ag-modal-change-text">{c.summary}</span>
                  </li>
                ))}
              </ul>
              {hiddenCount > 0 ? (
                <button
                  type="button"
                  className="ag-modal-more"
                  onClick={() => setShowAll(true)}
                >
                  展开其余 {hiddenCount} 项改动
                </button>
              ) : null}
            </div>
          ) : null}
        </div>

        <div className="ag-modal-foot">
          <button
            type="button"
            className="mini"
            disabled={Boolean(busy)}
            onClick={closeWithdrawConfirm}
          >
            取消
          </button>
          {preview.hasWorkbenchChanges ? (
            <>
              <button
                type="button"
                className="mini"
                disabled={Boolean(busy)}
                onClick={() => void confirmWithdraw(false)}
              >
                <Undo2 />
                <span>{busy ? "处理中…" : "仅撤回消息"}</span>
              </button>
              <button
                type="button"
                className="mini primary"
                disabled={Boolean(busy)}
                onClick={() => void confirmWithdraw(true)}
              >
                <RotateCcw />
                <span>{busy ? "回滚中…" : `撤回并回滚工作台 (${changes.length})`}</span>
              </button>
            </>
          ) : (
            <button
              type="button"
              className="mini primary"
              disabled={Boolean(busy)}
              onClick={() => void confirmWithdraw(false)}
            >
              <Undo2 />
              <span>{busy ? "撤回中…" : "确认撤回"}</span>
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
