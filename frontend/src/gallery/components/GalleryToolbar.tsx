import {
  ArrowUp,
  BookOpen,
  ChevronRight,
  Download,
  FilePlus,
  FolderKanban,
  FolderPlus,
  LayoutGrid,
} from "lucide-react";
import { isComicProjectAlbum, isSingleArtistAlbum } from "@/data";
import type { GalleryIconSize } from "@/data/types";
import { useCommands, useCollection, useSession, useSettings, useSettingsStore } from "@/state";
import { IconPlus } from "@/generation/components/icons";

const ICON_SIZE_OPTIONS: Array<{ value: GalleryIconSize; label: string; title: string }> = [
  { value: "xl", label: "超大", title: "超大图标" },
  { value: "lg", label: "大", title: "大图标" },
  { value: "md", label: "中", title: "中等图标" },
  { value: "sm", label: "小", title: "小图标" },
];

export function GalleryToolbar() {
  const {
    album,
    albumId,
    breadcrumbs,
    testSet,
    items,
    filtered,
    docs,
    childAlbums,
    layoutMode,
    query,
  } = useCollection();
  const compact = useSettings((s) => s.gallery.density === "compact");
  const setQuery = useSession((s) => s.setQuery);
  const setLayoutMode = useSession((s) => s.setLayoutMode);
  const iconSize = useSession((s) => s.iconSize);
  const setIconSize = useSession((s) => s.setIconSize);
  const setSetting = useSettingsStore((s) => s.set);
  const openCreateSubfolderDialog = useSession((s) => s.openCreateSubfolderDialog);
  const openCreateDocDialog = useSession((s) => s.openCreateDocDialog);
  const toggleCompact = () => setSetting("gallery", "density", compact ? "comfortable" : "compact");
  const { pickFiles, clearCurrentAlbum, selectAlbum, exportCurrentFolder } = useCommands();

  const single = isSingleArtistAlbum(album);
  const has = items.length > 0;
  const parentId = (album?.parentId || "").trim();
  const countBits = [
    childAlbums.length ? `${childAlbums.length} 目录` : "",
    docs.length ? `${docs.length} 文档` : "",
    query.trim() ? `${filtered.length} / ${items.length} 张` : `${items.length} 张`,
  ].filter(Boolean);

  return (
    <div className={`g-toolbar wb-toolbar${single ? " has-testbar" : ""}`}>
      <div className="g-title wb-title-wrap">
        {parentId && (
          <button
            type="button"
            className="wb-up-btn"
            title="返回上级目录"
            onClick={() => selectAlbum(parentId)}
          >
            <ArrowUp size={14} />
          </button>
        )}
        <nav className="wb-crumbs" aria-label="目录路径">
          {breadcrumbs.length > 1 ? (
            breadcrumbs.map((crumb, idx) => {
              const last = idx === breadcrumbs.length - 1;
              return (
                <span key={crumb.id} className="wb-crumb-item">
                  {idx > 0 && <ChevronRight size={13} className="wb-crumb-sep" />}
                  {last ? (
                    <h2 className="album-title">
                      {testSet?.name || crumb.name}
                    </h2>
                  ) : (
                    <button
                      type="button"
                      className="wb-crumb-link"
                      onClick={() => selectAlbum(crumb.id)}
                    >
                      {crumb.name}
                    </button>
                  )}
                </span>
              );
            })
          ) : (
            <h2 className="album-title">
              {isComicProjectAlbum(album) && (
                <BookOpen size={15} className="wb-title-ico" />
              )}
              {testSet?.name || album?.name || "收藏夹"}
            </h2>
          )}
        </nav>
        <span className="count">{countBits.join(" · ")}</span>
      </div>

      <input
        className="search"
        type="search"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="筛选目录 / 文档 / 画师 / prompt…"
        autoComplete="off"
      />

      <div className="wb-seg" role="group" aria-label="视图模式">
        <button
          type="button"
          className={layoutMode === "grid" ? "active" : ""}
          title="画廊网格视图"
          onClick={() => setLayoutMode("grid")}
        >
          <LayoutGrid size={13} /> 网格
        </button>
        <button
          type="button"
          className={layoutMode === "icons" ? "active" : ""}
          title="文件管理器图标视图（支持超大/大/中/小图标切换与拖拽排序）"
          onClick={() => setLayoutMode("icons")}
        >
          <FolderKanban size={13} /> 图标
        </button>
        <button
          type="button"
          className={layoutMode === "reader" ? "active" : ""}
          title="漫画连续阅读视图"
          onClick={() => setLayoutMode("reader")}
        >
          <BookOpen size={13} /> 阅读
        </button>
      </div>

      {layoutMode === "icons" && (
        <div className="wb-seg wb-size-seg" role="group" aria-label="图标大小">
          {ICON_SIZE_OPTIONS.map((opt) => (
            <button
              key={opt.value}
              type="button"
              className={iconSize === opt.value ? "active" : ""}
              title={opt.title}
              onClick={() => setIconSize(opt.value)}
            >
              {opt.label}
            </button>
          ))}
        </div>
      )}

      {layoutMode === "grid" && (
        <button className="btn" type="button" title="切换画廊密度" onClick={toggleCompact}>
          {compact ? "舒适" : "紧凑"}
        </button>
      )}

      {!single && albumId && (
        <>
          <button
            className="btn"
            type="button"
            title="在当前目录下新建子目录"
            onClick={() => openCreateSubfolderDialog(albumId)}
          >
            <FolderPlus size={14} /> 子目录
          </button>
          <button
            className="btn"
            type="button"
            title="新建脚本 / 分镜 / 角色设定文档"
            onClick={() => openCreateDocDialog(albumId, "script")}
          >
            <FilePlus size={14} /> 文档
          </button>
        </>
      )}

      {albumId && (
        <button
          className="btn"
          type="button"
          title="按章节与页码顺序批量导出到本地文件夹"
          onClick={() => void exportCurrentFolder(albumId)}
        >
          <Download size={14} /> 导出
        </button>
      )}

      {has && (
        <button
          className="btn"
          type="button"
          title={testSet ? "清空默认集里的全部图片（测试集不受影响，但对应的画师位置会消失）" : undefined}
          onClick={() => void clearCurrentAlbum()}
        >
          清空
        </button>
      )}

      <button
        className="btn btn-primary"
        type="button"
        title={testSet ? "导入到默认集：新画师会成为新角色，所有测试集里都会多出这个位置" : undefined}
        onClick={pickFiles}
      >
        <IconPlus />
        导入图片
      </button>
    </div>
  );
}
