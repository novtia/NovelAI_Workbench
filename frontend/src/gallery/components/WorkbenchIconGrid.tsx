import { useEffect, useMemo, useRef, useState, type DragEvent, type MouseEvent } from "react";
import {
  BookOpen,
  Check,
  Copy,
  Download,
  Eye,
  FileCode2,
  FilePlus,
  FileText,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  Image as ImageIcon,
  LayoutGrid,
  Pencil,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import {
  flattenAlbumTree,
  getAlbumPathLabel,
  isComicProjectAlbum,
  isSingleArtistAlbum,
  writeStudioShotDrag,
} from "@/data";
import type { Album, Artwork, GalleryDoc, GalleryDocType, GalleryIconSize } from "@/data/types";
import { pushToast, useCollection, useCommands, useSession, useTabs } from "@/state";
import { downloadArtwork } from "@/ui/DownloadMenu";
import { useContextMenu, useRegisterMenu } from "@/ui/contextMenu";

type BlankCtx = { albumId: string };
type FolderCtx = { folder: Album };
type DocCtx = { doc: GalleryDoc };
type ArtCtx = { item: Artwork; batch: Artwork[] };

const ICON_SIZE_MENU: Array<{ value: GalleryIconSize; label: string }> = [
  { value: "xl", label: "超大图标" },
  { value: "lg", label: "大图标" },
  { value: "md", label: "中等图标" },
  { value: "sm", label: "小图标" },
];

const DOC_TYPE_LABEL: Record<GalleryDocType, string> = {
  script: "脚本",
  storyboard: "分镜",
  character: "角色设定",
  rule: "项目规则",
  note: "笔记",
};

export function WorkbenchIconGrid() {
  const {
    album,
    albumId,
    albums,
    albumTree,
    childAlbums,
    filtered,
    filteredDocs,
    openId,
    openDocId,
  } = useCollection();
  const {
    selectAlbum,
    openItemById,
    openDocById,
    renameItemById,
    reorderAlbumItems,
    moveItemById,
    moveItemsBatch,
    deleteItemsBatch,
    deleteAlbumById,
    moveAlbumTo,
    moveDocTo,
    deleteDocById,
    exportCurrentFolder,
    pickFiles,
    generateFrom,
    copyArtists,
    copyPrompt,
  } = useCommands();
  const iconSize = useSession((s) => s.iconSize);
  const setIconSize = useSession((s) => s.setIconSize);
  const setLayoutMode = useSession((s) => s.setLayoutMode);
  const selectedIds = useSession((s) => s.selectedItemIds);
  const toggleSelected = useSession((s) => s.toggleSelectedItemId);
  const setSelectedIds = useSession((s) => s.setSelectedItemIds);
  const clearSelected = useSession((s) => s.clearSelectedItems);
  const openCreateProjectDialog = useSession((s) => s.openCreateProjectDialog);
  const openCreateSubfolderDialog = useSession((s) => s.openCreateSubfolderDialog);
  const openCreateDocDialog = useSession((s) => s.openCreateDocDialog);
  const openRenameDialog = useSession((s) => s.openRenameDialog);

  const [renamingArtId, setRenamingArtId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [dragArtIds, setDragArtIds] = useState<string[]>([]);
  const [dropFolderId, setDropFolderId] = useState<string | null>(null);
  const [dropArtId, setDropArtId] = useState<string | null>(null);
  const [batchTarget, setBatchTarget] = useState("");
  const anchorIdRef = useRef<string | null>(null);

  const isSingle = isSingleArtistAlbum(album);
  const flatTargets = useMemo(
    () =>
      flattenAlbumTree(albumTree).filter(
        ({ album: a }) => a.id !== albumId && !isSingleArtistAlbum(a),
      ),
    [albumTree, albumId],
  );

  const allArtSelected =
    filtered.length > 0 && filtered.every((it) => selectedIds.includes(it.id));

  const toggleAllArt = () => {
    if (allArtSelected) clearSelected();
    else setSelectedIds(filtered.map((it) => it.id));
  };

  // Ctrl+A 全选、Esc 清空多选、Delete 批量删除
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        e.target instanceof HTMLElement &&
        (e.target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName))
      ) {
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a" && filtered.length > 0) {
        e.preventDefault();
        setSelectedIds(filtered.map((it) => it.id));
      } else if (e.key === "Escape" && selectedIds.length > 0) {
        clearSelected();
      } else if (e.key === "Delete" && selectedIds.length > 0) {
        e.preventDefault();
        void deleteItemsBatch(selectedIds);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [filtered, selectedIds, setSelectedIds, clearSelected, deleteItemsBatch]);

  const handleArtClick = (it: Artwork, e: MouseEvent) => {
    const mod = e.ctrlKey || e.metaKey;
    if (e.shiftKey) {
      e.preventDefault();
      const ids = filtered.map((x) => x.id);
      const curIdx = ids.indexOf(it.id);
      const anchorIdx = anchorIdRef.current ? ids.indexOf(anchorIdRef.current) : -1;
      if (curIdx >= 0) {
        const start = anchorIdx >= 0 ? Math.min(anchorIdx, curIdx) : curIdx;
        const end = anchorIdx >= 0 ? Math.max(anchorIdx, curIdx) : curIdx;
        const range = ids.slice(start, end + 1);
        if (mod) {
          setSelectedIds([...new Set([...selectedIds, ...range])]);
        } else {
          setSelectedIds(range);
        }
        if (anchorIdx < 0) anchorIdRef.current = it.id;
      }
      return;
    }
    if (mod) {
      e.preventDefault();
      anchorIdRef.current = it.id;
      toggleSelected(it.id);
      return;
    }
    anchorIdRef.current = it.id;
    openItemById(it.id);
  };

  const startRenameArt = (it: Artwork) => {
    setRenamingArtId(it.id);
    setRenameDraft(it.name);
  };

  // ---- 右键菜单（空白处 / 子目录 / 文档 / 图片） ----
  const openBlankMenu = useContextMenu<BlankCtx>("gallery.workbench.blank", () =>
    albumId ? { albumId } : false,
  );
  const openFolderMenu = useContextMenu<FolderCtx>("gallery.workbench.folder", (e) => {
    const id = (e.currentTarget as HTMLElement).dataset.folderId;
    const folder = childAlbums.find((f) => f.id === id);
    return folder ? { folder } : false;
  });
  const openDocMenu = useContextMenu<DocCtx>("gallery.workbench.doc", (e) => {
    const id = (e.currentTarget as HTMLElement).dataset.docId;
    const doc = filteredDocs.find((d) => d.id === id);
    return doc ? { doc } : false;
  });
  const openArtMenu = useContextMenu<ArtCtx>("gallery.workbench.art", (e) => {
    const id = (e.currentTarget as HTMLElement).dataset.artId;
    const item = filtered.find((a) => a.id === id);
    if (!item) return false;
    const batch = selectedIds.includes(item.id)
      ? filtered.filter((a) => selectedIds.includes(a.id))
      : [item];
    return { item, batch };
  });

  useRegisterMenu<BlankCtx>("gallery.workbench.blank", {
    id: "wb.blank.view",
    group: 1,
    order: 0,
    build: () => [
      {
        id: "view-mode",
        label: "查看",
        icon: <Eye size={14} />,
        children: [
          ...ICON_SIZE_MENU.map((opt) => ({
            id: `size-${opt.value}`,
            label: opt.label,
            icon: iconSize === opt.value ? <Check size={13} /> : <span style={{ width: 13 }} />,
            onSelect: () => setIconSize(opt.value),
          })),
          { separator: true as const },
          {
            id: "to-grid",
            label: "画廊网格视图",
            icon: <LayoutGrid size={13} />,
            onSelect: () => setLayoutMode("grid"),
          },
          {
            id: "to-reader",
            label: "漫画连续阅读",
            icon: <BookOpen size={13} />,
            onSelect: () => setLayoutMode("reader"),
          },
        ],
      },
      {
        id: "create-new",
        label: "新建",
        icon: <FolderPlus size={14} />,
        disabled: isSingle,
        children: [
          {
            id: "new-subfolder",
            label: "子目录",
            icon: <FolderPlus size={13} />,
            onSelect: () => openCreateSubfolderDialog(albumId),
          },
          {
            id: "new-project",
            label: "漫画项目",
            icon: <BookOpen size={13} />,
            onSelect: () => openCreateProjectDialog(),
          },
          { separator: true as const },
          {
            id: "new-script",
            label: "脚本文档",
            icon: <FilePlus size={13} />,
            onSelect: () => openCreateDocDialog(albumId, "script"),
          },
          {
            id: "new-storyboard",
            label: "分镜文档",
            icon: <FilePlus size={13} />,
            onSelect: () => openCreateDocDialog(albumId, "storyboard"),
          },
          {
            id: "new-character",
            label: "角色设定文档",
            icon: <FilePlus size={13} />,
            onSelect: () => openCreateDocDialog(albumId, "character"),
          },
          {
            id: "new-rule",
            label: "项目规则文档",
            icon: <FilePlus size={13} />,
            onSelect: () => openCreateDocDialog(albumId, "rule"),
          },
          {
            id: "new-note",
            label: "创作笔记",
            icon: <FileText size={13} />,
            onSelect: () => openCreateDocDialog(albumId, "note"),
          },
        ],
      },
    ],
  });

  useRegisterMenu<BlankCtx>("gallery.workbench.blank", {
    id: "wb.blank.actions",
    group: 2,
    order: 0,
    build: () => [
      {
        id: "import-images",
        label: "导入图片",
        icon: <ImageIcon size={14} />,
        onSelect: () => pickFiles(),
      },
      {
        id: "select-all",
        label: allArtSelected ? "取消全选" : "全选当前图片",
        icon: <Check size={14} />,
        disabled: filtered.length === 0,
        onSelect: () => toggleAllArt(),
      },
      {
        id: "export-dir",
        label: "导出当前目录到本地",
        icon: <Download size={14} />,
        onSelect: () => void exportCurrentFolder(albumId),
      },
    ],
  });

  useRegisterMenu<FolderCtx>("gallery.workbench.folder", {
    id: "wb.folder.main",
    group: 1,
    order: 0,
    build: ({ folder }) => [
      {
        id: "open",
        label: "打开目录",
        icon: <FolderOpen size={14} />,
        onSelect: () => selectAlbum(folder.id),
      },
      {
        id: "open-tab",
        label: "在新标签打开详细页",
        icon: <LayoutGrid size={14} />,
        onSelect: () => useTabs.getState().openAlbumTab(folder.id),
      },
      {
        id: "new-sub",
        label: "在此目录下新建子目录",
        icon: <FolderPlus size={14} />,
        onSelect: () => openCreateSubfolderDialog(folder.id),
      },
      {
        id: "new-doc",
        label: "在此目录下新建文档",
        icon: <FilePlus size={14} />,
        onSelect: () => openCreateDocDialog(folder.id, "script"),
      },
      {
        id: "export",
        label: "导出到本地文件夹",
        icon: <Download size={14} />,
        onSelect: () => void exportCurrentFolder(folder.id),
      },
      {
        id: "rename",
        label: "重命名",
        icon: <Pencil size={14} />,
        onSelect: () => openRenameDialog(folder.id, folder.name),
      },
    ],
  });

  useRegisterMenu<FolderCtx>("gallery.workbench.folder", {
    id: "wb.folder.danger",
    group: 2,
    order: 0,
    build: ({ folder }) => [
      {
        id: "delete",
        label: "删除目录",
        icon: <Trash2 size={14} />,
        danger: true,
        onSelect: () => void deleteAlbumById(folder.id),
      },
    ],
  });

  useRegisterMenu<DocCtx>("gallery.workbench.doc", {
    id: "wb.doc.main",
    group: 1,
    order: 0,
    build: ({ doc }) => [
      {
        id: "open",
        label: "打开编辑",
        icon: <Pencil size={14} />,
        onSelect: () => openDocById(doc.id),
      },
      {
        id: "copy",
        label: "复制文档全文",
        icon: <Copy size={14} />,
        onSelect: () =>
          void navigator.clipboard
            .writeText(doc.content || "")
            .then(() => pushToast("已复制文档全文", "ok")),
      },
      {
        id: "move",
        label: "移动到目录",
        icon: <FolderInput size={14} />,
        disabled: flatTargets.length === 0,
        children: () =>
          flatTargets.map(({ album: target }) => ({
            id: `move-doc-${target.id}`,
            label: getAlbumPathLabel(albums, target.id),
            icon: isComicProjectAlbum(target) ? <BookOpen size={13} /> : <Folder size={13} />,
            onSelect: () => void moveDocTo(doc.id, target.id, doc.albumId),
          })),
      },
    ],
  });

  useRegisterMenu<DocCtx>("gallery.workbench.doc", {
    id: "wb.doc.danger",
    group: 2,
    order: 0,
    build: ({ doc }) => [
      {
        id: "delete",
        label: "删除文档",
        icon: <Trash2 size={14} />,
        danger: true,
        onSelect: () => void deleteDocById(doc.id, doc.name, doc.albumId),
      },
    ],
  });

  useRegisterMenu<ArtCtx>("gallery.workbench.art", {
    id: "wb.art.main",
    group: 1,
    order: 0,
    build: ({ item, batch }) => {
      const multi = batch.length > 1;
      return [
        {
          id: "inspect",
          label: "查看详情",
          icon: <Eye size={14} />,
          disabled: multi,
          onSelect: () => openItemById(item.id),
        },
        {
          id: "to-studio",
          label: "发送到生图室",
          icon: <Sparkles size={14} />,
          disabled: multi,
          onSelect: () => generateFrom(item),
        },
        {
          id: "copy-artists",
          label: "复制画师串",
          icon: <Copy size={14} />,
          disabled: multi,
          onSelect: () => void copyArtists(item),
        },
        {
          id: "copy-prompt",
          label: "复制 Prompt",
          icon: <Copy size={14} />,
          disabled: multi,
          onSelect: () => void copyPrompt(item),
        },
        {
          id: "download",
          label: "下载原图",
          icon: <Download size={14} />,
          disabled: multi,
          onSelect: () => void downloadArtwork(item, "original"),
        },
      ];
    },
  });

  useRegisterMenu<ArtCtx>("gallery.workbench.art", {
    id: "wb.art.org",
    group: 2,
    order: 0,
    build: ({ item, batch }) => {
      const multi = batch.length > 1;
      return [
        {
          id: "rename",
          label: "重命名",
          icon: <Pencil size={14} />,
          disabled: multi,
          onSelect: () => startRenameArt(item),
        },
        {
          id: "move",
          label: multi ? `移动这 ${batch.length} 张到目录` : "移动到目录",
          icon: <FolderInput size={14} />,
          disabled: flatTargets.length === 0,
          children: () =>
            flatTargets.map(({ album: target }) => ({
              id: `move-art-${target.id}`,
              label: getAlbumPathLabel(albums, target.id),
              icon: isComicProjectAlbum(target) ? <BookOpen size={13} /> : <Folder size={13} />,
              onSelect: () => {
                if (multi) void moveItemsBatch(batch.map((x) => x.id), target.id);
                else void moveItemById(item, target.id);
              },
            })),
        },
      ];
    },
  });

  useRegisterMenu<ArtCtx>("gallery.workbench.art", {
    id: "wb.art.danger",
    group: 3,
    order: 0,
    build: ({ batch }) => [
      {
        id: "delete",
        label: batch.length > 1 ? `删除选中的 ${batch.length} 张图片` : "删除图片",
        icon: <Trash2 size={14} />,
        danger: true,
        onSelect: () => void deleteItemsBatch(batch.map((x) => x.id)),
      },
    ],
  });

  const commitRenameArt = async (it: Artwork) => {
    const next = renameDraft.trim();
    setRenamingArtId(null);
    if (next && next !== it.name) {
      await renameItemById(it.id, next, it.albumId);
    }
  };

  const handleArtDropOnArt = async (targetId: string) => {
    setDropArtId(null);
    if (!dragArtIds.length || dragArtIds.includes(targetId) || !albumId) return;
    const allIds = filtered.map((it) => it.id);
    const movingSet = new Set(dragArtIds);
    const movingOrdered = allIds.filter((id) => movingSet.has(id));
    const remaining = allIds.filter((id) => !movingSet.has(id));
    const to = remaining.indexOf(targetId);
    if (to < 0) return;
    remaining.splice(to, 0, ...movingOrdered);
    setDragArtIds([]);
    await reorderAlbumItems(albumId, remaining);
  };

  const handleDropOnFolder = async (e: DragEvent, targetFolder: Album) => {
    e.preventDefault();
    e.stopPropagation();
    setDropFolderId(null);
    const rawBatch = e.dataTransfer.getData("application/x-wb-artworks");
    if (rawBatch) {
      try {
        const ids = JSON.parse(rawBatch) as string[];
        if (Array.isArray(ids) && ids.length > 1) {
          await moveItemsBatch(ids, targetFolder.id);
          return;
        }
      } catch {
        // fallback to single artwork
      }
    }
    const rawArt = e.dataTransfer.getData("application/x-wb-artwork");
    if (rawArt) {
      const art = filtered.find((x) => x.id === rawArt);
      if (art) await moveItemById(art, targetFolder.id);
      return;
    }
    const rawDoc = e.dataTransfer.getData("application/x-wb-doc");
    if (rawDoc) {
      await moveDocTo(rawDoc, targetFolder.id, albumId);
      return;
    }
    const rawAlbum = e.dataTransfer.getData("application/x-wb-album");
    if (rawAlbum && rawAlbum !== targetFolder.id) {
      await moveAlbumTo(rawAlbum, targetFolder.id);
    }
  };

  const empty =
    childAlbums.length === 0 && filteredDocs.length === 0 && filtered.length === 0;

  return (
    <div className="wb-fm-wrap" onContextMenu={openBlankMenu}>
      {selectedIds.length > 0 && (
        <div className="wb-fm-batch">
          <label className="wb-batch-all">
            <input type="checkbox" checked={allArtSelected} onChange={toggleAllArt} />
            <span>已选 {selectedIds.length} 张</span>
          </label>
          <select
            value={batchTarget}
            onChange={(e) => setBatchTarget(e.target.value)}
            aria-label="选择移动目标目录"
          >
            <option value="">移动到目录…</option>
            {flatTargets.map(({ album: target }) => (
              <option key={target.id} value={target.id}>
                {getAlbumPathLabel(albums, target.id)}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!batchTarget}
            onClick={() => {
              if (batchTarget) void moveItemsBatch(selectedIds, batchTarget);
            }}
          >
            移动
          </button>
          <button
            type="button"
            className="btn"
            onClick={() => void deleteItemsBatch(selectedIds)}
          >
            批量删除
          </button>
          <button type="button" className="btn" onClick={clearSelected}>
            取消
          </button>
        </div>
      )}

      {empty ? (
        <div className="wb-fm-empty">
          <Folder size={38} strokeWidth={1.4} />
          <p>当前目录为空</p>
          <div className="wb-fm-empty-ops">
            {!isSingle && albumId && (
              <>
                <button
                  type="button"
                  className="btn"
                  onClick={() => openCreateSubfolderDialog(albumId)}
                >
                  <FolderPlus size={14} /> 新建子目录
                </button>
                <button
                  type="button"
                  className="btn"
                  onClick={() => openCreateDocDialog(albumId, "script")}
                >
                  <FileText size={14} /> 新建文本文档
                </button>
              </>
            )}
            <button type="button" className="btn btn-primary" onClick={pickFiles}>
              <ImageIcon size={14} /> 导入图片
            </button>
          </div>
        </div>
      ) : (
        <div className="wb-icons-scroll">
          <div className={`wb-icons-grid size-${iconSize}`}>
            {childAlbums.map((sub) => {
              const isComic = isComicProjectAlbum(sub);
              const metaBits = [
                sub.childCount ? `${sub.childCount} 目录` : "",
                sub.count ? `${sub.count} 图` : "",
                sub.docCount ? `${sub.docCount} 文档` : "",
              ].filter(Boolean);
              return (
                <div
                  key={`dir:${sub.id}`}
                  role="button"
                  tabIndex={0}
                  data-folder-id={sub.id}
                  className={`wb-tile is-folder${isComic ? " is-comic" : ""}${dropFolderId === sub.id ? " is-drop" : ""}`}
                  draggable
                  onContextMenu={(e) => {
                    e.stopPropagation();
                    openFolderMenu(e);
                  }}
                  onDragStart={(e) => {
                    e.dataTransfer.setData("application/x-wb-album", sub.id);
                    e.dataTransfer.setData(
                      "application/x-wb-album-ref",
                      JSON.stringify({
                        id: sub.id,
                        name: sub.name,
                        path: getAlbumPathLabel(albums, sub.id),
                        kind: sub.kind || "",
                      }),
                    );
                    e.dataTransfer.effectAllowed = "copyMove";
                  }}
                  onDragOver={(e) => {
                    e.preventDefault();
                    if (dropFolderId !== sub.id) setDropFolderId(sub.id);
                  }}
                  onDragLeave={() => {
                    if (dropFolderId === sub.id) setDropFolderId(null);
                  }}
                  onDrop={(e) => void handleDropOnFolder(e, sub)}
                  onClick={() => selectAlbum(sub.id)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      selectAlbum(sub.id);
                    }
                  }}
                >
                  <div className="wb-tile-visual is-folder-vis">
                    {isComic ? (
                      <BookOpen className="wb-tile-big-ico comic" strokeWidth={1.5} />
                    ) : (
                      <Folder className="wb-tile-big-ico folder" strokeWidth={1.5} />
                    )}
                    {metaBits.length > 0 && (
                      <span className="wb-tile-pill">{metaBits.join(" · ")}</span>
                    )}
                    <div className="wb-tile-ops" onClick={(e) => e.stopPropagation()}>
                      <button
                        type="button"
                        title="导出此目录"
                        onClick={() => void exportCurrentFolder(sub.id)}
                      >
                        <Download size={12} />
                      </button>
                      <button
                        type="button"
                        title="重命名"
                        onClick={() => openRenameDialog(sub.id, sub.name)}
                      >
                        <Pencil size={12} />
                      </button>
                      <button
                        type="button"
                        className="del"
                        title="删除"
                        onClick={() => void deleteAlbumById(sub.id)}
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  </div>
                  <div className="wb-tile-cap" title={sub.name}>
                    {sub.name}
                  </div>
                </div>
              );
            })}

            {filteredDocs.map((doc: GalleryDoc) => {
              const snippet = doc.content.trim().slice(0, 90);
              return (
                <div
                  key={`doc:${doc.id}`}
                  role="button"
                  tabIndex={0}
                  data-doc-id={doc.id}
                  className={`wb-tile is-doc${openDocId === doc.id ? " is-active" : ""}`}
                  draggable
                  onContextMenu={(e) => {
                    e.stopPropagation();
                    openDocMenu(e);
                  }}
                  onDragStart={(e) => {
                    e.dataTransfer.setData("application/x-wb-doc", doc.id);
                    e.dataTransfer.setData(
                      "application/x-wb-doc-ref",
                      JSON.stringify({
                        id: doc.id,
                        albumId: doc.albumId,
                        name: doc.name,
                        docType: doc.docType,
                        path: getAlbumPathLabel(albums, doc.albumId),
                      }),
                    );
                    e.dataTransfer.effectAllowed = "copyMove";
                  }}
                  onClick={() => openDocById(doc.id)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      openDocById(doc.id);
                    }
                  }}
                >
                  <div className="wb-tile-visual is-doc-vis">
                    <span className={`wb-tile-doc-tag doc-${doc.docType}`}>
                      {DOC_TYPE_LABEL[doc.docType] || "文档"}
                    </span>
                    {snippet && iconSize !== "sm" ? (
                      <p className="wb-tile-doc-snippet">{snippet}</p>
                    ) : (
                      <FileCode2 className="wb-tile-big-ico doc" strokeWidth={1.5} />
                    )}
                    <div className="wb-tile-ops" onClick={(e) => e.stopPropagation()}>
                      <button
                        type="button"
                        title="打开编辑"
                        onClick={() => openDocById(doc.id)}
                      >
                        <Pencil size={12} />
                      </button>
                      <button
                        type="button"
                        className="del"
                        title="删除文档"
                        onClick={() => void deleteDocById(doc.id, doc.name, doc.albumId)}
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  </div>
                  <div className="wb-tile-cap" title={doc.name}>
                    {doc.name}
                  </div>
                </div>
              );
            })}

            {filtered.map((it, idx) => {
              const checked = selectedIds.includes(it.id);
              const renaming = renamingArtId === it.id;
              const pageTag = `P${String(idx + 1).padStart(2, "0")}`;
              return (
                <div
                  key={`art:${it.id}`}
                  role="button"
                  tabIndex={0}
                  data-art-id={it.id}
                  className={`wb-tile is-art${openId === it.id ? " is-active" : ""}${checked ? " is-checked" : ""}${dropArtId === it.id ? " is-reorder-target" : ""}`}
                  draggable={!renaming}
                  onContextMenu={(e) => {
                    e.stopPropagation();
                    openArtMenu(e);
                  }}
                  onDragStart={(e) => {
                    const moving =
                      selectedIds.includes(it.id) && selectedIds.length > 1
                        ? selectedIds
                        : [it.id];
                    setDragArtIds(moving);
                    e.dataTransfer.setData("application/x-wb-artwork", it.id);
                    e.dataTransfer.setData("application/x-wb-artworks", JSON.stringify(moving));
                    const movingItems = moving
                      .map((id) => filtered.find((x) => x.id === id))
                      .filter((x): x is Artwork => Boolean(x))
                      .map((x) => ({
                        id: x.id,
                        blobHash: x.hash,
                        url: x.imageUrl || x.thumbUrl,
                        name: x.name,
                      }));
                    e.dataTransfer.setData(
                      "application/x-wb-artworks-blobs",
                      JSON.stringify(movingItems),
                    );
                    writeStudioShotDrag(e.dataTransfer, {
                      id: it.id,
                      blobHash: it.hash,
                      url: it.imageUrl || it.thumbUrl,
                      name: it.name,
                    });
                    e.dataTransfer.effectAllowed = "copyMove";
                  }}
                  onDragEnd={() => {
                    setDragArtIds([]);
                    setDropArtId(null);
                  }}
                  onDragOver={(e) => {
                    if (!dragArtIds.length || dragArtIds.includes(it.id)) return;
                    e.preventDefault();
                    if (dropArtId !== it.id) setDropArtId(it.id);
                  }}
                  onDragLeave={() => {
                    if (dropArtId === it.id) setDropArtId(null);
                  }}
                  onDrop={(e) => {
                    e.preventDefault();
                    void handleArtDropOnArt(it.id);
                  }}
                  onClick={(e) => handleArtClick(it, e)}
                  onKeyDown={(e) => {
                    if (e.target !== e.currentTarget) return;
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      openItemById(it.id);
                    }
                  }}
                >
                  <div className="wb-tile-visual is-art-vis">
                    <img
                      className="wb-tile-img"
                      src={iconSize === "xl" ? it.imageUrl : it.thumbUrl || it.imageUrl}
                      alt={it.name}
                      loading="lazy"
                    />
                    <span className="wb-tile-page">{pageTag}</span>
                    <label
                      className={`wb-tile-check${checked ? " on" : ""}`}
                      onClick={(e) => e.stopPropagation()}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleSelected(it.id)}
                        aria-label={`选择 ${it.name}`}
                      />
                    </label>
                    <div className="wb-tile-ops" onClick={(e) => e.stopPropagation()}>
                      <button
                        type="button"
                        title="重命名图片"
                        onClick={() => startRenameArt(it)}
                      >
                        <Pencil size={12} />
                      </button>
                      <button
                        type="button"
                        className="del"
                        title="删除图片"
                        onClick={() => void deleteItemsBatch([it.id])}
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  </div>
                  {renaming ? (
                    <div className="wb-tile-rename" onClick={(e) => e.stopPropagation()}>
                      <input
                        type="text"
                        value={renameDraft}
                        autoFocus
                        onChange={(e) => setRenameDraft(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") void commitRenameArt(it);
                          if (e.key === "Escape") setRenamingArtId(null);
                        }}
                      />
                      <button type="button" onClick={() => void commitRenameArt(it)}>
                        <Check size={12} />
                      </button>
                      <button type="button" onClick={() => setRenamingArtId(null)}>
                        <X size={12} />
                      </button>
                    </div>
                  ) : (
                    <>
                      <div
                        className="wb-tile-cap"
                        title={
                          isSingle && it.artists?.[0]
                            ? `artist:${it.artists[0]} · ${it.name}`
                            : it.name
                        }
                      >
                        {isSingle && it.artists?.[0] ? `artist:${it.artists[0]}` : it.name}
                      </div>
                      {it.styleTags && it.styleTags.length > 0 && (
                        <div
                          className="wb-tile-style-tags"
                          title={
                            it.styleNote
                              ? `${it.styleTags.join(" · ")}\n${it.styleNote}`
                              : it.styleTags.join(" · ")
                          }
                        >
                          {it.styleTags.slice(0, 3).map((tag) => (
                            <span key={tag} className="style-tag">
                              {tag}
                            </span>
                          ))}
                          {it.styleTags.length > 3 && (
                            <span className="style-tag more">+{it.styleTags.length - 3}</span>
                          )}
                        </div>
                      )}
                    </>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
