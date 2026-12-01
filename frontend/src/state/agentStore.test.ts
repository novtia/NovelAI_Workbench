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
import { handleStudioRpc } from "./agentBridge";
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

  it("reads the user-selected studio tab even with multiple studio tabs or after switching away", async () => {
    const { openTab, activateTab } = useTabs.getState();
    const tabA = openTab("studio");
    await handleStudioRpc({ requestId: "a-1", action: "update", prompt: "prompt A" });

    const tabB = openTab("studio");
    await handleStudioRpc({ requestId: "b-1", action: "update", prompt: "prompt B" });

    // 当前选中 tabB → 读取 tabB
    const readB = await handleStudioRpc({ requestId: "get-b", action: "get" });
    expect(readB.tabId).toBe(tabB);
    expect((readB.form as { prompt: string }).prompt).toBe("prompt B");

    // 切到非生图室标签（如 gallery）→ 仍应读取最近选中的 tabB，而不是第一个 tabA
    const galleryTab = openTab("gallery");
    activateTab(galleryTab);
    const readAfterSwitch = await handleStudioRpc({ requestId: "get-recent", action: "get" });
    expect(readAfterSwitch.tabId).toBe(tabB);
    expect(readAfterSwitch.isActiveTabStudio).toBe(false);
    expect((readAfterSwitch.form as { prompt: string }).prompt).toBe("prompt B");

    // 重新选中 tabA → 读取 tabA
    activateTab(tabA);
    const readA = await handleStudioRpc({ requestId: "get-a", action: "get" });
    expect(readA.tabId).toBe(tabA);
    expect(readA.isActiveTabStudio).toBe(true);
    expect((readA.form as { prompt: string }).prompt).toBe("prompt A");
  });

  it("routes StudioWorkspace RPC by sessionId to the owning studio tab without stealing focus", async () => {
    const { openTab, activateTab } = useTabs.getState();
    const tabA = openTab("studio");
    const tabB = openTab("studio");

    // 模拟 sess-A 归属 tabA，但当前用户已切换到 tabB
    useAgentSharedStore.getState().bindSessionTab("sess-A", tabA);
    activateTab(tabB);

    await handleStudioRpc({
      requestId: "sess-upd",
      action: "update",
      sessionId: "sess-A",
      open_studio: true,
      prompt: "from session A",
    });

    // 精准写入 tabA，不覆盖 tabB，且不强行切走当前激活的 tabB
    expect(useTabs.getState().activeId).toBe(tabB);
    expect(useStudioStore.forTab(tabA).getState().form.prompt).toBe("from session A");
    expect(useStudioStore.forTab(tabB).getState().form.prompt).not.toBe("from session A");

    const readA = await handleStudioRpc({
      requestId: "sess-get",
      action: "get",
      sessionId: "sess-A",
    });
    expect(readA.tabId).toBe(tabA);
    expect(readA.isActiveTabStudio).toBe(false);
    expect((readA.form as { prompt: string }).prompt).toBe("from session A");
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
