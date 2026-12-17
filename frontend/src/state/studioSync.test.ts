import { beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_SETTINGS } from "@/data/settings";

vi.mock("./toast", () => ({ pushToast: vi.fn() }));
vi.mock("./settingsStore", () => ({
  getSettings: () => DEFAULT_SETTINGS,
  useSettings: () => DEFAULT_SETTINGS,
}));

import type { Job } from "@/data/types";
import { runInTab } from "./scoped";
import { syncTabJobs } from "./studio";
import { useStudioStore } from "./studioStore";

function makeJob(id: string, status: Job["status"], hash?: string): Job {
  return {
    id,
    source: "studio",
    status,
    meta: {},
    createdAt: Date.now(),
    progress: { nSamples: 1, width: 832, height: 1216 },
    items:
      status === "done" && hash
        ? [{ blobHash: hash, url: `/blobs/${hash}`, thumbUrl: `/thumbs/${hash}`, width: 832, height: 1216 }]
        : [],
  };
}

describe("syncTabJobs multi-job tracking", () => {
  const tabId = "tab-agent-2x";

  beforeEach(() => {
    runInTab(tabId, () => {
      const s = useStudioStore.getState();
      s.setSession([]);
      s.setCurrentId(null);
      s.setLiveUrl("");
      s.setBusy(false, "", "");
    });
  });

  it("Agent 2x 拆分出两个并发/排队任务时，两张成图都能落入生图室（先 1 后 2）", () => {
    const j1Running = makeJob("agent-j1", "running");
    const j2Queued = makeJob("agent-j2", "queued");
    runInTab(tabId, () => syncTabJobs([j1Running, j2Queued], [j1Running, j2Queued]));

    let state = useStudioStore.forTab(tabId).getState();
    expect(state.session.filter((x) => x.pending)).toHaveLength(2);
    expect(state.studioJobId).toBe("agent-j1");

    // 第 1 张完成，第 2 张仍在生成
    const j1Done = makeJob("agent-j1", "done", "hash-1");
    const j2Running = makeJob("agent-j2", "running");
    runInTab(tabId, () => syncTabJobs([j1Done, j2Running], [j1Done, j2Running]));

    state = useStudioStore.forTab(tabId).getState();
    expect(state.session.filter((x) => !x.pending).map((x) => x.blobHash)).toEqual(["hash-1"]);
    expect(state.studioJobId).toBe("agent-j2");
    expect(state.busy).toBe(true);

    // 第 2 张完成
    const j2Done = makeJob("agent-j2", "done", "hash-2");
    runInTab(tabId, () => syncTabJobs([j1Done, j2Done], [j1Done, j2Done]));

    state = useStudioStore.forTab(tabId).getState();
    expect(state.session.filter((x) => !x.pending).map((x) => x.blobHash)).toEqual(["hash-2", "hash-1"]);
    expect(state.session.filter((x) => x.pending)).toHaveLength(0);
    expect(state.busy).toBe(false);
  });

  it("第 2 个任务先于当前 studioJobId 完成时也不会被丢弃", () => {
    const j1Running = makeJob("agent-r1", "running");
    const j2Running = makeJob("agent-r2", "running");
    runInTab(tabId, () => syncTabJobs([j1Running, j2Running], [j1Running, j2Running]));

    // j2 先完成
    const j2Done = makeJob("agent-r2", "done", "hash-r2");
    runInTab(tabId, () => syncTabJobs([j1Running, j2Done], [j1Running, j2Done]));

    let state = useStudioStore.forTab(tabId).getState();
    expect(state.session.filter((x) => !x.pending).map((x) => x.blobHash)).toEqual(["hash-r2"]);
    expect(state.busy).toBe(true);

    // j1 后完成
    const j1Done = makeJob("agent-r1", "done", "hash-r1");
    runInTab(tabId, () => syncTabJobs([j1Done, j2Done], [j1Done, j2Done]));

    state = useStudioStore.forTab(tabId).getState();
    expect(state.session.filter((x) => !x.pending).map((x) => x.blobHash)).toEqual(["hash-r1", "hash-r2"]);
    expect(state.busy).toBe(false);
  });

  it("启动快照里已有的旧完成任务不会灌入当前生图室", () => {
    const oldDone = makeJob("old-history-job", "done", "hash-old");
    runInTab(tabId, () => syncTabJobs([oldDone], [oldDone]));

    const state = useStudioStore.forTab(tabId).getState();
    expect(state.session).toHaveLength(0);
  });
});
