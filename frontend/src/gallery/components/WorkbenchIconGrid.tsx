import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent,
  type MouseEvent,
} from "react";
import {
  BookOpen,
  Check,
  ClipboardPaste,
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
  RefreshCw,
  Scissors,
  Sparkles,
  Trash2,
} from "lucide-react";
import {
  flattenAlbumTree,
  getAlbumPathLabel,
  isComicProjectAlbum,
  isSingleArtistAlbum,
  skinKeyOf,
  writeStudioShotDrag,
} from "@/data";
import type { Album, Artwork, GalleryDoc, GalleryDocType, GalleryIconSize } from "@/data/types";
import { pushToast, useCollection, useCommands, useSession, useTabs, useTestRun } from "@/state";
import { downloadArtwork } from "@/ui/DownloadMenu";
import { useContextMenu, useRegisterMenu, type MenuItem } from "@/ui/contextMenu";

/* ------------------------------------------------------------------ *
 * 文件显示：完全按文件管理器的交互来
 *  - 目录 / 文档 / 图片 是同一种「条目」，统一选择、拖拽、剪切、删除
 *  - 单击选中，双击 / Enter 打开；Ctrl 单击增减，Shift 单击连选；空白处拖动框选
 *  - 方向键移动焦点（Shift 扩选，Ctrl 只移焦点、Ctrl+Space 切换）
 *  - Ctrl+A 全选，Delete 删除，F2 重命名，Ctrl+X / Ctrl+V 剪切粘贴，
 *    Backspace / Alt+↑ 返回上级，Esc 取消选择
 * ------------------------------------------------------------------ */

type EntryKind = "dir" | "doc" | "art";
type Entry =
  | { key: string; kind: "dir"; id: string; name: string; album: Album }
  | { key: string; kind: "doc"; id: string; name: string; doc: GalleryDoc }
  | { key: string; kind: "art"; id: string; name: string; art: Artwork; page: number };

type EntryBatch = { albumIds: string[]; docIds: string[]; itemIds: string[] };
type BlankCtx = { albumId: string };
type EntryCtx = { entries: Entry[]; primary: Entry };

const ENTRIES_MIME = "application/x-wb-entries";

const ICON_SIZE_MENU: Array<{ value: GalleryIconSize; label: string }> = [
  { value: "xl", label: "超大" },
  { value: "lg", label: "大" },
  { value: "md", label: "中" },
  { value: "sm", label: "小" },
];

const DOC_TYPE_LABEL: Record<GalleryDocType, string> = {
  script: "脚本",
  storyboard: "分镜",
  character: "角色设定",
  rule: "项目规则",
  note: "笔记",
};

const KIND_UNIT: Record<EntryKind, string> = { dir: "个目录", doc: "份文档", art: "张图片" };

/** 剪切板跨目录保留（切换目录后再 Ctrl+V 粘贴）。 */
let cutBuffer: { keys: string[]; batch: EntryBatch; from: string } | null = null;

const toBatch = (list: Entry[]): EntryBatch => ({
  albumIds: list.filter((e) => e.kind === "dir").map((e) => e.id),
  docIds: list.filter((e) => e.kind === "doc").map((e) => e.id),
  itemIds: list.filter((e) => e.kind === "art").map((e) => e.id),
});

const describe = (list: Entry[]) => {
  const n = { dir: 0, doc: 0, art: 0 } as Record<EntryKind, number>;
  list.forEach((e) => (n[e.kind] += 1));
  return (["dir", "doc", "art"] as EntryKind[])
    .filter((k) => n[k])
    .map((k) => `${n[k]} ${KIND_UNIT[k]}`)
    .join("、");
};

const isTyping = (t: EventTarget | null) =>
  t instanceof HTMLElement &&
  (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName));

export function WorkbenchIconGrid() {
  const { album, albumId, albums, albumTree, childAlbums, filtered, filteredDocs, openId, openDocId } =
    useCollection();
  const {
    selectAlbum,
    openItemById,
    openDocById,
    renameItemById,
    renameAlbumById,
    saveDocById,
    reorderAlbumItems,
    moveEntriesBatch,
    deleteEntriesBatch,
    moveAlbumTo,
    moveDocTo,
    moveItemById,
    moveItemsBatch,
    exportCurrentFolder,
    exportEntriesBatch,
    pickFiles,
    generateFrom,
    copyArtists,
    copyPrompt,
  } = useCommands();
  const iconSize = useSession((s) => s.iconSize);
  const setIconSize = useSession((s) => s.setIconSize);
  const setLayoutMode = useSession((s) => s.setLayoutMode);
  const sessionSelected = useSession((s) => s.selectedItemIds);
  const setSessionSelected = useSession((s) => s.setSelectedItemIds);
  const openCreateProjectDialog = useSession((s) => s.openCreateProjectDialog);
  const openCreateSubfolderDialog = useSession((s) => s.openCreateSubfolderDialog);
  const openCreateDocDialog = useSession((s) => s.openCreateDocDialog);

  const isSingle = isSingleArtistAlbum(album);
  const { testSet, busyKeys, redrawPreset, redraw, redrawMany } = useTestRun();
  const parentId = (album?.parentId || "").trim();

  // ---- 统一条目列表（显示顺序：目录 → 文档 → 图片） ----
  const entries = useMemo<Entry[]>(
    () => [
      ...childAlbums.map((a) => ({ key: `dir:${a.id}`, kind: "dir" as const, id: a.id, name: a.name, album: a })),
      ...filteredDocs.map((d) => ({ key: `doc:${d.id}`, kind: "doc" as const, id: d.id, name: d.name, doc: d })),
      ...filtered.map((it, i) => ({
        key: `art:${it.id}`,
        kind: "art" as const,
        id: it.id,
        name: it.name,
        art: it,
        page: i + 1,
      })),
    ],
    [childAlbums, filteredDocs, filtered],
  );
  const entryMap = useMemo(() => new Map(entries.map((e) => [e.key, e])), [entries]);
  const entryIndex = useMemo(() => new Map(entries.map((e, i) => [e.key, i])), [entries]);

  // ---- 选择状态 ----
  const [rawSel, setSel] = useState<string[]>([]);
  const [focusKey, setFocusKey] = useState<string | null>(null);
  const anchorRef = useRef<string | null>(null);
  const sel = useMemo(() => rawSel.filter((k) => entryMap.has(k)), [rawSel, entryMap]);
  const selSet = useMemo(() => new Set(sel), [sel]);
  const selEntries = useMemo(() => entries.filter((e) => selSet.has(e.key)), [entries, selSet]);

  const [renaming, setRenaming] = useState<{ key: string; draft: string } | null>(null);
  const [cutKeys, setCutKeys] = useState<string[]>(() => cutBuffer?.keys ?? []);
  const cutSet = useMemo(() => new Set(cutKeys), [cutKeys]);
  const [dropFolderKey, setDropFolderKey] = useState<string | null>(null);
  const [reorderKey, setReorderKey] = useState<string | null>(null);
  const [batchTarget, setBatchTarget] = useState("");
  const dragRef = useRef<Entry[] | null>(null);

  const scrollRef = useRef<HTMLDivElement>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const [marquee, setMarquee] = useState<{ x: number; y: number; w: number; h: number } | null>(null);

  // 切目录时清空选择与重命名
  useEffect(() => {
    setSel([]);
    setFocusKey(null);
    anchorRef.current = null;
    setRenaming(null);
    setBatchTarget("");
  }, [albumId]);

  // 图片部分的选择同步到 session（检查面板 / 篮子等仍按图片 id 工作）
  const selArtIds = useMemo(() => selEntries.filter((e) => e.kind === "art").map((e) => e.id), [selEntries]);
  const selArtKey = selArtIds.join("|");
  useEffect(() => {
    const cur = useSession.getState().selectedItemIds;
    if (cur.join("|") !== selArtKey) setSessionSelected(selArtIds);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selArtKey]);
  // 外部清空了图片选择（如批量操作完成）时，本地也去掉图片
  useEffect(() => {
    if (sessionSelected.length === 0 && selArtIds.length > 0) {
      setSel((prev) => prev.filter((k) => !k.startsWith("art:")));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionSelected]);

  const flatTargets = useMemo(
    () => flattenAlbumTree(albumTree).filter(({ album: a }) => !isSingleArtistAlbum(a)),
    [albumTree],
  );

  // ---- 基本动作 ----
  const tileEl = (key: string) =>
    gridRef.current?.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`) ?? null;

  const focusEntry = useCallback((key: string | null) => {
    setFocusKey(key);
    if (!key) return;
    requestAnimationFrame(() => {
      const el = gridRef.current?.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`);
      el?.focus({ preventScroll: true });
      el?.scrollIntoView({ block: "nearest" });
    });
  }, []);

  const openEntry = (e: Entry) => {
    if (e.kind === "dir") selectAlbum(e.id);
    else if (e.kind === "doc") openDocById(e.id);
    else openItemById(e.id);
  };

  const previewIfArt = (e: Entry) => {
    if (e.kind === "art") openItemById(e.id);
  };

  const rangeKeys = (fromKey: string | null, toKey: string) => {
    const to = entryIndex.get(toKey) ?? 0;
    const from = fromKey != null && entryIndex.has(fromKey) ? entryIndex.get(fromKey)! : to;
    const [a, b] = from <= to ? [from, to] : [to, from];
    return entries.slice(a, b + 1).map((e) => e.key);
  };

  const selectAll = () => setSel(entries.map((e) => e.key));
  const clearSel = () => setSel([]);

  const startRename = (e: Entry) => {
    if (e.kind === "dir" && isSingleArtistAlbum(e.album)) {
      pushToast("系统收藏夹不可重命名", "warn");
      return;
    }
    setSel([e.key]);
    setFocusKey(e.key);
    setRenaming({ key: e.key, draft: e.name });
  };

  const commitRename = async () => {
    if (!renaming) return;
    const e = entryMap.get(renaming.key);
    const next = renaming.draft.trim();
    setRenaming(null);
    if (!e || !next || next === e.name) return;
    if (e.kind === "dir") await renameAlbumById(e.id, next);
    else if (e.kind === "doc") await saveDocById(e.id, { name: next }, e.doc.albumId);
    else await renameItemById(e.id, next, e.art.albumId);
    focusEntry(e.key);
  };

  const doDelete = async (list: Entry[]) => {
    if (!list.length) return;
    await deleteEntriesBatch(toBatch(list));
    clearSel();
  };

  const doMove = async (list: Entry[], targetId: string) => {
    if (!list.length || !targetId) return;
    if (list.some((e) => e.kind === "dir" && e.id === targetId)) {
      pushToast("不能将目录移动到自身中", "warn");
      return;
    }
    await moveEntriesBatch(toBatch(list), targetId, albumId);
    clearSel();
  };

  const doCut = (list: Entry[]) => {
    if (!list.length) return;
    cutBuffer = { keys: list.map((e) => e.key), batch: toBatch(list), from: albumId };
    setCutKeys(cutBuffer.keys);
    pushToast(`已剪切 ${describe(list)}，到目标目录按 Ctrl+V 粘贴`, "ok");
  };

  const canPaste = Boolean(cutBuffer && albumId && cutBuffer.from !== albumId);
  const doPaste = async (targetId = albumId) => {
    if (!cutBuffer || !targetId) return;
    if (cutBuffer.from === targetId) {
      pushToast("已在当前目录中", "warn");
      return;
    }
    const { batch, from } = cutBuffer;
    cutBuffer = null;
    setCutKeys([]);
    await moveEntriesBatch(batch, targetId, from);
  };

  const cancelCut = () => {
    cutBuffer = null;
    setCutKeys([]);
  };

  // ---- 鼠标：单击选中 / 双击打开 ----
  const handleTileClick = (e: Entry, ev: MouseEvent) => {
    const mod = ev.ctrlKey || ev.metaKey;
    scrollRef.current?.focus({ preventScroll: true });
    if (ev.shiftKey) {
      const range = rangeKeys(anchorRef.current, e.key);
      setSel(mod ? [...new Set([...sel, ...range])] : range);
      setFocusKey(e.key);
      return;
    }
    anchorRef.current = e.key;
    setFocusKey(e.key);
    if (mod) {
      setSel(selSet.has(e.key) ? sel.filter((k) => k !== e.key) : [...sel, e.key]);
      return;
    }
    setSel([e.key]);
    previewIfArt(e);
  };

  const handleTileDoubleClick = (e: Entry, ev: MouseEvent) => {
    if (ev.ctrlKey || ev.metaKey || ev.shiftKey) return;
    openEntry(e);
  };

  // ---- 框选 ----
  const handleBlankMouseDown = (ev: MouseEvent<HTMLDivElement>) => {
    if (ev.button !== 0) return;
    const scroller = scrollRef.current;
    if (!scroller) return;
    const target = ev.target as HTMLElement;
    if (target.closest("[data-key]")) return;
    // 点在滚动条上
    if (ev.nativeEvent.offsetX > scroller.clientWidth && target === scroller) return;
    ev.preventDefault();
    scroller.focus({ preventScroll: true });
    if (renaming) void commitRename();

    const additive = ev.ctrlKey || ev.metaKey || ev.shiftKey;
    const base = additive ? sel : [];
    if (!additive) setSel([]);

    const box = scroller.getBoundingClientRect();
    const x0 = ev.clientX - box.left + scroller.scrollLeft;
    const y0 = ev.clientY - box.top + scroller.scrollTop;
    let lastX = ev.clientX;
    let lastY = ev.clientY;
    let moved = false;
    let raf = 0;

    const update = () => {
      const b = scroller.getBoundingClientRect();
      const x1 = lastX - b.left + scroller.scrollLeft;
      const y1 = lastY - b.top + scroller.scrollTop;
      const rect = {
        x: Math.min(x0, x1),
        y: Math.min(y0, y1),
        w: Math.abs(x1 - x0),
        h: Math.abs(y1 - y0),
      };
      if (!moved && rect.w < 4 && rect.h < 4) return;
      moved = true;
      setMarquee(rect);
      const hits: string[] = [];
      gridRef.current?.querySelectorAll<HTMLElement>("[data-key]").forEach((el) => {
        const r = el.getBoundingClientRect();
        const left = r.left - b.left + scroller.scrollLeft;
        const top = r.top - b.top + scroller.scrollTop;
        if (left < rect.x + rect.w && left + r.width > rect.x && top < rect.y + rect.h && top + r.height > rect.y) {
          hits.push(el.dataset.key!);
        }
      });
      setSel(additive ? [...new Set([...base, ...hits])] : hits);
    };

    const tick = () => {
      const b = scroller.getBoundingClientRect();
      const edge = 28;
      if (lastY > b.bottom - edge) scroller.scrollTop += Math.min(24, (lastY - (b.bottom - edge)) / 2 + 4);
      else if (lastY < b.top + edge) scroller.scrollTop -= Math.min(24, (b.top + edge - lastY) / 2 + 4);
      update();
      raf = requestAnimationFrame(tick);
    };

    const onMove = (e: globalThis.MouseEvent) => {
      lastX = e.clientX;
      lastY = e.clientY;
      if (!raf) raf = requestAnimationFrame(tick);
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      if (raf) cancelAnimationFrame(raf);
      setMarquee(null);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  // ---- 键盘 ----
  const columns = () => {
    const els = gridRef.current?.querySelectorAll<HTMLElement>("[data-key]");
    if (!els || !els.length) return 1;
    const top = els[0].offsetTop;
    let n = 0;
    for (const el of els) {
      if (el.offsetTop !== top) break;
      n += 1;
    }
    return Math.max(1, n);
  };

  const handleKeyDown = (ev: KeyboardEvent<HTMLDivElement>) => {
    if (isTyping(ev.target)) return;
    const mod = ev.ctrlKey || ev.metaKey;
    const key = ev.key;

    if (mod && key.toLowerCase() === "a") {
      ev.preventDefault();
      selectAll();
      return;
    }
    if (mod && key.toLowerCase() === "x") {
      ev.preventDefault();
      doCut(selEntries);
      return;
    }
    if (mod && key.toLowerCase() === "v") {
      ev.preventDefault();
      void doPaste();
      return;
    }
    if (key === "Escape") {
      if (sel.length) clearSel();
      else if (cutKeys.length) cancelCut();
      return;
    }
    if (key === "Delete") {
      ev.preventDefault();
      void doDelete(selEntries);
      return;
    }
    if (key === "F2") {
      ev.preventDefault();
      const target = (focusKey && entryMap.get(focusKey)) || selEntries[0];
      if (target) startRename(target);
      return;
    }
    if (key === "Backspace" || (ev.altKey && key === "ArrowUp")) {
      ev.preventDefault();
      if (parentId) selectAlbum(parentId);
      return;
    }
    if (key === "Enter") {
      ev.preventDefault();
      const target = (focusKey && entryMap.get(focusKey)) || selEntries[0];
      if (target) openEntry(target);
      return;
    }
    if (key === " " && mod && focusKey) {
      ev.preventDefault();
      setSel(selSet.has(focusKey) ? sel.filter((k) => k !== focusKey) : [...sel, focusKey]);
      anchorRef.current = focusKey;
      return;
    }

    const nav: Record<string, number> = {
      ArrowLeft: -1,
      ArrowRight: 1,
      ArrowUp: -columns(),
      ArrowDown: columns(),
    };
    let nextIdx: number | null = null;
    const curIdx = focusKey != null && entryIndex.has(focusKey) ? entryIndex.get(focusKey)! : -1;
    if (key in nav) nextIdx = curIdx < 0 ? 0 : Math.min(entries.length - 1, Math.max(0, curIdx + nav[key]));
    else if (key === "Home") nextIdx = 0;
    else if (key === "End") nextIdx = entries.length - 1;
    if (nextIdx == null || !entries.length) return;
    ev.preventDefault();
    const next = entries[nextIdx];
    if (ev.shiftKey) {
      if (!anchorRef.current) anchorRef.current = focusKey ?? next.key;
      setSel(rangeKeys(anchorRef.current, next.key));
    } else if (!mod) {
      anchorRef.current = next.key;
      setSel([next.key]);
      previewIfArt(next);
    }
    focusEntry(next.key);
  };

  // ---- 拖拽 ----
  const handleDragStart = (e: Entry, ev: DragEvent) => {
    let moving: Entry[];
    if (selSet.has(e.key)) {
      moving = selEntries;
    } else {
      moving = [e];
      setSel([e.key]);
      anchorRef.current = e.key;
      setFocusKey(e.key);
    }
    dragRef.current = moving;
    const dt = ev.dataTransfer;
    const batch = toBatch(moving);
    dt.setData(ENTRIES_MIME, JSON.stringify({ ...batch, from: albumId }));

    const kinds = new Set(moving.map((m) => m.kind));
    const homo = kinds.size === 1;
    const arts = moving.filter((m): m is Extract<Entry, { kind: "art" }> => m.kind === "art");
    const dirs = moving.filter((m): m is Extract<Entry, { kind: "dir" }> => m.kind === "dir");
    const docs = moving.filter((m): m is Extract<Entry, { kind: "doc" }> => m.kind === "doc");

    if (arts.length) {
      if (homo) {
        dt.setData("application/x-wb-artwork", arts[0].id);
        dt.setData("application/x-wb-artworks", JSON.stringify(batch.itemIds));
      }
      dt.setData(
        "application/x-wb-artworks-blobs",
        JSON.stringify(
          arts.map(({ art: x }) => ({ id: x.id, blobHash: x.hash, url: x.imageUrl || x.thumbUrl, name: x.name })),
        ),
      );
      const first = arts[0].art;
      writeStudioShotDrag(dt, {
        id: first.id,
        blobHash: first.hash,
        url: first.imageUrl || first.thumbUrl,
        name: first.name,
      });
    }
    if (dirs.length === 1 && moving.length === 1) {
      const a = dirs[0].album;
      dt.setData("application/x-wb-album", a.id);
      dt.setData(
        "application/x-wb-album-ref",
        JSON.stringify({ id: a.id, name: a.name, path: getAlbumPathLabel(albums, a.id), kind: a.kind || "" }),
      );
    }
    if (docs.length === 1 && moving.length === 1) {
      const d = docs[0].doc;
      dt.setData("application/x-wb-doc", d.id);
      dt.setData(
        "application/x-wb-doc-ref",
        JSON.stringify({
          id: d.id,
          albumId: d.albumId,
          name: d.name,
          docType: d.docType,
          path: getAlbumPathLabel(albums, d.albumId),
        }),
      );
    }
    dt.effectAllowed = "copyMove";
  };

  const handleDragEnd = () => {
    dragRef.current = null;
    setDropFolderKey(null);
    setReorderKey(null);
  };

  const acceptsFolderDrop = (folder: Entry, ev: DragEvent) => {
    const moving = dragRef.current;
    if (moving) return !moving.some((m) => m.key === folder.key);
    const types = ev.dataTransfer.types;
    return types.includes(ENTRIES_MIME) || types.includes("application/x-wb-album") || types.includes("application/x-wb-doc") || types.includes("application/x-wb-artwork");
  };

  const handleDropOnFolder = async (folder: Extract<Entry, { kind: "dir" }>, ev: DragEvent) => {
    ev.preventDefault();
    ev.stopPropagation();
    setDropFolderKey(null);
    const local = dragRef.current;
    dragRef.current = null;
    if (local) {
      await doMove(local, folder.id);
      return;
    }
    const dt = ev.dataTransfer;
    const raw = dt.getData(ENTRIES_MIME);
    if (raw) {
      try {
        const b = JSON.parse(raw) as EntryBatch & { from?: string };
        await moveEntriesBatch(
          { albumIds: b.albumIds || [], docIds: b.docIds || [], itemIds: b.itemIds || [] },
          folder.id,
          b.from,
        );
        return;
      } catch {
        // fall through
      }
    }
    const rawBatch = dt.getData("application/x-wb-artworks");
    if (rawBatch) {
      try {
        const ids = JSON.parse(rawBatch) as string[];
        if (Array.isArray(ids) && ids.length > 1) {
          await moveItemsBatch(ids, folder.id);
          return;
        }
      } catch {
        // single
      }
    }
    const rawArt = dt.getData("application/x-wb-artwork");
    if (rawArt) {
      const art = filtered.find((x) => x.id === rawArt);
      if (art) await moveItemById(art, folder.id);
      return;
    }
    const rawDoc = dt.getData("application/x-wb-doc");
    if (rawDoc) {
      await moveDocTo(rawDoc, folder.id, albumId);
      return;
    }
    const rawAlbum = dt.getData("application/x-wb-album");
    if (rawAlbum && rawAlbum !== folder.id) await moveAlbumTo(rawAlbum, folder.id);
  };

  /** 只拖图片时，放到另一张图片上 = 重排顺序。 */
  const canReorderOnto = (target: Entry) => {
    const moving = dragRef.current;
    return Boolean(
      albumId &&
        target.kind === "art" &&
        moving &&
        moving.length &&
        moving.every((m) => m.kind === "art") &&
        !moving.some((m) => m.key === target.key),
    );
  };

  const handleReorderDrop = async (target: Entry) => {
    setReorderKey(null);
    const moving = dragRef.current;
    dragRef.current = null;
    if (!moving || !albumId) return;
    const allIds = filtered.map((it) => it.id);
    const movingSet = new Set(moving.map((m) => m.id));
    const ordered = allIds.filter((id) => movingSet.has(id));
    const remaining = allIds.filter((id) => !movingSet.has(id));
    const to = remaining.indexOf(target.id);
    if (to < 0) return;
    remaining.splice(to, 0, ...ordered);
    await reorderAlbumItems(albumId, remaining);
  };

  // ---- 右键菜单 ----
  const openBlankMenu = useContextMenu<BlankCtx>("gallery.workbench.blank", () => {
    if (!albumId) return false;
    if (renaming) void commitRename();
    setSel([]);
    return { albumId };
  });

  const openEntryMenu = useContextMenu<EntryCtx>("gallery.workbench.entry", (ev) => {
    const key = (ev.currentTarget as HTMLElement).dataset.key;
    const primary = key ? entryMap.get(key) : undefined;
    if (!primary) return false;
    let list: Entry[];
    if (selSet.has(primary.key)) {
      list = selEntries;
    } else {
      list = [primary];
      setSel([primary.key]);
      anchorRef.current = primary.key;
    }
    setFocusKey(primary.key);
    return { entries: list, primary };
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
            label: "文件夹",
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
          { id: "new-script", label: "脚本文档", icon: <FilePlus size={13} />, onSelect: () => openCreateDocDialog(albumId, "script") },
          { id: "new-storyboard", label: "分镜文档", icon: <FilePlus size={13} />, onSelect: () => openCreateDocDialog(albumId, "storyboard") },
          { id: "new-character", label: "角色设定文档", icon: <FilePlus size={13} />, onSelect: () => openCreateDocDialog(albumId, "character") },
          { id: "new-rule", label: "项目规则文档", icon: <FilePlus size={13} />, onSelect: () => openCreateDocDialog(albumId, "rule") },
          { id: "new-note", label: "创作笔记", icon: <FileText size={13} />, onSelect: () => openCreateDocDialog(albumId, "note") },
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
        id: "paste",
        label: "粘贴",
        hint: "Ctrl+V",
        icon: <ClipboardPaste size={14} />,
        disabled: !canPaste,
        onSelect: () => void doPaste(),
      },
      {
        id: "select-all",
        label: "全选",
        hint: "Ctrl+A",
        icon: <Check size={14} />,
        disabled: entries.length === 0,
        onSelect: selectAll,
      },
      {
        id: "parent",
        label: "返回上级",
        hint: "Backspace",
        icon: <FolderOpen size={14} />,
        disabled: !parentId,
        onSelect: () => parentId && selectAlbum(parentId),
      },
    ],
  });

  useRegisterMenu<BlankCtx>("gallery.workbench.blank", {
    id: "wb.blank.io",
    group: 3,
    order: 0,
    build: () => [
      { id: "import-images", label: "导入图片", icon: <ImageIcon size={14} />, onSelect: () => pickFiles() },
      {
        id: "export-dir",
        label: "导出当前目录到本地",
        icon: <Download size={14} />,
        onSelect: () => void exportCurrentFolder(albumId),
      },
    ],
  });

  useRegisterMenu<EntryCtx>("gallery.workbench.entry", {
    id: "wb.entry.open",
    group: 1,
    order: 0,
    build: ({ entries: list, primary }) => {
      const multi = list.length > 1;
      const items: MenuItem[] = [
        {
          id: "open",
          label: primary.kind === "dir" ? "打开" : primary.kind === "doc" ? "打开编辑" : "查看详情",
          hint: "Enter",
          icon: primary.kind === "dir" ? <FolderOpen size={14} /> : primary.kind === "doc" ? <Pencil size={14} /> : <Eye size={14} />,
          onSelect: () => openEntry(primary),
        },
      ];
      if (multi) {
        if (isSingle) {
          const arts = list.filter((e): e is Extract<Entry, { kind: "art" }> => e.kind === "art").map((e) => e.art);
          if (arts.length > 0) {
            const allMissing = Boolean(testSet) && arts.every((a) => a.albumId !== testSet!.id);
            items.push({
              id: "regen-test-batch",
              label: allMissing ? `生成 ${arts.length} 张测试图` : `重新生成 ${arts.length} 张测试图`,
              hint: redrawPreset?.name,
              icon: <RefreshCw size={14} />,
              onSelect: () => void redrawMany(arts),
            });
          }
        }
        items.push({
          id: "export-selected",
          label: `导出 ${describe(list)}`,
          icon: <Download size={14} />,
          onSelect: () => void exportEntriesBatch(toBatch(list)),
        });
        return items;
      }
      if (primary.kind === "dir") {
        items.push(
          {
            id: "open-tab",
            label: "在新标签中打开",
            icon: <LayoutGrid size={14} />,
            onSelect: () => useTabs.getState().openAlbumTab(primary.id),
          },
          {
            id: "new-sub",
            label: "在此新建文件夹",
            icon: <FolderPlus size={14} />,
            onSelect: () => openCreateSubfolderDialog(primary.id),
          },
          {
            id: "new-doc",
            label: "在此新建文档",
            icon: <FilePlus size={14} />,
            onSelect: () => openCreateDocDialog(primary.id, "script"),
          },
          {
            id: "paste-into",
            label: "粘贴到此文件夹",
            icon: <ClipboardPaste size={14} />,
            disabled: !cutBuffer || cutBuffer.batch.albumIds.includes(primary.id),
            onSelect: () => void doPaste(primary.id),
          },
          {
            id: "export",
            label: "导出到本地文件夹",
            icon: <Download size={14} />,
            onSelect: () => void exportCurrentFolder(primary.id),
          },
        );
      } else if (primary.kind === "doc") {
        const doc = primary.doc;
        items.push(
          {
            id: "copy",
            label: "复制文档全文",
            icon: <Copy size={14} />,
            onSelect: () =>
              void navigator.clipboard.writeText(doc.content || "").then(() => pushToast("已复制文档全文", "ok")),
          },
          {
            id: "export-selected",
            label: "导出到本地…",
            icon: <Download size={14} />,
            onSelect: () => void exportEntriesBatch(toBatch(list)),
          },
        );
      } else {
        const art = primary.art;
        const canRegenTest = isSingle;
        const missingInSet = Boolean(testSet && art.albumId !== testSet.id);
        const busy = canRegenTest && busyKeys.has(skinKeyOf(art));
        items.push(
          { id: "to-studio", label: "发送到生图室", icon: <Sparkles size={14} />, onSelect: () => generateFrom(art) },
          ...(canRegenTest
            ? [
                {
                  id: "regen-test",
                  label: busy ? "测试图生成中…" : missingInSet ? "生成测试图" : "重新生成测试图",
                  hint: busy ? undefined : redrawPreset?.name,
                  icon: <RefreshCw size={14} />,
                  disabled: busy,
                  onSelect: () => void redraw(art),
                } satisfies MenuItem,
              ]
            : []),
          { id: "copy-artists", label: "复制画师串", icon: <Copy size={14} />, onSelect: () => void copyArtists(art) },
          { id: "copy-prompt", label: "复制 Prompt", icon: <Copy size={14} />, onSelect: () => void copyPrompt(art) },
          {
            id: "download",
            label: "下载原图",
            icon: <Download size={14} />,
            onSelect: () => void downloadArtwork(art, "original"),
          },
          {
            id: "export-selected",
            label: "导出到本地…",
            icon: <Download size={14} />,
            onSelect: () => void exportEntriesBatch(toBatch(list)),
          },
        );
      }
      return items;
    },
  });

  useRegisterMenu<EntryCtx>("gallery.workbench.entry", {
    id: "wb.entry.org",
    group: 2,
    order: 0,
    build: ({ entries: list, primary }) => [
      {
        id: "cut",
        label: list.length > 1 ? `剪切 ${list.length} 项` : "剪切",
        hint: "Ctrl+X",
        icon: <Scissors size={14} />,
        onSelect: () => doCut(list),
      },
      {
        id: "move",
        label: list.length > 1 ? `移动 ${list.length} 项到…` : "移动到…",
        icon: <FolderInput size={14} />,
        disabled: flatTargets.length === 0,
        children: () =>
          flatTargets
            .filter(({ album: t }) => t.id !== albumId && !list.some((e) => e.kind === "dir" && e.id === t.id))
            .map(({ album: t }) => ({
              id: `move-${t.id}`,
              label: getAlbumPathLabel(albums, t.id),
              icon: isComicProjectAlbum(t) ? <BookOpen size={13} /> : <Folder size={13} />,
              onSelect: () => void doMove(list, t.id),
            })),
      },
      {
        id: "rename",
        label: "重命名",
        hint: "F2",
        icon: <Pencil size={14} />,
        disabled: list.length > 1,
        onSelect: () => startRename(primary),
      },
    ],
  });

  useRegisterMenu<EntryCtx>("gallery.workbench.entry", {
    id: "wb.entry.danger",
    group: 3,
    order: 0,
    build: ({ entries: list }) => [
      {
        id: "delete",
        label: list.length > 1 ? `删除 ${describe(list)}` : "删除",
        hint: "Delete",
        icon: <Trash2 size={14} />,
        danger: true,
        onSelect: () => void doDelete(list),
      },
    ],
  });

  // ---- 渲染 ----
  const allSelected = entries.length > 0 && sel.length === entries.length;
  const empty = entries.length === 0;

  const renderCaption = (e: Entry, text: string, title?: string) =>
    renaming?.key === e.key ? (
      <input
        className="wb-tile-rename-input"
        value={renaming.draft}
        autoFocus
        onFocus={(ev) => {
          const v = ev.currentTarget.value;
          const dot = e.kind === "art" ? v.lastIndexOf(".") : -1;
          ev.currentTarget.setSelectionRange(0, dot > 0 ? dot : v.length);
        }}
        onChange={(ev) => setRenaming({ key: e.key, draft: ev.target.value })}
        onClick={(ev) => ev.stopPropagation()}
        onDoubleClick={(ev) => ev.stopPropagation()}
        onMouseDown={(ev) => ev.stopPropagation()}
        onKeyDown={(ev) => {
          ev.stopPropagation();
          if (ev.key === "Enter") void commitRename();
          if (ev.key === "Escape") {
            setRenaming(null);
            focusEntry(e.key);
          }
        }}
        onBlur={() => void commitRename()}
      />
    ) : (
      <div className="wb-tile-cap" title={title || text}>
        {text}
      </div>
    );

  const tileProps = (e: Entry) => {
    const selected = selSet.has(e.key);
    const active =
      (e.kind === "art" && openId === e.id) || (e.kind === "doc" && openDocId === e.id);
    const cls = [
      "wb-tile",
      `is-${e.kind === "dir" ? "folder" : e.kind}`,
      selected ? "is-checked" : "",
      active && !selected ? "is-active" : "",
      focusKey === e.key ? "is-focused" : "",
      cutSet.has(e.key) ? "is-cut" : "",
      dropFolderKey === e.key ? "is-drop" : "",
      reorderKey === e.key ? "is-reorder-target" : "",
      e.kind === "dir" && isComicProjectAlbum(e.album) ? "is-comic" : "",
    ]
      .filter(Boolean)
      .join(" ");
    return {
      key: e.key,
      "data-key": e.key,
      role: "option" as const,
      "aria-selected": selected,
      tabIndex: -1,
      className: cls,
      draggable: renaming?.key !== e.key,
      onClick: (ev: MouseEvent) => handleTileClick(e, ev),
      onDoubleClick: (ev: MouseEvent) => handleTileDoubleClick(e, ev),
      onContextMenu: openEntryMenu,
      onDragStart: (ev: DragEvent) => handleDragStart(e, ev),
      onDragEnd: handleDragEnd,
      onDragOver: (ev: DragEvent) => {
        if (e.kind === "dir") {
          if (!acceptsFolderDrop(e, ev)) return;
          ev.preventDefault();
          ev.stopPropagation();
          ev.dataTransfer.dropEffect = "move";
          if (dropFolderKey !== e.key) setDropFolderKey(e.key);
        } else if (canReorderOnto(e)) {
          ev.preventDefault();
          ev.stopPropagation();
          if (reorderKey !== e.key) setReorderKey(e.key);
        }
      },
      onDragLeave: () => {
        if (dropFolderKey === e.key) setDropFolderKey(null);
        if (reorderKey === e.key) setReorderKey(null);
      },
      onDrop: (ev: DragEvent) => {
        if (e.kind === "dir") void handleDropOnFolder(e, ev);
        else if (canReorderOnto(e)) {
          ev.preventDefault();
          ev.stopPropagation();
          void handleReorderDrop(e);
        }
      },
    };
  };

  const checkbox = (e: Entry) => (
    <label
      className={`wb-tile-check${selSet.has(e.key) ? " on" : ""}`}
      onClick={(ev) => ev.stopPropagation()}
      onDoubleClick={(ev) => ev.stopPropagation()}
    >
      <input
        type="checkbox"
        checked={selSet.has(e.key)}
        onChange={() => {
          anchorRef.current = e.key;
          setFocusKey(e.key);
          setSel(selSet.has(e.key) ? sel.filter((k) => k !== e.key) : [...sel, e.key]);
        }}
        aria-label={`选择 ${e.name}`}
      />
    </label>
  );

  return (
    <div className="wb-fm-wrap">
      {sel.length > 0 && (
        <div className="wb-fm-batch">
          <label className="wb-batch-all">
            <input type="checkbox" checked={allSelected} onChange={() => (allSelected ? clearSel() : selectAll())} />
            <span>已选 {sel.length} 项{sel.length > 1 ? `（${describe(selEntries)}）` : ""}</span>
          </label>
          <select value={batchTarget} onChange={(e) => setBatchTarget(e.target.value)} aria-label="选择移动目标目录">
            <option value="">移动到…</option>
            {flatTargets
              .filter(({ album: t }) => t.id !== albumId && !selEntries.some((e) => e.kind === "dir" && e.id === t.id))
              .map(({ album: t }) => (
                <option key={t.id} value={t.id}>
                  {getAlbumPathLabel(albums, t.id)}
                </option>
              ))}
          </select>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!batchTarget}
            onClick={() => {
              if (batchTarget) void doMove(selEntries, batchTarget).then(() => setBatchTarget(""));
            }}
          >
            移动
          </button>
          {isSingle && selArtIds.length > 0 && (
            <button
              type="button"
              className="btn"
              title={redrawPreset ? `使用「${redrawPreset.name}」` : undefined}
              onClick={() => {
                const arts = selEntries
                  .filter((e): e is Extract<Entry, { kind: "art" }> => e.kind === "art")
                  .map((e) => e.art);
                if (arts.length === 1) void redraw(arts[0]);
                else if (arts.length > 1) void redrawMany(arts);
              }}
            >
              <RefreshCw size={13} /> 重新生成
            </button>
          )}
          <button type="button" className="btn" onClick={() => void exportEntriesBatch(toBatch(selEntries))}>
            <Download size={13} /> 导出
          </button>
          <button type="button" className="btn" onClick={() => doCut(selEntries)}>
            <Scissors size={13} /> 剪切
          </button>
          <button type="button" className="btn" onClick={() => void doDelete(selEntries)}>
            <Trash2 size={13} /> 删除
          </button>
          <button type="button" className="btn" onClick={clearSel}>
            取消
          </button>
        </div>
      )}

      <div
        ref={scrollRef}
        className="wb-icons-scroll"
        tabIndex={0}
        role="listbox"
        aria-multiselectable
        aria-label="文件"
        onMouseDown={handleBlankMouseDown}
        onKeyDown={handleKeyDown}
        onContextMenu={openBlankMenu}
      >
        {empty ? (
          <div className="wb-fm-empty">
            <Folder size={38} strokeWidth={1.4} />
            <p>此文件夹为空</p>
            <div className="wb-fm-empty-ops" onMouseDown={(e) => e.stopPropagation()}>
              {!isSingle && albumId && (
                <>
                  <button type="button" className="btn" onClick={() => openCreateSubfolderDialog(albumId)}>
                    <FolderPlus size={14} /> 新建文件夹
                  </button>
                  <button type="button" className="btn" onClick={() => openCreateDocDialog(albumId, "script")}>
                    <FileText size={14} /> 新建文档
                  </button>
                </>
              )}
              {canPaste && (
                <button type="button" className="btn" onClick={() => void doPaste()}>
                  <ClipboardPaste size={14} /> 粘贴
                </button>
              )}
              <button type="button" className="btn btn-primary" onClick={pickFiles}>
                <ImageIcon size={14} /> 导入图片
              </button>
            </div>
          </div>
        ) : (
          <div ref={gridRef} className={`wb-icons-grid size-${iconSize}`}>
            {entries.map((e) => {
              if (e.kind === "dir") {
                const sub = e.album;
                const isComic = isComicProjectAlbum(sub);
                const metaBits = [
                  sub.childCount ? `${sub.childCount} 目录` : "",
                  sub.count ? `${sub.count} 图` : "",
                  sub.docCount ? `${sub.docCount} 文档` : "",
                ].filter(Boolean);
                const { key, ...rest } = tileProps(e);
                return (
                  <div key={key} {...rest}>
                    <div className="wb-tile-visual is-folder-vis">
                      {isComic ? (
                        <BookOpen className="wb-tile-big-ico comic" strokeWidth={1.5} />
                      ) : (
                        <Folder className="wb-tile-big-ico folder" strokeWidth={1.5} />
                      )}
                      {metaBits.length > 0 && <span className="wb-tile-pill">{metaBits.join(" · ")}</span>}
                      {checkbox(e)}
                    </div>
                    {renderCaption(e, sub.name)}
                  </div>
                );
              }
              if (e.kind === "doc") {
                const doc = e.doc;
                const snippet = doc.content.trim().slice(0, 90);
                const { key, ...rest } = tileProps(e);
                return (
                  <div key={key} {...rest}>
                    <div className="wb-tile-visual is-doc-vis">
                      <span className={`wb-tile-doc-tag doc-${doc.docType}`}>
                        {DOC_TYPE_LABEL[doc.docType] || "文档"}
                      </span>
                      {snippet && iconSize !== "sm" ? (
                        <p className="wb-tile-doc-snippet">{snippet}</p>
                      ) : (
                        <FileCode2 className="wb-tile-big-ico doc" strokeWidth={1.5} />
                      )}
                      {checkbox(e)}
                    </div>
                    {renderCaption(e, doc.name)}
                  </div>
                );
              }
              const it = e.art;
              const pageTag = `P${String(e.page).padStart(2, "0")}`;
              const capText = isSingle && it.artists?.[0] ? `artist:${it.artists[0]}` : it.name;
              const isTestBusy = isSingle && busyKeys.has(skinKeyOf(it));
              const { key, ...rest } = tileProps(e);
              return (
                <div key={key} {...rest}>
                  <div className="wb-tile-visual is-art-vis">
                    <img
                      className="wb-tile-img"
                      src={iconSize === "xl" ? it.imageUrl : it.thumbUrl || it.imageUrl}
                      alt={it.name}
                      loading="lazy"
                      draggable={false}
                    />
                    <span className="wb-tile-page">{pageTag}</span>
                    {isTestBusy && <span className="wb-tile-busy">生成中…</span>}
                    {checkbox(e)}
                  </div>
                  {renderCaption(e, capText, isSingle && it.artists?.[0] ? `${capText} · ${it.name}` : it.name)}
                  {renaming?.key !== e.key && it.styleTags && it.styleTags.length > 0 && (
                    <div
                      className="wb-tile-style-tags"
                      title={it.styleNote ? `${it.styleTags.join(" · ")}\n${it.styleNote}` : it.styleTags.join(" · ")}
                    >
                      {it.styleTags.slice(0, 3).map((tag) => (
                        <span key={tag} className="style-tag">
                          {tag}
                        </span>
                      ))}
                      {it.styleTags.length > 3 && <span className="style-tag more">+{it.styleTags.length - 3}</span>}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
        {marquee && (
          <div
            className="wb-marquee"
            style={{ left: marquee.x, top: marquee.y, width: marquee.w, height: marquee.h }}
          />
        )}
      </div>
    </div>
  );
}
