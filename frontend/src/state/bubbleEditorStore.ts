import type { ComicBubblesProject, RenderComicBubblesResult } from "@/api/comic";
import { createTabScopedStore, runInTab } from "./scoped";
import { useSession } from "./session";
import { useTabs } from "./tabs";

export interface BubbleEditorTarget {
  artworkId?: string;
  albumId?: string;
  project?: ComicBubblesProject | null;
  previewUrl?: string;
  onSaved?: (res: RenderComicBubblesResult) => void;
}

type BubbleEditorState = {
  open: boolean;
  target: BubbleEditorTarget | null;
  revision: number;
  setOpenTarget: (target: BubbleEditorTarget | null) => void;
  close: () => void;
};

/** 按标签页独立隔离的气泡编辑器状态，避免在一个窗口打开编辑器污染其他窗口。 */
export const useBubbleEditorStore = createTabScopedStore<BubbleEditorState>(() => (set) => ({
  open: false,
  target: null,
  revision: 0,
  setOpenTarget: (target) =>
    set((s) => ({
      open: true,
      target,
      revision: s.revision + 1,
    })),
  close: () => set({ open: false }),
}));

function isRegularTabView(view: string | undefined): boolean {
  return Boolean(view && view !== "album" && view !== "web");
}

/**
 * 打开内嵌三栏漫画气泡编辑器（不弹窗）：
 * 1. 优先在当前标签页内原地切到 `gallery` 视图并打开（保留当前标签页独立的 Agent 面板与上下文，绝不跳去别的窗口）；
 * 2. 仅当当前标签页是无法原地切换视图的锁定特殊标签（`album` 详情页 / `web` 网页标签）时，
 *    才回退到已有 `gallery` 标签或新开一个 `gallery` 标签。
 */
export function openBubbleEditorInGallery(target?: BubbleEditorTarget) {
  const tabsState = useTabs.getState();
  const activeTab = tabsState.tabs.find((t) => t.id === tabsState.activeId);
  let targetTabId: string;

  if (activeTab && isRegularTabView(activeTab.view)) {
    targetTabId = activeTab.id;
    if (activeTab.view !== "gallery") {
      useSession.forTab(targetTabId).getState().setView("gallery");
    }
  } else {
    const existingGallery = tabsState.tabs.find((t) => t.view === "gallery");
    if (existingGallery) {
      tabsState.activateTab(existingGallery.id);
      targetTabId = existingGallery.id;
    } else {
      targetTabId = tabsState.openTab("gallery");
    }
  }

  runInTab(targetTabId, () => {
    const session = useSession.getState();
    if (target?.albumId && session.albumId !== target.albumId) {
      session.setAlbumId(target.albumId);
    } else {
      session.setOpenId(null);
      session.setOpenDocId(null);
    }
    useBubbleEditorStore.getState().setOpenTarget(target ?? null);
  });
}
