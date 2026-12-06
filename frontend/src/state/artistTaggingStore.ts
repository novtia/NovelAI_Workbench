import { create } from "zustand";
import { galleryApi } from "@/api";
import type { StartArtistTaggingOptions } from "@/api/gallery";
import type { ArtistTaggingStatus } from "@/data/types";

const IDLE_STATUS: ArtistTaggingStatus = {
  jobId: "",
  status: "idle",
  running: false,
  mode: "missing",
  concurrency: 10,
  total: 0,
  done: 0,
  succeeded: 0,
  failed: 0,
  inFlight: [],
  lastTaggedArtist: "",
  lastTags: [],
  model: "",
  startedAt: 0,
  finishedAt: null,
  errors: [],
};

interface ArtistTaggingStore {
  status: ArtistTaggingStatus;
  submitting: boolean;
  setStatus: (status: ArtistTaggingStatus) => void;
  refresh: () => Promise<void>;
  start: (opts?: StartArtistTaggingOptions) => Promise<ArtistTaggingStatus>;
  cancel: () => Promise<ArtistTaggingStatus>;
}

export const useArtistTaggingStore = create<ArtistTaggingStore>((set) => ({
  status: IDLE_STATUS,
  submitting: false,
  setStatus: (status) => set({ status }),
  refresh: async () => {
    try {
      const status = await galleryApi.getArtistTaggingStatus();
      set({ status });
    } catch {
      // 忽略启动早期连接未就绪的报错
    }
  },
  start: async (opts) => {
    set({ submitting: true });
    try {
      const status = await galleryApi.startArtistTagging(opts);
      set({ status });
      return status;
    } finally {
      set({ submitting: false });
    }
  },
  cancel: async () => {
    const status = await galleryApi.cancelArtistTagging();
    set({ status });
    return status;
  },
}));
