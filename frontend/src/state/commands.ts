import { useMemo } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { galleryApi } from "@/api";
import { ApiError } from "@/api/client";
import { activeTestSetId, artistText, copyText, fileFromShotRef, importImageFiles, isComicProjectAlbum, isDescendantOrSelf, isSingleArtistAlbum, isTestSetAlbum, promptText, queryKeys, SINGLE_ARTIST_ALBUM_NAME, singleArtistImportError } from "@/data";
import type { Album, AlbumMeta, Artwork, GalleryDocType } from "@/data/types";
import type { StudioShotDrag } from "@/data/files";
import { emit } from "./bus";
import { useSession } from "./session";
import { getSettings } from "./settingsStore";
import { confirmDialog } from "./confirm";
import { pushToast } from "./toast";
import { saveLotteryPreview } from "./lottery";
import { useLotteryStore } from "./lotteryStore";
import { saveStudioCurrent } from "./studio";
import { useStudioStore } from "./studioStore";
import { useUiStore } from "./uiStore";

export function useCommands() {
  const qc = useQueryClient();
  return useMemo(() => {
  const read = () => {
    const session = useSession.getState();
    const albums = ((qc.getQueryData(queryKeys.albums) as Album[] | undefined) || []).filter((a) => !isTestSetAlbum(a));
    const albumId = session.albumId;
    const album = albums.find((a) => a.id === albumId) || null;
    // 测试集里的图是「皮肤」，默认集的图始终在；当前打开的图可能是其中任意一处的。
    const skinId = activeTestSetId(album, session.testSetId);
    const items = (qc.getQueryData(queryKeys.items(albumId)) as Artwork[] | undefined) || [];
    const skins = skinId ? (qc.getQueryData(queryKeys.items(skinId)) as Artwork[] | undefined) || [] : [];
    const openItem = items.find((it) => it.id === session.openId) || skins.find((it) => it.id === session.openId) || null;
    return { session, albums, album, albumId, items, openItem };
  };

  async function refresh(...ids: string[]) {
    const targets = [...new Set(ids.filter(Boolean))];
    if (!targets.length) {
      const { albumId: current, testSetId } = useSession.getState();
      if (current) targets.push(current);
      if (testSetId) targets.push(testSetId);
    }
    await qc.invalidateQueries({ queryKey: queryKeys.albums });
    await Promise.all([
      ...targets.map((id) => qc.invalidateQueries({ queryKey: queryKeys.items(id) })),
      ...targets.map((id) => qc.invalidateQueries({ queryKey: queryKeys.docs(id) })),
    ]);
  }

  async function importFiles(fileList: Iterable<File>) {
    const { album, albumId } = read();
    if (!albumId) return;
    const list = [...fileList];
    if (!list.length) {
      pushToast("没有可导入的图片", "warn");
      return;
    }
    const ui = useUiStore.getState();
    ui.setProgress(true, 0, list.length);
    const result = await importImageFiles(list, albumId, (done, total) => ui.setProgress(true, done, total), {
      singleArtist: isSingleArtistAlbum(album),
      concurrency: getSettings().system.importConcurrency,
      thumbSize: getSettings().gallery.thumbSize,
      thumbQuality: getSettings().gallery.thumbQuality / 100,
    });
    ui.setProgress(false);
    await refresh();
    const bits = [`导入 ${result.added} 张`];
    if (result.dup) bits.push(`跳过 ${result.dup} 张重复`);
    if (result.rejected) bits.push(`跳过 ${result.rejected} 张（需单个画师串）`);
    if (result.noMeta) bits.push(`${result.noMeta} 张无参数`);
    pushToast(bits.join("，"), result.added ? "ok" : "warn");
  }

  async function ingestDropped(files: File[], shot?: StudioShotDrag | null) {
    if (shot) {
      if (useSession.getState().view === "studio") {
        emit("generation.dropShot", shot);
        return;
      }
      const file = await fileFromShotRef(shot);
      if (!file) {
        pushToast("无法读取这张图", "warn");
        return;
      }
      await importFiles([file]);
      return;
    }
    if (useSession.getState().view === "studio") {
      emit("generation.drop", files);
      return;
    }
    await importFiles(files);
  }

  async function copyArtists(item?: Artwork | null) {
    const target = item || read().openItem;
    const text = target ? artistText(target) : "";
    pushToast((await copyText(text)) ? "已复制画师串" : "没有可复制的画师", text ? "ok" : "warn");
  }

  async function copyPrompt(item?: Artwork | null) {
    const target = item || read().openItem;
    const text = target ? promptText(target) : "";
    pushToast((await copyText(text)) ? "已复制 Prompt" : "没有 Prompt", text ? "ok" : "warn");
  }

  function generateFrom(item: Artwork) {
    emit("generation.open", item);
    useSession.getState().setView("studio");
  }

  async function moveOpenItem(targetAlbumId: string) {
    const { session, albums, openItem } = read();
    if (!openItem || !targetAlbumId || targetAlbumId === openItem.albumId) return;
    const target = albums.find((a) => a.id === targetAlbumId);
    const blocked = isSingleArtistAlbum(target) ? singleArtistImportError(openItem.artists) : null;
    if (blocked) {
      pushToast(blocked, "warn");
      return;
    }
    try {
      if (await galleryApi.hashExists(targetAlbumId, openItem.hash)) {
        pushToast("目标收藏夹已有这张图", "warn");
        return;
      }
      await galleryApi.moveItem(openItem.id, targetAlbumId);
      session.setOpenId(null);
      await refresh(openItem.albumId, targetAlbumId);
      const name = albums.find((a) => a.id === targetAlbumId)?.name || "";
      pushToast(`已移到「${name}」`, "ok");
    } catch (err) {
      pushToast(err instanceof ApiError && err.status === 409 ? "目标收藏夹已有这张图" : err instanceof Error ? err.message : "移动失败", "warn");
    }
  }

  async function deleteOpenItem() {
    const { session, openItem } = read();
    if (!openItem) return;
    if (!(await confirmDialog("删除这张图片？会同时删除本地文件，无法恢复。", { title: "删除图片", confirmText: "删除" }))) return;
    await galleryApi.deleteItem(openItem.id);
    session.setOpenId(null);
    await refresh(openItem.albumId);
    pushToast("已删除");
  }

  async function clearCurrentAlbum() {
    const { session, album, albumId, items } = read();
    if (!albumId || !items.length) return;
    const name = album?.name || "当前收藏夹";
    if (getSettings().gallery.confirmDelete && !(await confirmDialog(`清空「${name}」中的 ${items.length} 张图片？会同时删除本地文件，无法恢复。`, { title: "清空收藏夹", confirmText: "清空" }))) return;
    await galleryApi.clearAlbum(albumId);
    session.setOpenId(null);
    await refresh();
    pushToast("已清空当前收藏夹");
  }

  async function deleteAlbumById(id: string) {
    const { albums } = read();
    const target = albums.find((a) => a.id === id);
    if (!target) return;
    if (isSingleArtistAlbum(target)) {
      pushToast("系统收藏夹不可删除", "warn");
      return;
    }
    const isRoot = !(target.parentId || "").trim();
    const rootCount = albums.filter((a) => !(a.parentId || "").trim()).length;
    if (isRoot && rootCount <= 1) {
      pushToast("至少保留一个顶层收藏夹", "warn");
      return;
    }
    const n = target.count ?? 0;
    const childN = target.childCount ?? 0;
    const docN = target.docCount ?? 0;
    const detail = [
      childN ? `${childN} 个子目录` : "",
      n ? `${n} 张图片` : "",
      docN ? `${docN} 份文档` : "",
    ]
      .filter(Boolean)
      .join("、");
    const msg = detail
      ? `删除「${target.name}」以及其中的 ${detail}？会同时删除本地文件，无法恢复。`
      : `删除目录「${target.name}」？`;
    if (getSettings().gallery.confirmDelete && !(await confirmDialog(msg, { title: "删除目录", confirmText: "删除" }))) return;
    try {
      await galleryApi.deleteAlbum(id);
      if (useSession.getState().albumId === id) {
        const fallback = (target.parentId || "").trim() || albums.find((a) => a.id !== id)?.id || "";
        if (fallback) useSession.getState().setAlbumId(fallback);
      }
      await refresh();
      pushToast("已删除目录");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "删除失败", "error");
    }
  }

  async function moveAlbumTo(id: string, targetParentId: string) {
    const { albums } = read();
    const target = albums.find((a) => a.id === id);
    if (!target) return;
    if (isSingleArtistAlbum(target)) {
      pushToast("系统收藏夹不可移动", "warn");
      return;
    }
    if ((target.parentId || "") === targetParentId) return;
    if (targetParentId && isDescendantOrSelf(albums, targetParentId, id)) {
      pushToast("不能将目录移动到自身或子目录中", "warn");
      return;
    }
    if (targetParentId && isComicProjectAlbum(target)) {
      pushToast("漫画项目根目录只能位于顶层", "warn");
      return;
    }
    try {
      await galleryApi.moveAlbum(id, targetParentId);
      if (targetParentId) useSession.getState().setAlbumExpanded(targetParentId, true);
      await refresh();
      pushToast("已移动目录", "ok");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "移动目录失败", "warn");
    }
  }

  async function updateAlbumMetaById(id: string, kind?: string, meta?: AlbumMeta) {
    try {
      await galleryApi.updateAlbumMeta(id, kind, meta);
      await refresh(id);
      pushToast("已更新项目属性", "ok");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "更新失败", "warn");
    }
  }

  async function moveItemById(item: Artwork, targetAlbumId: string) {
    if (!targetAlbumId || targetAlbumId === item.albumId) return;
    const { albums } = read();
    const target = albums.find((a) => a.id === targetAlbumId);
    const blocked = isSingleArtistAlbum(target) ? singleArtistImportError(item.artists) : null;
    if (blocked) {
      pushToast(blocked, "warn");
      return;
    }
    try {
      await galleryApi.moveItem(item.id, targetAlbumId);
      if (useSession.getState().openId === item.id) useSession.getState().setOpenId(null);
      await refresh(item.albumId, targetAlbumId);
      pushToast(`已移到「${target?.name || "目标目录"}」`, "ok");
    } catch (err) {
      pushToast(err instanceof ApiError && err.status === 409 ? "目标目录已有这张图" : err instanceof Error ? err.message : "移动失败", "warn");
    }
  }

  async function moveItemsBatch(itemIds: string[], targetAlbumId: string) {
    const { albumId, albums } = read();
    if (!itemIds.length || !targetAlbumId || targetAlbumId === albumId) return;
    let moved = 0;
    let failed = 0;
    for (const id of itemIds) {
      try {
        await galleryApi.moveItem(id, targetAlbumId);
        moved += 1;
      } catch {
        failed += 1;
      }
    }
    useSession.getState().clearSelectedItems();
    await refresh(albumId, targetAlbumId);
    const name = albums.find((a) => a.id === targetAlbumId)?.name || "";
    pushToast(
      failed ? `已移动 ${moved} 张到「${name}」，${failed} 张跳过` : `已移动 ${moved} 张到「${name}」`,
      moved ? "ok" : "warn",
    );
  }

  async function deleteItemsBatch(itemIds: string[]) {
    const { albumId } = read();
    if (!itemIds.length) return;
    if (!(await confirmDialog(`删除选中的 ${itemIds.length} 张图片？会同时删除本地文件，无法恢复。`, { title: "批量删除", confirmText: "删除" }))) {
      return;
    }
    for (const id of itemIds) {
      try {
        await galleryApi.deleteItem(id);
      } catch {
        // ignore single failure
      }
    }
    useSession.getState().clearSelectedItems();
    useSession.getState().setOpenId(null);
    await refresh(albumId);
    pushToast(`已删除 ${itemIds.length} 张图片`);
  }

  type EntryBatch = { albumIds: string[]; docIds: string[]; itemIds: string[] };

  /** 文件管理器式混合删除：目录 / 文档 / 图片一次确认。 */
  async function deleteEntriesBatch(batch: EntryBatch) {
    const { albumId, albums } = read();
    const albumIds = batch.albumIds.filter((id) => {
      const a = albums.find((x) => x.id === id);
      return a && !isSingleArtistAlbum(a);
    });
    const { docIds, itemIds } = batch;
    const total = albumIds.length + docIds.length + itemIds.length;
    if (!total) return;
    const bits = [
      albumIds.length ? `${albumIds.length} 个目录（含其中全部内容）` : "",
      docIds.length ? `${docIds.length} 份文档` : "",
      itemIds.length ? `${itemIds.length} 张图片` : "",
    ].filter(Boolean);
    if (!(await confirmDialog(`删除选中的 ${bits.join("、")}？会同时删除本地文件，无法恢复。`, { title: "删除", confirmText: "删除" }))) return;
    let failed = 0;
    for (const id of itemIds) {
      try { await galleryApi.deleteItem(id); } catch { failed += 1; }
    }
    for (const id of docIds) {
      try { await galleryApi.deleteDoc(id); } catch { failed += 1; }
    }
    for (const id of albumIds) {
      try { await galleryApi.deleteAlbum(id); } catch { failed += 1; }
    }
    const s = useSession.getState();
    s.clearSelectedItems();
    if (s.openId && itemIds.includes(s.openId)) s.setOpenId(null);
    if (s.openDocId && docIds.includes(s.openDocId)) s.setOpenDocId(null);
    await refresh(albumId);
    pushToast(failed ? `已删除 ${total - failed} 项，${failed} 项失败` : `已删除 ${total} 项`, failed ? "warn" : "ok");
  }

  /** 文件管理器式混合移动（拖拽 / 剪切粘贴 / 移动到）。 */
  async function moveEntriesBatch(batch: EntryBatch, targetAlbumId: string, fromAlbumId?: string) {
    const { albums } = read();
    const from = fromAlbumId || useSession.getState().albumId;
    const target = albums.find((a) => a.id === targetAlbumId);
    if (!target) return;
    let moved = 0;
    let skipped = 0;
    for (const id of batch.albumIds) {
      const a = albums.find((x) => x.id === id);
      if (
        !a ||
        isSingleArtistAlbum(a) ||
        (a.parentId || "") === targetAlbumId ||
        isDescendantOrSelf(albums, targetAlbumId, id) ||
        isComicProjectAlbum(a)
      ) {
        skipped += 1;
        continue;
      }
      try { await galleryApi.moveAlbum(id, targetAlbumId); moved += 1; } catch { skipped += 1; }
    }
    for (const id of batch.docIds) {
      try { await galleryApi.moveDoc(id, targetAlbumId); moved += 1; } catch { skipped += 1; }
    }
    if (batch.itemIds.length && targetAlbumId !== from) {
      for (const id of batch.itemIds) {
        try { await galleryApi.moveItem(id, targetAlbumId); moved += 1; } catch { skipped += 1; }
      }
    } else {
      skipped += batch.itemIds.length;
    }
    const s = useSession.getState();
    s.clearSelectedItems();
    if (s.openId && batch.itemIds.includes(s.openId)) s.setOpenId(null);
    if (s.openDocId && batch.docIds.includes(s.openDocId)) s.setOpenDocId(null);
    if (moved) s.setAlbumExpanded(targetAlbumId, true);
    await refresh(from, targetAlbumId);
    pushToast(
      skipped ? `已移动 ${moved} 项到「${target.name}」，${skipped} 项跳过` : `已移动 ${moved} 项到「${target.name}」`,
      moved ? "ok" : "warn",
    );
  }

  async function renameAlbumById(id: string, name: string) {
    const clean = name.trim();
    if (!clean) return;
    try {
      await galleryApi.renameAlbum(id, clean);
      await refresh(id);
      pushToast("已重命名", "ok");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "重命名失败", "warn");
    }
  }

  async function renameItemById(id: string, name: string, albumId?: string) {
    const clean = name.trim();
    if (!clean) return;
    try {
      await galleryApi.renameItem(id, clean);
      await refresh(albumId || useSession.getState().albumId);
      pushToast("已重命名", "ok");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "重命名失败", "warn");
    }
  }

  async function reorderAlbumItems(albumId: string, orderedIds: string[]) {
    try {
      await galleryApi.reorderItems(albumId, orderedIds);
      await refresh(albumId);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "排序保存失败", "warn");
    }
  }

  async function saveDocById(
    id: string,
    patch: { name?: string; docType?: GalleryDocType; content?: string },
    albumId?: string,
  ) {
    try {
      await galleryApi.updateDoc(id, patch);
      await refresh(albumId || useSession.getState().albumId);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "保存文档失败", "error");
    }
  }

  async function moveDocTo(docId: string, targetAlbumId: string, fromAlbumId?: string) {
    try {
      await galleryApi.moveDoc(docId, targetAlbumId);
      if (useSession.getState().openDocId === docId) useSession.getState().setOpenDocId(null);
      await refresh(fromAlbumId || useSession.getState().albumId, targetAlbumId);
      pushToast("已移动文档", "ok");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "移动文档失败", "warn");
    }
  }

  async function deleteDocById(docId: string, name: string, albumId?: string) {
    if (!(await confirmDialog(`删除文档「${name}」？`, { title: "删除文档", confirmText: "删除" }))) return;
    try {
      await galleryApi.deleteDoc(docId);
      if (useSession.getState().openDocId === docId) useSession.getState().setOpenDocId(null);
      await refresh(albumId || useSession.getState().albumId);
      pushToast("已删除文档");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "删除文档失败", "error");
    }
  }

  async function exportCurrentFolder(targetAlbumId?: string) {
    const id = targetAlbumId || useSession.getState().albumId;
    if (!id) return;
    try {
      const res = await galleryApi.exportFolder(id, { recursive: true, numberPages: true });
      if (res.cancelled) return;
      pushToast(
        `已导出 ${res.imageCount ?? 0} 张图片、${res.docCount ?? 0} 份文档至 ${res.exportDir}`,
        "ok",
      );
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "导出失败", "error");
    }
  }

  async function exportEntriesBatch(batch: {
    itemIds?: string[];
    docIds?: string[];
    albumIds?: string[];
  }) {
    const itemIds = batch.itemIds ?? [];
    const docIds = batch.docIds ?? [];
    const albumIds = batch.albumIds ?? [];
    if (!itemIds.length && !docIds.length && !albumIds.length) return;
    try {
      const res = await galleryApi.exportEntries({ itemIds, docIds, albumIds });
      if (res.cancelled) return;
      const parts: string[] = [];
      if (res.imageCount) parts.push(`${res.imageCount} 张图片`);
      if (res.docCount) parts.push(`${res.docCount} 份文档`);
      if (res.folderCount) parts.push(`${res.folderCount} 个目录`);
      const summary = parts.length ? parts.join("、") : "0 项";
      pushToast(`已导出 ${summary}至 ${res.exportDir}`, "ok");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "导出失败", "error");
    }
  }

  async function submitDialog() {
    const dialog = useSession.getState().dialog;
    const trimmed = dialog?.name.trim() || "";
    if (!dialog || !trimmed) return;
    if (dialog.mode !== "createDoc" && trimmed === SINGLE_ARTIST_ALBUM_NAME) {
      pushToast("「单画师」为系统收藏夹名称", "warn");
      return;
    }
    const { session, albums } = read();
    if (dialog.mode === "rename" && dialog.albumId && isSingleArtistAlbum(albums.find((a) => a.id === dialog.albumId))) {
      pushToast("系统收藏夹不可重命名", "warn");
      return;
    }
    try {
      if (dialog.mode === "rename" && dialog.albumId) {
        await galleryApi.renameAlbum(dialog.albumId, trimmed);
        pushToast("已重命名", "ok");
      } else if (dialog.mode === "createDoc" && dialog.albumId) {
        const doc = await galleryApi.createDoc(dialog.albumId, trimmed, dialog.docType || "note", "");
        session.closeDialog();
        await refresh(dialog.albumId);
        session.setOpenDocId(doc.id);
        pushToast("已创建文档", "ok");
        return;
      } else if (dialog.mode === "createProject") {
        const created = await galleryApi.createAlbum(trimmed, {
          kind: "comicProject",
          meta: {
            description: dialog.description || "",
            readingDirection: dialog.readingDirection || "rtl",
          },
          withTemplate: dialog.withTemplate ?? true,
        });
        session.closeDialog();
        await refresh();
        session.setAlbumExpanded(created.id, true);
        session.setAlbumId(created.id);
        session.setLayoutMode("files");
        pushToast("已创建漫画项目", "ok");
        return;
      } else if (dialog.mode === "createSubfolder" && dialog.parentId) {
        const created = await galleryApi.createAlbum(trimmed, { parentId: dialog.parentId });
        session.closeDialog();
        await refresh();
        session.setAlbumExpanded(dialog.parentId, true);
        session.setAlbumId(created.id);
        pushToast("已创建子目录", "ok");
        return;
      } else {
        const created = await galleryApi.createAlbum(trimmed);
        pushToast("已创建收藏夹", "ok");
        session.closeDialog();
        await refresh();
        const pending = useLotteryStore.getState().pendingSave;
        if (pending) {
          useLotteryStore.getState().setPendingSave(null);
          await saveLotteryPreview(qc, created.id, pending, albums);
        } else if (useStudioStore.getState().pendingSave) {
          useStudioStore.getState().setPendingSave(false);
          await saveStudioCurrent(qc, created.id, albums);
        } else {
          session.setAlbumId(created.id);
        }
        return;
      }
      session.closeDialog();
      await refresh();
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "失败", "error");
    }
  }

  return {
    importFiles,
    ingestDropped,
    copyArtists,
    copyPrompt,
    generateFrom,
    moveOpenItem,
    moveItemById,
    moveItemsBatch,
    deleteOpenItem,
    deleteItemsBatch,
    deleteEntriesBatch,
    moveEntriesBatch,
    renameAlbumById,
    renameItemById,
    reorderAlbumItems,
    clearCurrentAlbum,
    deleteAlbumById,
    moveAlbumTo,
    updateAlbumMetaById,
    saveDocById,
    moveDocTo,
    deleteDocById,
    exportCurrentFolder,
    exportEntriesBatch,
    submitDialog,
    selectAlbum: (id: string) => useSession.getState().setAlbumId(id),
    openItemById: (id: string | null) => useSession.getState().setOpenId(id),
    openDocById: (id: string | null) => useSession.getState().setOpenDocId(id),
    closeInspector: () => useSession.getState().setOpenId(null),
    pickFiles: () => document.getElementById("wb-file-input")?.click(),
  };
  }, [qc]);
}
