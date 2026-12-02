import { useEffect, useRef } from "react";
import type { GalleryDocType, ReadingDirection } from "@/data/types";
import { useCommands, useLotteryStore, useSession, useStudioStore } from "@/state";

const TITLES: Record<string, string> = {
  create: "新建收藏夹",
  createProject: "新建漫画项目",
  createSubfolder: "新建子目录",
  createDoc: "新建文本文档",
  rename: "重命名",
};

const PLACEHOLDERS: Record<string, string> = {
  create: "例如：写实 3D",
  createProject: "例如：暗夜魔女连载",
  createSubfolder: "例如：第02话 / 角色设定",
  createDoc: "例如：第01话分镜.md",
  rename: "输入新名称",
};

export function AlbumDialog() {
  const { submitDialog } = useCommands();
  const dialog = useSession((s) => s.dialog);
  const setDialogName = useSession((s) => s.setDialogName);
  const setDialogPatch = useSession((s) => s.setDialogPatch);
  const closeDialog = useSession((s) => s.closeDialog);
  const ref = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const open = Boolean(dialog);
  const dialogKey = dialog
    ? `${dialog.mode}:${dialog.albumId || ""}:${dialog.parentId || ""}`
    : "";

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    if (open && !el.open) el.showModal();
    if (!open && el.open) el.close();
    if (!open) return;
    queueMicrotask(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    });
  }, [open, dialogKey]);

  const mode = dialog?.mode || "create";

  return (
    <dialog
      className="modal wb-dialog"
      ref={ref}
      onCancel={(e) => {
        e.preventDefault();
        closeDialog();
        useLotteryStore.getState().setPendingSave(null);
        useStudioStore.getState().setPendingSave(false);
      }}
      onClick={(e) => {
        if (e.target === ref.current) closeDialog();
      }}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void submitDialog();
        }}
      >
        <h3>{TITLES[mode] || "新建收藏夹"}</h3>
        <input
          ref={inputRef}
          type="text"
          maxLength={60}
          placeholder={PLACEHOLDERS[mode] || "输入名称"}
          autoComplete="off"
          required
          value={dialog?.name ?? ""}
          onChange={(e) => setDialogName(e.target.value)}
        />

        {mode === "createProject" && (
          <div className="wb-dialog-fields">
            <label className="wb-dialog-field">
              <span>项目简介（可选）</span>
              <textarea
                rows={2}
                placeholder="记录世界观、主角设定或连载目标…"
                value={dialog?.description ?? ""}
                onChange={(e) => setDialogPatch({ description: e.target.value })}
              />
            </label>
            <label className="wb-dialog-field">
              <span>默认阅读方向</span>
              <select
                value={dialog?.readingDirection ?? "rtl"}
                onChange={(e) =>
                  setDialogPatch({ readingDirection: e.target.value as ReadingDirection })
                }
              >
                <option value="rtl">日漫翻页（从右向左）</option>
                <option value="ltr">普通翻页（从左向右）</option>
                <option value="webtoon">条漫纵向连读</option>
              </select>
            </label>
            <label className="wb-dialog-check">
              <input
                type="checkbox"
                checked={dialog?.withTemplate ?? true}
                onChange={(e) => setDialogPatch({ withTemplate: e.target.checked })}
              />
              <span>自动初始化漫画目录模板（角色设定 / 脚本分镜 / 第01话 · 原图与嵌字成图）</span>
            </label>
          </div>
        )}

        {mode === "createDoc" && (
          <div className="wb-dialog-fields">
            <label className="wb-dialog-field">
              <span>文档类型</span>
              <select
                value={dialog?.docType ?? "script"}
                onChange={(e) =>
                  setDialogPatch({ docType: e.target.value as GalleryDocType })
                }
              >
                <option value="script">脚本</option>
                <option value="storyboard">分镜表</option>
                <option value="character">角色设定</option>
                <option value="rule">项目规则（自动注入 Agent 系统提示词）</option>
                <option value="note">创作笔记</option>
              </select>
            </label>
          </div>
        )}

        <div className="modal-actions">
          <button
            className="btn"
            type="button"
            onClick={() => {
              useLotteryStore.getState().setPendingSave(null);
              useStudioStore.getState().setPendingSave(false);
              closeDialog();
            }}
          >
            取消
          </button>
          <button className="btn btn-primary" type="submit">
            确定
          </button>
        </div>
      </form>
    </dialog>
  );
}
