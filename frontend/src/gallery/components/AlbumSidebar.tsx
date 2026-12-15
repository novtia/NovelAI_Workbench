import { useMemo, useState, type DragEvent } from "react";
import {
  BookOpen,
  ChevronDown,
  ChevronRight,
  Download,
  FilePlus,
  Folder,
  FolderOpen,
  FolderPlus,
  Plus,
  Sparkles,
} from "lucide-react";
import {
  getAlbumPathLabel,
  isComicProjectAlbum,
  isSingleArtistAlbum,
  type Album,
  type AlbumTreeNode,
} from "@/data";
import { useCommands, useCollection, useSession, useTabs } from "@/state";
import { IconImage, IconPencil, IconTrash } from "@/generation/components/icons";
import { useContextMenu, useRegisterMenu } from "@/ui/contextMenu";

type AlbumMenuCtx = { album: Album };

export function AlbumSidebar() {
  const { albums, album, albumId, albumTree, items, totalCount } = useCollection();
  const {
    selectAlbum,
    deleteAlbumById,
    moveAlbumTo,
    moveItemById,
    moveItemsBatch,
    moveDocTo,
    updateAlbumMetaById,
    exportCurrentFolder,
    moveEntriesBatch,
  } = useCommands();
  const expandedAlbums = useSession((s) => s.expandedAlbums);
  const toggleAlbumExpanded = useSession((s) => s.toggleAlbumExpanded);
  const openCreateDialog = useSession((s) => s.openCreateDialog);
  const openCreateProjectDialog = useSession((s) => s.openCreateProjectDialog);
  const openCreateSubfolderDialog = useSession((s) => s.openCreateSubfolderDialog);
  const openCreateDocDialog = useSession((s) => s.openCreateDocDialog);
  const openRenameDialog = useSession((s) => s.openRenameDialog);
  const single = isSingleArtistAlbum(album);
  const [dropTargetId, setDropTargetId] = useState<string | null>(null);

  const { comicRoots, normalRoots } = useMemo(() => {
    const comic: AlbumTreeNode[] = [];
    const normal: AlbumTreeNode[] = [];
    for (const node of albumTree) {
      if (isComicProjectAlbum(node.album)) comic.push(node);
      else normal.push(node);
    }
    return { comicRoots: comic, normalRoots: normal };
  }, [albumTree]);

  const openAlbumMenu = useContextMenu<AlbumMenuCtx>("gallery.album", (e) => {
    const id = (e.currentTarget as HTMLElement).dataset.albumId;
    const target = albums.find((a) => a.id === id);
    return target ? { album: target } : false;
  });

  useRegisterMenu<AlbumMenuCtx>("gallery.album", {
    id: "gallery.album.open",
    group: 1,
    order: 0,
    build: ({ album: target }) => {
      const locked = isSingleArtistAlbum(target);
      const isRoot = !(target.parentId || "").trim();
      const isComic = isComicProjectAlbum(target);
      return [
        {
          id: "detail",
          label: "收藏夹详细页",
          icon: <IconImage />,
          onSelect: () => useTabs.getState().openAlbumTab(target.id),
        },
        {
          id: "new-subfolder",
          label: "新建子目录",
          icon: <FolderPlus size={14} />,
          disabled: locked,
          onSelect: () => openCreateSubfolderDialog(target.id),
        },
        {
          id: "new-doc",
          label: "新建文本文档",
          icon: <FilePlus size={14} />,
          disabled: locked,
          onSelect: () => openCreateDocDialog(target.id, "script"),
        },
        {
          id: "toggle-comic",
          label: isComic ? "取消漫画项目标记" : "设为漫画项目",
          icon: <BookOpen size={14} />,
          disabled: locked || !isRoot,
          onSelect: () =>
            void updateAlbumMetaById(target.id, isComic ? "" : "comicProject", target.meta),
        },
        {
          id: "export",
          label: "导出到本地文件夹",
          icon: <Download size={14} />,
          onSelect: () => void exportCurrentFolder(target.id),
        },
        {
          id: "rename",
          label: "重命名",
          icon: <IconPencil />,
          disabled: locked,
          onSelect: () => openRenameDialog(target.id, target.name),
        },
      ];
    },
  });

  useRegisterMenu<AlbumMenuCtx>("gallery.album", {
    id: "gallery.album.delete",
    group: 2,
    order: 0,
    build: ({ album: target }) => {
      const isRoot = !(target.parentId || "").trim();
      const rootCount = albums.filter((a) => !(a.parentId || "").trim()).length;
      return [
        {
          id: "delete",
          label: "删除",
          icon: <IconTrash />,
          danger: true,
          disabled: isSingleArtistAlbum(target) || (isRoot && rootCount <= 1),
          onSelect: () => void deleteAlbumById(target.id),
        },
      ];
    },
  });

  const handleDropOnNode = async (e: DragEvent, target: Album) => {
    e.preventDefault();
    e.stopPropagation();
    setDropTargetId(null);
    if (isSingleArtistAlbum(target)) return;
    const rawEntries = e.dataTransfer.getData("application/x-wb-entries");
    if (rawEntries) {
      try {
        const b = JSON.parse(rawEntries) as {
          albumIds: string[];
          docIds: string[];
          itemIds: string[];
          from?: string;
        };
        await moveEntriesBatch(
          { albumIds: b.albumIds || [], docIds: b.docIds || [], itemIds: b.itemIds || [] },
          target.id,
          b.from,
        );
        return;
      } catch {
        // fall through to legacy payloads
      }
    }
    const rawBatch = e.dataTransfer.getData("application/x-wb-artworks");
    if (rawBatch) {
      try {
        const ids = JSON.parse(rawBatch) as string[];
        if (Array.isArray(ids) && ids.length > 1) {
          await moveItemsBatch(ids, target.id);
          return;
        }
      } catch {
        // fallback to single artwork
      }
    }
    const rawArt = e.dataTransfer.getData("application/x-wb-artwork");
    if (rawArt) {
      const art = items.find((x) => x.id === rawArt);
      if (art) await moveItemById(art, target.id);
      return;
    }
    const rawDoc = e.dataTransfer.getData("application/x-wb-doc");
    if (rawDoc) {
      await moveDocTo(rawDoc, target.id, albumId);
      return;
    }
    const rawAlbum = e.dataTransfer.getData("application/x-wb-album");
    if (rawAlbum && rawAlbum !== target.id) {
      await moveAlbumTo(rawAlbum, target.id);
    }
  };

  const renderNode = (node: AlbumTreeNode) => {
    const a = node.album;
    const active = a.id === albumId;
    const locked = isSingleArtistAlbum(a);
    const isComic = isComicProjectAlbum(a);
    const hasChildren = node.children.length > 0;
    const expanded = expandedAlbums[a.id] ?? true;

    return (
      <div key={a.id} className="wb-branch">
        <div
          role="button"
          tabIndex={0}
          data-album-id={a.id}
          className={`wb-node${active ? " is-active" : ""}${isComic ? " is-comic" : ""}${locked ? " is-single" : ""}${dropTargetId === a.id ? " is-drop" : ""}`}
          draggable={!locked}
          onDragStart={(e) => {
            if (locked) return;
            e.dataTransfer.setData("application/x-wb-album", a.id);
            e.dataTransfer.setData(
              "application/x-wb-album-ref",
              JSON.stringify({
                id: a.id,
                name: a.name,
                path: getAlbumPathLabel(albums, a.id),
                kind: a.kind || "",
              }),
            );
            e.dataTransfer.effectAllowed = "copyMove";
          }}
          onDragOver={(e) => {
            if (locked) return;
            e.preventDefault();
            if (dropTargetId !== a.id) setDropTargetId(a.id);
          }}
          onDragLeave={() => {
            if (dropTargetId === a.id) setDropTargetId(null);
          }}
          onDrop={(e) => void handleDropOnNode(e, a)}
          onContextMenu={openAlbumMenu}
          onClick={() => selectAlbum(a.id)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              selectAlbum(a.id);
            }
          }}
        >
          <span
            className={`wb-caret${hasChildren ? "" : " is-leaf"}`}
            onClick={(e) => {
              if (!hasChildren) return;
              e.stopPropagation();
              toggleAlbumExpanded(a.id);
            }}
          >
            {hasChildren ? expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} /> : null}
          </span>
          <span className="wb-node-ico">
            {isComic ? (
              <BookOpen size={14} />
            ) : locked ? (
              <Sparkles size={14} />
            ) : hasChildren && expanded ? (
              <FolderOpen size={14} />
            ) : (
              <Folder size={14} />
            )}
          </span>
          <span className="wb-node-name" title={a.name}>
            {a.name}
          </span>
          <span
            className="wb-node-count"
            title={hasChildren ? `本目录 ${a.count ?? 0} / 含子目录 ${node.totalImageCount}` : undefined}
          >
            {hasChildren ? node.totalImageCount : (a.count ?? 0)}
          </span>
          {!locked && (
            <span className="wb-node-ops" onClick={(e) => e.stopPropagation()}>
              <button
                type="button"
                title="新建子目录"
                aria-label="新建子目录"
                onClick={() => openCreateSubfolderDialog(a.id)}
              >
                <FolderPlus size={12} />
              </button>
              <button
                type="button"
                title="重命名"
                aria-label="重命名"
                onClick={() => openRenameDialog(a.id, a.name)}
              >
                <IconPencil />
              </button>
              <button
                type="button"
                className="del"
                title="删除"
                aria-label="删除"
                onClick={() => void deleteAlbumById(a.id)}
              >
                <IconTrash />
              </button>
            </span>
          )}
        </div>
        {hasChildren && expanded && (
          <div className="wb-children">{node.children.map(renderNode)}</div>
        )}
      </div>
    );
  };

  return (
    <aside
      className="g-side wb-side"
      onDragOver={(e) => e.preventDefault()}
      onDrop={(e) => {
        const rawAlbum = e.dataTransfer.getData("application/x-wb-album");
        if (rawAlbum) {
          e.preventDefault();
          void moveAlbumTo(rawAlbum, "");
        }
      }}
    >
      <div className="wb-side-head">
        <span className="pane-title">图库 · 项目</span>
        <span className="pane-no">卷帙</span>
      </div>

      <div className="wb-side-cta">
        <button
          type="button"
          className="wb-cta-btn is-project"
          onClick={openCreateProjectDialog}
          title="创建漫画项目（自动初始化角色设定、脚本分镜与章节子目录）"
        >
          <BookOpen size={13} />
          <span>漫画项目</span>
        </button>
        <button
          type="button"
          className="wb-cta-btn"
          onClick={openCreateDialog}
          title="新建普通收藏夹"
        >
          <Plus size={13} />
          <span>收藏夹</span>
        </button>
      </div>

      <div className="wb-side-scroll">
        <div className="wb-sec">
          <div className="wb-sec-head">
            <span>漫画项目</span>
            <button
              type="button"
              className="wb-sec-add"
              title="新建漫画项目"
              onClick={openCreateProjectDialog}
            >
              <Plus size={12} />
            </button>
          </div>
          {comicRoots.length > 0 ? (
            <div className="wb-tree">{comicRoots.map(renderNode)}</div>
          ) : (
            <button
              type="button"
              className="wb-sec-hint"
              onClick={openCreateProjectDialog}
            >
              <BookOpen size={13} />
              <span>新建第一个漫画项目…</span>
            </button>
          )}
        </div>

        <div className="wb-sec">
          <div className="wb-sec-head">
            <span>收藏夹</span>
            <button
              type="button"
              className="wb-sec-add"
              title="新建收藏夹"
              onClick={openCreateDialog}
            >
              <Plus size={12} />
            </button>
          </div>
          <div className="wb-tree">{normalRoots.map(renderNode)}</div>
        </div>
      </div>

      <div className="wb-side-foot">
        <span className="wb-side-stat">
          {albums.length} 目录 · {totalCount || items.length} 张
        </span>
        <span className="wb-side-tip">
          {single ? "单画师测试图模式" : "支持拖拽跨目录归类"}
        </span>
      </div>
    </aside>
  );
}
