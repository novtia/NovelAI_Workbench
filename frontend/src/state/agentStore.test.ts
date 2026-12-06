import { describe, expect, it, vi } from "vitest";
import { DEFAULT_SETTINGS } from "@/data/settings";

vi.mock("./toast", () => ({ pushToast: vi.fn() }));
vi.mock("./settingsStore", () => ({ getSettings: () => DEFAULT_SETTINGS }));

import {
  AGENT_TAB_STATE_PREFIX,
  applyStreamDelta,
  applyToolEvent,
  clampAgentWidth,
  useAgentSharedStore,
  useAgentStore,
} from "./agentStore";
import { applyStudioSnapshot, captureStudioSnapshot, handleStudioRpc } from "./agentBridge";
import { useStudioStore } from "./studioStore";
import { useTabs } from "./tabs";

describe("agentStore helpers", () => {
  it("clamps agent panel width within bounds and viewport budget", () => {
    expect(clampAgentWidth(100, 1480)).toBe(320);
    expect(clampAgentWidth(999, 1480)).toBe(680);
    expect(clampAgentWidth(600, 960)).toBe(440);
  });

  it("merges text and thinking deltas while keeping thinking ahead of text in segment", () => {
    let blocks = applyStreamDelta([], "你好", null);
    blocks = applyStreamDelta(blocks, "世界", null);
    expect(blocks).toEqual([{ type: "text", content: "你好世界" }]);

    blocks = applyStreamDelta(blocks, null, "先思考");
    expect(blocks[0].type).toBe("thinking");
    expect(blocks[1]).toEqual({ type: "text", content: "你好世界" });

    blocks = applyToolEvent(blocks, {
      kind: "use",
      id: "call-1",
      tool: "ArtistBasket",
      input: { action: "get" },
    });
    expect(blocks[2]).toMatchObject({ type: "tool_use", id: "call-1", status: "pending" });

    blocks = applyToolEvent(blocks, {
      kind: "result",
      id: "call-1",
      tool: "ArtistBasket",
      output: { count: 2 },
      isError: false,
    });
    expect(blocks[2]).toMatchObject({ type: "tool_use", status: "success", output: { count: 2 } });
  });
});

describe("StudioWorkspace RPC bridge", () => {
  it("switches active regular tab to studio in-place on update without opening a new tab", async () => {
    const beforeCount = useTabs.getState().tabs.length;
    const beforeActiveId = useTabs.getState().activeId;
    const res = await handleStudioRpc({
      requestId: "req-1",
      action: "update",
      open_studio: true,
      prompt: "1girl, ink wash background",
      uc: "lowres",
      characters: [{ prompt: "white hair, red eyes", x: 0.3, y: 0.5, gender: "f" }],
    });
    expect(res.updated).toBe(true);
    const tabId = String(res.tabId);
    expect(useTabs.getState().tabs.length).toBe(beforeCount);
    expect(tabId).toBe(beforeActiveId);
    expect(useTabs.getState().tabs.some((t) => t.id === tabId && t.view === "studio")).toBe(true);
    const form = useStudioStore.forTab(tabId).getState().form;
    expect(form.prompt).toBe("1girl, ink wash background");
    expect(form.uc).toBe("lowres");
    expect(form.characters).toHaveLength(1);
    expect(form.characters[0].prompt).toBe("white hair, red eyes");

    const readBack = await handleStudioRpc({ requestId: "req-2", action: "get" });
    expect(readBack.hasOpenStudioTab).toBe(true);
    expect(readBack.tabId).toBe(tabId);
    expect(readBack.isActiveTabStudio).toBe(true);
  });

  it("isolates each tab's studio form and never falls back across tabs when switching views", async () => {
    const { openTab, activateTab } = useTabs.getState();
    const tabA = openTab("studio");
    await handleStudioRpc({ requestId: "a-1", action: "update", prompt: "prompt A" });

    const tabB = openTab("studio");
    await handleStudioRpc({ requestId: "b-1", action: "update", prompt: "prompt B" });

    // 当前选中 tabB → 读取 tabB
    const readB = await handleStudioRpc({ requestId: "get-b", action: "get" });
    expect(readB.tabId).toBe(tabB);
    expect((readB.form as { prompt: string }).prompt).toBe("prompt B");

    // 切到独立的 gallery 标签（第 2 标签）→ 只能读该标签自身表单，绝不能跨标签去读 tabB
    const galleryTab = openTab("gallery");
    activateTab(galleryTab);
    const readGallery = await handleStudioRpc({ requestId: "get-gallery", action: "get" });
    expect(readGallery.tabId).toBe(galleryTab);
    expect(readGallery.isActiveTabStudio).toBe(false);
    expect((readGallery.form as { prompt: string }).prompt).not.toBe("prompt B");

    // 重新选中 tabA → 读取 tabA
    activateTab(tabA);
    const readA = await handleStudioRpc({ requestId: "get-a", action: "get" });
    expect(readA.tabId).toBe(tabA);
    expect(readA.isActiveTabStudio).toBe(true);
    expect((readA.form as { prompt: string }).prompt).toBe("prompt A");
  });

  it("routes StudioWorkspace RPC by sessionId to the owning tab even when that tab is in gallery view", async () => {
    const { openTab, activateTab } = useTabs.getState();
    const galleryTab = openTab("gallery");
    const studioTab = openTab("studio");

    // 第 3 标签（生图室）写入另一套提示词
    activateTab(studioTab);
    await handleStudioRpc({
      requestId: "studio-upd",
      action: "update",
      prompt: "from tab 3 studio",
    });

    // sess-2 归属第 2 标签（当前是 gallery 视图）
    useAgentSharedStore.getState().bindSessionTab("sess-2", galleryTab);
    useStudioStore.forTab(galleryTab).getState().patchForm({ prompt: "from tab 2 own studio" });

    // 无论当前停留在第 2 标签还是第 3 标签，sess-2 都只能读到第 2 标签自身，绝不跨到第 3 标签
    const readFromTab3 = await handleStudioRpc({
      requestId: "sess-get-1",
      action: "get",
      sessionId: "sess-2",
    });
    expect(readFromTab3.tabId).toBe(galleryTab);
    expect(readFromTab3.isActiveTabStudio).toBe(false);
    expect((readFromTab3.form as { prompt: string }).prompt).toBe("from tab 2 own studio");

    activateTab(galleryTab);
    const readFromTab2 = await handleStudioRpc({
      requestId: "sess-get-2",
      action: "get",
      sessionId: "sess-2",
    });
    expect(readFromTab2.tabId).toBe(galleryTab);
    expect((readFromTab2.form as { prompt: string }).prompt).toBe("from tab 2 own studio");
  });

  it("returns previousForm on studio update and restores it via applyStudioSnapshot", async () => {
    const { openTab, activateTab } = useTabs.getState();
    const tab = openTab("studio");
    activateTab(tab);

    await handleStudioRpc({ requestId: "snap-1", action: "update", prompt: "before prompt" });
    const snapBefore = captureStudioSnapshot(tab);
    expect(snapBefore?.form.prompt).toBe("before prompt");

    const upd = await handleStudioRpc({
      requestId: "snap-2",
      action: "update",
      prompt: "after prompt",
    });
    expect((upd.previousForm as { prompt: string }).prompt).toBe("before prompt");
    expect((upd.form as { prompt: string }).prompt).toBe("after prompt");
    expect(useStudioStore.forTab(tab).getState().form.prompt).toBe("after prompt");

    const ok = applyStudioSnapshot({ tabId: tab, form: upd.previousForm });
    expect(ok).toBe(true);
    expect(useStudioStore.forTab(tab).getState().form.prompt).toBe("before prompt");
  });
});

describe("per-tab AgentPanel store isolation", () => {
  it("isolates panelOpen, panelWidth, and draftText per tab and cleans up on closeTab", () => {
    const { openTab, activateTab, closeTab } = useTabs.getState();
    const tab1 = openTab("gallery");
    const tab2 = openTab("studio");

    activateTab(tab1);
    useAgentStore.getState().setPanelOpen(true);
    useAgentStore.getState().setPanelWidth(520);
    useAgentStore.getState().setDraftText("draft in tab 1");
    useAgentSharedStore.getState().bindSessionTab("sess-tab1", tab1);

    activateTab(tab2);
    expect(useAgentStore.getState().panelOpen).toBe(false);
    expect(useAgentStore.getState().draftText).toBe("");

    useAgentStore.getState().setPanelOpen(true);
    useAgentStore.getState().setPanelWidth(360);
    useAgentStore.getState().setDraftText("draft in tab 2");

    // 切回 tab1，状态完全独立保留
    activateTab(tab1);
    expect(useAgentStore.getState().panelOpen).toBe(true);
    expect(useAgentStore.getState().panelWidth).toBe(520);
    expect(useAgentStore.getState().draftText).toBe("draft in tab 1");

    // 关闭 tab1 后清理对应 localStorage 与 sessionTabMap
    const key1 = `${AGENT_TAB_STATE_PREFIX}:${tab1}`;
    if (typeof localStorage !== "undefined") {
      expect(localStorage.getItem(key1)).not.toBeNull();
    }
    closeTab(tab1);
    if (typeof localStorage !== "undefined") {
      expect(localStorage.getItem(key1)).toBeNull();
    }
    expect(useAgentSharedStore.getState().sessionTabMap["sess-tab1"]).toBeUndefined();
  });
});

describe("per-tab bubbleEditorStore isolation and routing", () => {
  it("opens bubble editor in-place on current regular tab without jumping to another gallery tab", async () => {
    const { openBubbleEditorInGallery, useBubbleEditorStore } = await import("./bubbleEditorStore");
    const { openTab, activateTab, closeTab } = useTabs.getState();

    const otherGallery = openTab("gallery");
    const studioTab = openTab("studio");
    activateTab(studioTab);

    openBubbleEditorInGallery({ artworkId: "art-1" });

    // 停留在当前标签页内原地切到 gallery，绝不跳去 otherGallery 也不新开标签
    expect(useTabs.getState().activeId).toBe(studioTab);
    expect(useTabs.getState().tabs.find((t) => t.id === studioTab)?.view).toBe("gallery");
    expect(useBubbleEditorStore.forTab(studioTab).getState().open).toBe(true);
    expect(useBubbleEditorStore.forTab(studioTab).getState().target?.artworkId).toBe("art-1");
    // 另一个图库标签页完全不受污染
    expect(useBubbleEditorStore.forTab(otherGallery).getState().open).toBe(false);

    closeTab(studioTab);
    closeTab(otherGallery);
  });

  it("falls back to existing gallery tab only when current tab is a locked album/web tab", async () => {
    const { openBubbleEditorInGallery, useBubbleEditorStore } = await import("./bubbleEditorStore");
    const { openTab, openAlbumTab, closeTab } = useTabs.getState();

    const galleryTab = openTab("gallery");
    const albumTab = openAlbumTab("alb-locked");
    expect(useTabs.getState().activeId).toBe(albumTab);

    openBubbleEditorInGallery({ artworkId: "art-2" });
    const afterId = useTabs.getState().activeId;
    expect(afterId).not.toBe(albumTab);
    expect(useTabs.getState().tabs.find((t) => t.id === afterId)?.view).toBe("gallery");
    expect(useBubbleEditorStore.forTab(afterId).getState().open).toBe(true);
    expect(useBubbleEditorStore.forTab(afterId).getState().target?.artworkId).toBe("art-2");
    expect(useBubbleEditorStore.forTab(albumTab).getState().open).toBe(false);

    closeTab(albumTab);
    closeTab(galleryTab);
  });
});
