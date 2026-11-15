import type { MediaArtist, MediaPost, MediaSite } from "@/data/media";
import { createTabScopedStore } from "./scoped";

/**
 * 媒体视图模式：
 * - "home": 媒体网址导航首页
 * - "feed": 作品瀑布流列表页（Danbooru Posts / AI TAG Works）
 * - "artists": 独立的 Danbooru 画师页（对应 Danbooru Artists 栏目，含画师名、作品数、别名与自动抓取的 1 张代表图）
 * - "artistDetail": Danbooru 画师详细页（展示该画师的完整信息、外链、代表图与全部作品分页网格）
 * - "postDetail": 作品完整详细页（AI TAG 作品详细页 / Danbooru 作品详细页）
 */
export type MediaMode = "home" | "feed" | "artists" | "artistDetail" | "postDetail";
export type MediaSort = "new" | "monthly" | "score" | "favcount";
export type MediaRating = "all" | "g" | "s" | "q" | "e";
export type MediaAiTypeFilter = "all" | "NAI" | "SD" | "ComfyUI";
export type MediaArtistOrder = "created_at" | "updated_at" | "post_count" | "name";

export type MediaDialogState =
  | { mode: "create" }
  | { mode: "edit"; site: MediaSite };

export type MediaState = {
  /** 当前标签页的媒体视图模式 */
  mode: MediaMode;
  /** 进入详细页前的上一级模式，用于点击「← 返回」时回到原处 */
  returnMode: "home" | "feed" | "artists" | "artistDetail";
  /** 当前选中的内置站点 ID（"danbooru" | "aitag"） */
  siteId: string;
  /** 导航首页搜索框过滤词 */
  homeFilter: string;
  /** 作品列表页搜索词（标签 / 作品 ID / 作者 / 画师） */
  query: string;
  /** AI TAG 专用：元数据咒语搜索词 */
  promptQuery: string;
  /** 作品列表当前页码（从 1 开始） */
  page: number;
  /** 作品列表排序模式 */
  sort: MediaSort;
  /** Danbooru 分级过滤 */
  rating: MediaRating;
  /** AI TAG 生成器类型过滤 */
  aiTypeFilter: MediaAiTypeFilter;
  /** 是否显示 R-18 内容 */
  showR18: boolean;

  /** Danbooru 独立画师页检索条件 */
  artistQuery: string;
  artistUrlQuery: string;
  artistOrder: MediaArtistOrder;
  artistHasTag: "" | "true" | "false";
  artistDeleted: "" | "true" | "false";
  /** 最少作品数门槛（0 表示不限；10/50/100 表示 >10 / >50 / >100） */
  artistMinPosts: number;
  /** 本地精细筛选：只看有别名 */
  artistOnlyHasAlias: boolean;
  /** 本地精细筛选：只看有关联外链 */
  artistOnlyHasUrls: boolean;
  /** 本地精细筛选：隐藏已存入单画师库 */
  artistExcludeInLib: boolean;
  artistPage: number;

  /** 当前查看的 Danbooru 画师详细页对象与作品页码 */
  activeArtist: MediaArtist | null;
  artistDetailPage: number;

  /** 当前打开的作品 ID 与缓存快照（用于进入完整详细页 postDetail） */
  selectedPostId: string | null;
  activePostSnapshot: MediaPost | null;

  /** 是否打开「本页画师抓取工作台」弹窗 */
  artistGrabOpen: boolean;
  /** 添加/编辑站点弹窗状态 */
  dialog: MediaDialogState | null;

  /** 进入某个内置站点（默认进作品页；也可指定直接进 Danbooru 独立画师页） */
  enterSite: (siteId: string, initialQuery?: string, targetMode?: "feed" | "artists") => void;
  /** 在 Danbooru 内切换「作品 (Posts)」与「画师 (Artists)」独立页 */
  switchDanbooruTab: (tab: "feed" | "artists") => void;
  /** 打开某位画师的独立画师详细页 */
  openArtistDetail: (artist: MediaArtist) => void;
  setArtistDetailPage: (page: number) => void;
  /** 打开某个作品的完整详细页 */
  openPostDetail: (post: MediaPost) => void;
  /** 从详细页返回上一级页面 */
  goBackFromDetail: () => void;
  /** 返回媒体导航首页 */
  backToHome: () => void;

  setHomeFilter: (filter: string) => void;
  setQuery: (query: string) => void;
  setPromptQuery: (promptQuery: string) => void;
  submitSearch: (query: string, promptQuery?: string) => void;
  appendSearchTag: (tag: string) => void;
  setPage: (page: number) => void;
  setSort: (sort: MediaSort) => void;
  setRating: (rating: MediaRating) => void;
  setAiTypeFilter: (aiTypeFilter: MediaAiTypeFilter) => void;
  setShowR18: (showR18: boolean) => void;

  /** Danbooru 独立画师页动作 */
  submitArtistSearch: (params: {
    name?: string;
    url?: string;
    order?: MediaArtistOrder;
    hasTag?: "" | "true" | "false";
    isDeleted?: "" | "true" | "false";
    minPosts?: number;
    onlyHasAlias?: boolean;
    onlyHasUrls?: boolean;
    excludeInLib?: boolean;
  }) => void;
  resetArtistFilters: () => void;
  setArtistPage: (page: number) => void;

  setSelectedPostId: (id: string | null) => void;
  setArtistGrabOpen: (open: boolean) => void;
  openCreateSiteDialog: () => void;
  openEditSiteDialog: (site: MediaSite) => void;
  closeSiteDialog: () => void;
};

export const MEDIA_STATE_KEY_PREFIX = "wb.mediaState";

type PersistedMediaSlice = Pick<
  MediaState,
  | "mode"
  | "returnMode"
  | "siteId"
  | "homeFilter"
  | "query"
  | "promptQuery"
  | "page"
  | "sort"
  | "rating"
  | "aiTypeFilter"
  | "showR18"
  | "artistQuery"
  | "artistUrlQuery"
  | "artistOrder"
  | "artistHasTag"
  | "artistDeleted"
  | "artistMinPosts"
  | "artistOnlyHasAlias"
  | "artistOnlyHasUrls"
  | "artistExcludeInLib"
  | "artistPage"
  | "activeArtist"
  | "artistDetailPage"
  | "selectedPostId"
  | "activePostSnapshot"
>;

function mediaStorageKey(tabId: string) {
  return `${MEDIA_STATE_KEY_PREFIX}:${tabId}`;
}

function loadMediaSlice(tabId: string): Partial<PersistedMediaSlice> {
  try {
    if (typeof localStorage === "undefined") return {};
    const raw = JSON.parse(localStorage.getItem(mediaStorageKey(tabId)) || "null") as Partial<PersistedMediaSlice> | null;
    if (!raw || typeof raw !== "object") return {};
    const out: Partial<PersistedMediaSlice> = {};
    if (
      raw.mode === "home" ||
      raw.mode === "feed" ||
      raw.mode === "artists" ||
      (raw.mode === "artistDetail" && raw.activeArtist) ||
      (raw.mode === "postDetail" && raw.activePostSnapshot)
    ) {
      out.mode = raw.mode;
    }
    if (
      raw.returnMode === "home" ||
      raw.returnMode === "feed" ||
      raw.returnMode === "artists" ||
      raw.returnMode === "artistDetail"
    ) {
      out.returnMode = raw.returnMode;
    }
    if (typeof raw.siteId === "string" && raw.siteId.trim()) out.siteId = raw.siteId.trim();
    if (typeof raw.homeFilter === "string") out.homeFilter = raw.homeFilter;
    if (typeof raw.query === "string") out.query = raw.query;
    if (typeof raw.promptQuery === "string") out.promptQuery = raw.promptQuery;
    if (typeof raw.page === "number" && Number.isFinite(raw.page) && raw.page >= 1) {
      out.page = Math.floor(raw.page);
    }
    if (raw.sort === "new" || raw.sort === "monthly" || raw.sort === "score" || raw.sort === "favcount") {
      out.sort = raw.sort;
    }
    if (raw.rating === "all" || raw.rating === "g" || raw.rating === "s" || raw.rating === "q" || raw.rating === "e") {
      out.rating = raw.rating;
    }
    if (raw.aiTypeFilter === "all" || raw.aiTypeFilter === "NAI" || raw.aiTypeFilter === "SD" || raw.aiTypeFilter === "ComfyUI") {
      out.aiTypeFilter = raw.aiTypeFilter;
    }
    if (typeof raw.showR18 === "boolean") out.showR18 = raw.showR18;
    if (typeof raw.artistQuery === "string") out.artistQuery = raw.artistQuery;
    if (typeof raw.artistUrlQuery === "string") out.artistUrlQuery = raw.artistUrlQuery;
    if (
      raw.artistOrder === "created_at" ||
      raw.artistOrder === "updated_at" ||
      raw.artistOrder === "post_count" ||
      raw.artistOrder === "name"
    ) {
      out.artistOrder = raw.artistOrder;
    }
    if (raw.artistHasTag === "" || raw.artistHasTag === "true" || raw.artistHasTag === "false") {
      out.artistHasTag = raw.artistHasTag;
    }
    if (raw.artistDeleted === "" || raw.artistDeleted === "true" || raw.artistDeleted === "false") {
      out.artistDeleted = raw.artistDeleted;
    }
    if (typeof raw.artistMinPosts === "number" && Number.isFinite(raw.artistMinPosts) && raw.artistMinPosts >= 0) {
      out.artistMinPosts = Math.floor(raw.artistMinPosts);
    }
    if (typeof raw.artistOnlyHasAlias === "boolean") out.artistOnlyHasAlias = raw.artistOnlyHasAlias;
    if (typeof raw.artistOnlyHasUrls === "boolean") out.artistOnlyHasUrls = raw.artistOnlyHasUrls;
    if (typeof raw.artistExcludeInLib === "boolean") out.artistExcludeInLib = raw.artistExcludeInLib;
    if (typeof raw.artistPage === "number" && Number.isFinite(raw.artistPage) && raw.artistPage >= 1) {
      out.artistPage = Math.floor(raw.artistPage);
    }
    if (raw.activeArtist && typeof raw.activeArtist === "object") {
      out.activeArtist = raw.activeArtist;
    }
    if (typeof raw.artistDetailPage === "number" && Number.isFinite(raw.artistDetailPage) && raw.artistDetailPage >= 1) {
      out.artistDetailPage = Math.floor(raw.artistDetailPage);
    }
    if (typeof raw.selectedPostId === "string" || raw.selectedPostId === null) {
      out.selectedPostId = raw.selectedPostId;
    }
    if (raw.activePostSnapshot && typeof raw.activePostSnapshot === "object") {
      out.activePostSnapshot = raw.activePostSnapshot;
    }
    return out;
  } catch {
    return {};
  }
}

function saveMediaSlice(tabId: string, s: MediaState) {
  try {
    if (typeof localStorage === "undefined") return;
    const slice: PersistedMediaSlice = {
      mode: s.mode,
      returnMode: s.returnMode,
      siteId: s.siteId,
      homeFilter: s.homeFilter,
      query: s.query,
      promptQuery: s.promptQuery,
      page: s.page,
      sort: s.sort,
      rating: s.rating,
      aiTypeFilter: s.aiTypeFilter,
      showR18: s.showR18,
      artistQuery: s.artistQuery,
      artistUrlQuery: s.artistUrlQuery,
      artistOrder: s.artistOrder,
      artistHasTag: s.artistHasTag,
      artistDeleted: s.artistDeleted,
      artistMinPosts: s.artistMinPosts,
      artistOnlyHasAlias: s.artistOnlyHasAlias,
      artistOnlyHasUrls: s.artistOnlyHasUrls,
      artistExcludeInLib: s.artistExcludeInLib,
      artistPage: s.artistPage,
      activeArtist: s.activeArtist,
      artistDetailPage: s.artistDetailPage,
      selectedPostId: s.selectedPostId,
      activePostSnapshot: s.activePostSnapshot,
    };
    localStorage.setItem(mediaStorageKey(tabId), JSON.stringify(slice));
  } catch {
    /* ignore */
  }
}

export const useMediaStore = createTabScopedStore<MediaState>((tabId) => (set, get) => {
  const saved = loadMediaSlice(tabId);
  const setAndPersist: typeof set = (partial, replace) => {
    (set as (p: unknown, r?: boolean) => void)(partial, replace);
    saveMediaSlice(tabId, get());
  };
  return {
  mode: saved.mode ?? "home",
  returnMode: saved.returnMode ?? "feed",
  siteId: saved.siteId ?? "danbooru",
  homeFilter: saved.homeFilter ?? "",
  query: saved.query ?? "",
  promptQuery: saved.promptQuery ?? "",
  page: saved.page ?? 1,
  sort: saved.sort ?? "new",
  rating: saved.rating ?? "all",
  aiTypeFilter: saved.aiTypeFilter ?? "all",
  showR18: saved.showR18 ?? false,

  artistQuery: saved.artistQuery ?? "",
  artistUrlQuery: saved.artistUrlQuery ?? "",
  artistOrder: saved.artistOrder ?? "created_at",
  artistHasTag: saved.artistHasTag ?? "true",
  artistDeleted: saved.artistDeleted ?? "false",
  artistMinPosts: saved.artistMinPosts ?? 0,
  artistOnlyHasAlias: saved.artistOnlyHasAlias ?? false,
  artistOnlyHasUrls: saved.artistOnlyHasUrls ?? false,
  artistExcludeInLib: saved.artistExcludeInLib ?? false,
  artistPage: saved.artistPage ?? 1,

  activeArtist: saved.activeArtist ?? null,
  artistDetailPage: saved.artistDetailPage ?? 1,

  selectedPostId: saved.selectedPostId ?? null,
  activePostSnapshot: saved.activePostSnapshot ?? null,

  artistGrabOpen: false,
  dialog: null,

  enterSite: (siteId, initialQuery, targetMode = "feed") => {
    const useMode = siteId === "danbooru" && targetMode === "artists" ? "artists" : "feed";
    const nextQuery =
      initialQuery !== undefined
        ? initialQuery.trim()
        : get().siteId === siteId
          ? get().query
          : "";
    setAndPersist({
      mode: useMode,
      returnMode: useMode,
      siteId,
      query: useMode === "feed" ? nextQuery : get().query,
      artistQuery: useMode === "artists" && initialQuery !== undefined ? initialQuery.trim() : get().artistQuery,
      promptQuery: "",
      page: 1,
      artistPage: useMode === "artists" && initialQuery !== undefined ? 1 : get().artistPage,
      sort: "new",
      selectedPostId: null,
      activePostSnapshot: null,
    });
  },

  switchDanbooruTab: (tab) => {
    setAndPersist({
      siteId: "danbooru",
      mode: tab,
      returnMode: tab,
      selectedPostId: null,
    });
  },

  openArtistDetail: (artist) => {
    const curMode = get().mode;
    setAndPersist({
      siteId: "danbooru",
      mode: "artistDetail",
      returnMode: curMode === "artists" || curMode === "feed" ? curMode : "artists",
      activeArtist: artist,
      artistDetailPage: 1,
      selectedPostId: null,
    });
  },

  setArtistDetailPage: (page) => setAndPersist({ artistDetailPage: Math.max(1, page) }),

  openPostDetail: (post) => {
    const curMode = get().mode;
    const ret =
      curMode === "feed" || curMode === "artists" || curMode === "artistDetail"
        ? curMode
        : get().returnMode;
    setAndPersist({
      siteId: post.siteId || get().siteId,
      mode: "postDetail",
      returnMode: ret,
      selectedPostId: post.id,
      activePostSnapshot: post,
    });
  },

  goBackFromDetail: () => {
    const cur = get();
    if (cur.mode === "postDetail") {
      setAndPersist({
        mode: cur.returnMode || "feed",
      });
      return;
    }
    if (cur.mode === "artistDetail") {
      setAndPersist({
        mode: "artists",
      });
      return;
    }
    setAndPersist({ mode: "home" });
  },

  backToHome: () => {
    setAndPersist({
      mode: "home",
      selectedPostId: null,
      activePostSnapshot: null,
      artistGrabOpen: false,
    });
  },

  setHomeFilter: (homeFilter) => setAndPersist({ homeFilter }),
  setQuery: (query) => setAndPersist({ query }),
  setPromptQuery: (promptQuery) => setAndPersist({ promptQuery }),
  submitSearch: (query, promptQuery) =>
    setAndPersist((s) => ({
      mode: "feed",
      returnMode: "feed",
      query: query.trim(),
      promptQuery: promptQuery !== undefined ? promptQuery.trim() : s.promptQuery,
      page: 1,
      selectedPostId: null,
    })),
  appendSearchTag: (tag) => {
    const clean = tag.trim();
    if (!clean) return;
    const cur = get().query.trim();
    const tokens = cur ? cur.split(/\s+/).filter(Boolean) : [];
    if (!tokens.includes(clean)) {
      tokens.push(clean);
    }
    setAndPersist({
      mode: "feed",
      returnMode: "feed",
      query: tokens.join(" "),
      page: 1,
      selectedPostId: null,
    });
  },
  setPage: (page) => setAndPersist({ page: Math.max(1, page), selectedPostId: null }),
  setSort: (sort) => setAndPersist({ sort, page: 1, selectedPostId: null }),
  setRating: (rating) => setAndPersist({ rating, page: 1, selectedPostId: null }),
  setAiTypeFilter: (aiTypeFilter) => setAndPersist({ aiTypeFilter, page: 1, selectedPostId: null }),
  setShowR18: (showR18) => setAndPersist({ showR18, page: 1, selectedPostId: null }),

  submitArtistSearch: (params) =>
    setAndPersist((s) => ({
      mode: "artists",
      returnMode: "artists",
      artistQuery: params.name !== undefined ? params.name.trim() : s.artistQuery,
      artistUrlQuery: params.url !== undefined ? params.url.trim() : s.artistUrlQuery,
      artistOrder: params.order !== undefined ? params.order : s.artistOrder,
      artistHasTag: params.hasTag !== undefined ? params.hasTag : s.artistHasTag,
      artistDeleted: params.isDeleted !== undefined ? params.isDeleted : s.artistDeleted,
      artistMinPosts:
        params.minPosts !== undefined ? Math.max(0, Math.floor(params.minPosts)) : s.artistMinPosts,
      artistOnlyHasAlias:
        params.onlyHasAlias !== undefined ? params.onlyHasAlias : s.artistOnlyHasAlias,
      artistOnlyHasUrls:
        params.onlyHasUrls !== undefined ? params.onlyHasUrls : s.artistOnlyHasUrls,
      artistExcludeInLib:
        params.excludeInLib !== undefined ? params.excludeInLib : s.artistExcludeInLib,
      artistPage: 1,
    })),

  resetArtistFilters: () =>
    setAndPersist({
      artistQuery: "",
      artistUrlQuery: "",
      artistOrder: "created_at",
      artistHasTag: "true",
      artistDeleted: "false",
      artistMinPosts: 0,
      artistOnlyHasAlias: false,
      artistOnlyHasUrls: false,
      artistExcludeInLib: false,
      artistPage: 1,
    }),

  setArtistPage: (artistPage) => setAndPersist({ artistPage: Math.max(1, artistPage) }),

  setSelectedPostId: (selectedPostId) => setAndPersist({ selectedPostId }),
  setArtistGrabOpen: (artistGrabOpen) => set({ artistGrabOpen }),
  openCreateSiteDialog: () => set({ dialog: { mode: "create" } }),
  openEditSiteDialog: (site) => set({ dialog: { mode: "edit", site } }),
  closeSiteDialog: () => set({ dialog: null }),
  };
});
