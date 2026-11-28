import { describe, expect, it, vi } from "vitest";
import { DEFAULT_SETTINGS } from "@/data/settings";

vi.mock("./toast", () => ({ pushToast: vi.fn() }));
vi.mock("./settingsStore", () => ({ getSettings: () => DEFAULT_SETTINGS }));

import { applyStreamDelta, applyToolEvent, clampAgentWidth } from "./agentStore";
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
  it("opens studio tab on update and patches prompt and characters", async () => {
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
});
