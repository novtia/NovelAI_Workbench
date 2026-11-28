import { useEffect, useRef } from "react";
import { filesFromClipboard, filesFromDataTransfer, hasFilePayload, hasStudioShotPayload, readStudioShotDrag } from "@/data";
import { useCollection } from "./collection";
import { useCommands } from "./commands";
import { useSession } from "./session";
import { useUiStore } from "./uiStore";

function inAgentPanel(target: EventTarget | null) {
  return Boolean(target instanceof Element && target.closest(".ag-panel"));
}

function inStudioHistory(target: EventTarget | null) {
  return Boolean(target instanceof Element && target.closest(".hist"));
}

function inI2iBox(target: EventTarget | null) {
  return Boolean(target instanceof Element && target.closest(".i2i"));
}

export function useImportGestures() {
  const { ingestDropped } = useCommands();
  const ingestRef = useRef(ingestDropped);
  ingestRef.current = ingestDropped;
  const albumName = useCollection().album?.name;

  useEffect(() => {
    function shouldAcceptStudioZone(e: DragEvent) {
      const isFile = hasFilePayload(e);
      const isShot = hasStudioShotPayload(e.dataTransfer);
      if (!isFile && !isShot) return { accept: false, isFile, isShot };
      if (inAgentPanel(e.target) || inI2iBox(e.target)) {
        return { accept: false, isFile, isShot };
      }
      const view = useSession.getState().view;
      if (view === "studio") {
        // 在生图室里：从右侧历史栏拖向 Agent 时经过 .hist 本身不弹遮罩；
        // 拖进生图区（画布/参数区）时展示遮罩并触发导入参数弹窗。
        if (isShot && inStudioHistory(e.target)) {
          return { accept: false, isFile, isShot };
        }
        return { accept: true, isFile, isShot };
      }
      // 其它视图（图库/历史/媒体等）：仅外部文件拖入触发全局导入，内部图片拖拽留给右侧 Agent 等目标区。
      return { accept: isFile, isFile, isShot };
    }

    function syncOverlay(e: DragEvent) {
      const { accept } = shouldAcceptStudioZone(e);
      const ui = useUiStore.getState();
      if (!accept) {
        ui.hideOverlay();
        return false;
      }
      const s = useSession.getState();
      if (s.view === "studio") {
        ui.showOverlay("松开以载入元数据", "将解析 PNG / WEBP 中的 NAI 生成参数");
      } else {
        ui.showOverlay(`松开以导入到「${albumName || "收藏夹"}」`, "PNG / WEBP，将自动解析 NAI 参数");
      }
      return true;
    }

    function onDragEnter(e: DragEvent) {
      if (syncOverlay(e)) {
        e.preventDefault();
      }
    }
    function onDragOver(e: DragEvent) {
      if (syncOverlay(e)) {
        e.preventDefault();
        if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
      }
    }
    function onDragLeave(e: DragEvent) {
      if (!e.relatedTarget) {
        useUiStore.getState().hideOverlay();
      }
    }
    function onDragEnd() {
      useUiStore.getState().hideOverlay();
    }
    async function onDrop(e: DragEvent) {
      useUiStore.getState().hideOverlay();
      const { accept, isShot } = shouldAcceptStudioZone(e);
      if (!accept) return;
      e.preventDefault();
      if (isShot) {
        const shot = readStudioShotDrag(e.dataTransfer);
        if (shot) {
          await ingestRef.current([], shot);
        }
        return;
      }
      const files = await filesFromDataTransfer(e.dataTransfer);
      await ingestRef.current(files);
    }
    function onPaste(e: ClipboardEvent) {
      const target = e.target as HTMLElement | null;
      if (target?.closest("input, textarea, [contenteditable]")) return;
      const files = filesFromClipboard(e.clipboardData);
      if (!files.length) return;
      e.preventDefault();
      void ingestRef.current(files);
    }
    function onKey(e: KeyboardEvent) {
      if (e.key !== "Escape") return;
      const s = useSession.getState();
      if (s.dialog) {
        s.closeDialog();
        return;
      }
      const ui = useUiStore.getState();
      if (ui.overlay.show) {
        ui.hideOverlay();
        return;
      }
      s.setOpenId(null);
    }
    document.addEventListener("dragenter", onDragEnter);
    document.addEventListener("dragover", onDragOver);
    document.addEventListener("dragleave", onDragLeave);
    document.addEventListener("dragend", onDragEnd);
    document.addEventListener("drop", onDrop);
    document.addEventListener("paste", onPaste);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("dragenter", onDragEnter);
      document.removeEventListener("dragover", onDragOver);
      document.removeEventListener("dragleave", onDragLeave);
      document.removeEventListener("dragend", onDragEnd);
      document.removeEventListener("drop", onDrop);
      document.removeEventListener("paste", onPaste);
      document.removeEventListener("keydown", onKey);
    };
  }, [albumName]);
}
