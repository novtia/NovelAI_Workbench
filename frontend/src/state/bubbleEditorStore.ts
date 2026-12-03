import { create } from "zustand";
import type { ComicBubblesProject, RenderComicBubblesResult } from "@/api/comic";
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

export const useBubbleEditorStore = create<BubbleEditorState>((set) => ({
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

/**
 * 切换到图库标签并在中间工作区打开内嵌三栏漫画气泡编辑器（不弹窗）。
 */
export function openBubbleEditorInGallery(target?: BubbleEditorTarget) {
  const tabsState = useTabs.getState();
  const activeTab = tabsState.tabs.find((t) => t.id === tabsState.activeId);
  if (activeTab?.view !== "gallery") {
    const existingGallery = tabsState.tabs.find((t) => t.view === "gallery");
    if (existingGallery) {
      tabsState.activateTab(existingGallery.id);
    } else {
      tabsState.openTab("gallery");
    }
  }

  const session = useSession.getState();
  if (target?.albumId && session.albumId !== target.albumId) {
    session.setAlbumId(target.albumId);
  } else {
    session.setOpenId(null);
    session.setOpenDocId(null);
  }

  useBubbleEditorStore.getState().setOpenTarget(target ?? null);
}
