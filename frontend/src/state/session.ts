import { galleryApi } from "@/api";
import { EMPTY_HISTORY_FILTER, type HistoryFilter } from "@/data/historyFilter";
import type { GalleryDocType, GalleryIconSize, GalleryLayoutMode, ReadingDirection } from "@/data/types";
import { createTabScopedStore, activeTab } from "./scoped";
import { tabView, useTabs, type ViewId } from "./tabs";

export type { ViewId } from "./tabs";
export type { OverlayCopy, ImportProgress } from "./uiStore";
export type AlbumDialogState = {
  mode: "create" | "createProject" | "createSubfolder" | "createDoc" | "rename";
  albumId?: string;
  parentId?: string;
  name: string;
  description?: string;
  readingDirection?: ReadingDirection;
  withTemplate?: boolean;
  docType?: GalleryDocType;
};

type Selection = { albumId: string; testSetId: string; testPresetId: string };

type SessionState = {
  view: ViewId;
  albumId: string;
  testSetId: string;
  testPresetId: string;
  /** 已从后端读到持久化的选择；在这之前不要自动选默认收藏夹，也不要写回。 */
  selectionReady: boolean;
  openId: string | null;
  openDocId: string | null;
  layoutMode: GalleryLayoutMode;
  iconSize: GalleryIconSize;
  expandedAlbums: Record<string, boolean>;
  selectedItemIds: string[];
  /** 画师串抽屉是否打开，只放内存，刷新后默认关闭。 */
  basketOpen: boolean;
  query: string;
  historyFilter: HistoryFilter;
  dialog: AlbumDialogState | null;
  setView: (view: ViewId) => void;
  setAlbumId: (id: string) => void;
  setTestSetId: (id: string) => void;
  setTestPresetId: (id: string) => void;
  hydrateSelection: (sel: Selection) => void;
  setOpenId: (id: string | null) => void;
  setOpenDocId: (id: string | null) => void;
  setLayoutMode: (mode: GalleryLayoutMode) => void;
  setIconSize: (size: GalleryIconSize) => void;
  toggleAlbumExpanded: (id: string) => void;
  setAlbumExpanded: (id: string, open: boolean) => void;
  setSelectedItemIds: (ids: string[]) => void;
  toggleSelectedItemId: (id: string) => void;
  clearSelectedItems: () => void;
  setBasketOpen: (open: boolean) => void;
  toggleBasket: () => void;
  setQuery: (query: string) => void;
  setHistoryFilter: (filter: HistoryFilter) => void;
  resetHistoryFilter: () => void;
  openCreateDialog: () => void;
  openCreateProjectDialog: () => void;
  openCreateSubfolderDialog: (parentId: string) => void;
  openCreateDocDialog: (albumId: string, docType?: GalleryDocType) => void;
  openRenameDialog: (albumId: string, name: string) => void;
  setDialogName: (name: string) => void;
  setDialogPatch: (patch: Partial<AlbumDialogState>) => void;
  closeDialog: () => void;
};

let saveChain: Promise<unknown> = Promise.resolve();
/** 最近一次读到 / 改动的图库选择；新开的标签从它起步。 */
let lastSelection: Selection | null = null;

/** 图库视图选择（收藏夹 / 测试集 / 测试生图预设）存到后端数据库，是全局参数，刷新、换浏览器都在。 */
function persistSelection(ready: boolean, albumId: string, testSetId: string, presetId: string) {
  if (!ready) return;
  lastSelection = { albumId, testSetId, testPresetId: presetId };
  saveChain = saveChain.then(() => galleryApi.putView({ albumId, testSetId, presetId })).catch(() => undefined);
}

/** 每个标签一份：当前页面、图库选择、搜索、弹窗等。 */
export const useSession = createTabScopedStore<SessionState>((tabId) => (set, get) => ({
  view: tabView(tabId),
  albumId: lastSelection?.albumId ?? "",
  testSetId: lastSelection?.testSetId ?? "",
  testPresetId: lastSelection?.testPresetId ?? "",
  selectionReady: lastSelection != null,
  openId: null,
  openDocId: null,
  layoutMode: "files",
  iconSize: "lg",
  expandedAlbums: {},
  selectedItemIds: [],
  basketOpen: false,
  query: "",
  historyFilter: EMPTY_HISTORY_FILTER,
  dialog: null,
  setView: (view) => {
    // 标签栏里的视图是唯一来源，store 里的 view 只是镜像。
    useTabs.getState().setTabView(tabId, view);
    if (tabId === activeTab() && typeof history !== "undefined") history.replaceState(null, "", `#${view}`);
    set({ view });
  },
  hydrateSelection: (sel) => {
    lastSelection = sel;
    set({ ...sel, selectionReady: true });
  },
  setAlbumId: (albumId) => {
    // 测试集选择原样保留（也一起存进数据库）：从单画师切到别的收藏夹再切回来，还是原来那个测试集。
    // 只有停在「单画师」收藏夹时它才生效，见 activeTestSetId。
    const s = get();
    set({ albumId, openId: null, openDocId: null, selectedItemIds: [] });
    persistSelection(s.selectionReady, albumId, s.testSetId, s.testPresetId);
  },
  setTestSetId: (testSetId) => {
    set({ testSetId, openId: null });
    const s = get();
    persistSelection(s.selectionReady, s.albumId, testSetId, s.testPresetId);
  },
  setTestPresetId: (testPresetId) => {
    set({ testPresetId });
    const s = get();
    persistSelection(s.selectionReady, s.albumId, s.testSetId, testPresetId);
  },
  setOpenId: (openId) => set({ openId, ...(openId ? { openDocId: null } : {}) }),
  setOpenDocId: (openDocId) => set({ openDocId, ...(openDocId ? { openId: null } : {}) }),
  setLayoutMode: (layoutMode) => set({ layoutMode }),
  setIconSize: (iconSize) => set({ iconSize }),
  toggleAlbumExpanded: (id) =>
    set((s) => ({
      expandedAlbums: {
        ...s.expandedAlbums,
        [id]: s.expandedAlbums[id] === false ? true : !(s.expandedAlbums[id] ?? true),
      },
    })),
  setAlbumExpanded: (id, open) =>
    set((s) => ({ expandedAlbums: { ...s.expandedAlbums, [id]: open } })),
  setSelectedItemIds: (selectedItemIds) => set({ selectedItemIds }),
  toggleSelectedItemId: (id) =>
    set((s) => ({
      selectedItemIds: s.selectedItemIds.includes(id)
        ? s.selectedItemIds.filter((x) => x !== id)
        : [...s.selectedItemIds, id],
    })),
  clearSelectedItems: () => set({ selectedItemIds: [] }),
  setBasketOpen: (basketOpen) => set({ basketOpen }),
  toggleBasket: () => set((s) => ({ basketOpen: !s.basketOpen })),
  setQuery: (query) => set({ query }),
  setHistoryFilter: (historyFilter) => set({ historyFilter }),
  resetHistoryFilter: () => set({ historyFilter: EMPTY_HISTORY_FILTER }),
  openCreateDialog: () => set({ dialog: { mode: "create", name: "" } }),
  openCreateProjectDialog: () =>
    set({
      dialog: {
        mode: "createProject",
        name: "",
        description: "",
        readingDirection: "rtl",
        withTemplate: true,
      },
    }),
  openCreateSubfolderDialog: (parentId) =>
    set({ dialog: { mode: "createSubfolder", parentId, name: "" } }),
  openCreateDocDialog: (albumId, docType = "script") =>
    set({ dialog: { mode: "createDoc", albumId, name: "", docType } }),
  openRenameDialog: (albumId, name) => set({ dialog: { mode: "rename", albumId, name } }),
  setDialogName: (name) => set((s) => (s.dialog ? { dialog: { ...s.dialog, name } } : s)),
  setDialogPatch: (patch) =>
    set((s) => (s.dialog ? { dialog: { ...s.dialog, ...patch } } : s)),
  closeDialog: () => set({ dialog: null }),
}));
