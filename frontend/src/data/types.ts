export type ReadingDirection = "rtl" | "ltr" | "webtoon";

export type AlbumMeta = {
  description?: string;
  readingDirection?: ReadingDirection;
  coverHash?: string;
};

export type Album = {
  id: string;
  name: string;
  parentId?: string;
  meta?: AlbumMeta;
  createdAt: number;
  order: number;
  count?: number;
  docCount?: number;
  childCount?: number;
  deleted?: boolean;
  version?: number;
  kind?: "singleArtist" | "testSet" | "comicProject";
};

export type GalleryDocType = "script" | "storyboard" | "character" | "rule" | "note";

export type GalleryDoc = {
  id: string;
  albumId: string;
  name: string;
  docType: GalleryDocType;
  content: string;
  sortOrder: number;
  createdAt: number;
  updatedAt: number;
  deleted?: boolean;
  version?: number;
};

export type GalleryLayoutMode = "files" | "reader";
export type GalleryIconSize = "xl" | "lg" | "md" | "sm";

/** 画师串面板里的一位画师：没有权重，一律按默认 1。 */
export type BasketArtist = {
  key: string;
  name: string;
  addedAt: number;
  styleTags?: string[];
  styleNote?: string;
};

export type ArtistProfile = {
  key: string;
  name: string;
  tags: string[];
  note: string;
  sourceArtworkId?: string;
  updatedAt: number;
  version?: number;
};

export type ArtistTagError = {
  artist: string;
  error: string;
};

export type ArtistTaggingStatus = {
  jobId: string;
  status: "idle" | "running" | "cancelling" | "done" | "cancelled";
  running: boolean;
  mode: string;
  concurrency: number;
  total: number;
  done: number;
  succeeded: number;
  failed: number;
  inFlight: string[];
  lastTaggedArtist: string;
  lastTags: string[];
  model: string;
  startedAt: number;
  finishedAt?: number | null;
  errors: ArtistTagError[];
};

export type Artwork = {
  id: string;
  albumId: string;
  addedAt: number;
  sortOrder?: number;
  name: string;
  mime: string;
  size: number;
  hash: string;
  thumbHash?: string;
  width?: number | null;
  height?: number | null;
  artists: string[];
  artistLine: string;
  styleTags?: string[];
  styleNote?: string;
  params: Record<string, unknown>;
  imageUrl: string;
  thumbUrl: string;
  version?: number;
};

export type GenderId = "f" | "m" | "o";

export type Character = {
  prompt: string;
  uc: string;
  x: number;
  y: number;
  gender?: GenderId;
  enabled?: boolean;
};

export type StudioForm = {
  prompt: string;
  uc: string;
  characters: Character[];
  model: string;
  /** V5 完整的力度。节约会改走蒸馏模型，精选模型忽略这个字段。 */
  effort: "high" | "medium";
  v5Mode: "anime" | "furry";
  quality: "off" | "official" | "gallery";
  width: number;
  height: number;
  sampler: string;
  noiseSchedule: string;
  steps: number;
  scale: number;
  cfgRescale: number;
  seed: number;
  nSamples: number;
  useCoords: boolean;
  straightAlpha: boolean;
  aspect: "land" | "port" | "square";
  preset: "Small" | "Normal" | "Large";
};

export type Job = {
  id: string;
  source: string;
  status: string;
  progress: { step?: number | null; steps?: number; sample?: number; nSamples?: number; text?: string; kind?: string; width?: number; height?: number; sourceHash?: string };
  items: Array<{ id?: string; blobHash?: string; url?: string; thumbUrl?: string; width?: number; height?: number }>;
  meta: Record<string, unknown>;
  error?: string | null;
  subscription?: Record<string, unknown> | null;
  client?: Record<string, unknown>;
  previewUrl?: string | null;
  createdAt: number;
};

export type LotteryControls = {
  min: number;
  max: number;
  draws: number;
  target: number;
  wmin: number;
  wmax: number;
  jitter: number;
  boost: number;
  presetId?: string;
};

export type LotteryBoard = {
  id?: string;
  albumId?: string | null;
  excluded: string[];
  pinned: string[];
  weightCaps: Record<string, number>;
  controls: LotteryControls;
  version?: number;
};

export type PoolArtist = {
  key: string;
  name: string;
  tag: string;
  weight: number;
};

export type DrawRow = {
  tags: string[];
  count: number;
  unit: number;
  weight: number;
  cents: number;
};

export type LotShot = {
  id?: string;
  blobHash?: string;
  url?: string;
  thumbUrl?: string;
  width?: number | null;
  height?: number | null;
  meta?: Record<string, unknown>;
  savedId?: string;
  albumId?: string;
};

export type DrawResult = {
  id?: string;
  outputText: string;
  artistCount: number;
  artists?: string[];
  rows?: DrawRow[];
  newCents?: number;
  targetCents?: number;
  previews?: LotShot[];
  jobId?: string;
};

export type DrawBatch = {
  id: string;
  albumId: string;
  seed: number;
  poolHash: string;
  poolRevision?: number;
  params: Record<string, unknown>;
  draws: DrawResult[];
  createdAt: number;
  deleted?: boolean;
  version?: number;
};

export type LotTriggerRect = {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
};

export type LotSave = {
  batchId: string;
  drawId: string;
  shotIndex: number;
  item: LotShot;
  left: number;
  top: number;
  trigger?: LotTriggerRect;
};

export type ParamSet = { id: string; name: string; form: StudioForm; createdAt: number };

export type TokenStatus = {
  configured: boolean;
  hint: string;
  /** 本机保存 Token 的文件路径（保存/清除后返回） */
  tokenFile?: string;
  subscription: {
    tierName?: string;
    opus?: boolean;
    usagePercent?: number | null;
    usageNegative?: boolean;
    /** 官方 Usage Boost 电池剩余比例（网页的 +N% Extra Usage）。 */
    usagePurchasedPercent?: number | null;
    anlas?: number;
    anlasFixed?: number;
    anlasPurchased?: number;
  } | null;
  error?: string;
};

export type NaiChannel = "official" | "gateway";

/** 一个 NovelAI 账号（不含明文 Token）。顺序即优先级。 */
export type NaiAccount = {
  id: string;
  name: string;
  channel: NaiChannel;
  gatewayUrl: string;
  /** 总开关：关闭后完全不参与生图 */
  enabled: boolean;
  /** 允许消耗 Opus 免费额度 */
  useFree: boolean;
  /** 允许消耗点数（Anlas） */
  usePoints: boolean;
  configured: boolean;
  hint: string;
  subscription?: TokenStatus["subscription"];
  error?: string;
};

export type NaiAccountPatch = Partial<Pick<NaiAccount, "name" | "channel" | "gatewayUrl" | "enabled" | "useFree" | "usePoints">> & { token?: string };

export type NaiAccountsData = { accounts: NaiAccount[]; file?: string };

export type StudioShot = {
  id: string;
  url: string;
  thumbUrl: string;
  blobHash?: string;
  width?: number | null;
  height?: number | null;
  name?: string;
  meta: Record<string, unknown>;
  savedId?: string;
  pending?: boolean;
  jobId?: string;
  sample?: number;
};

export type StudioImportOpts = {
  prompt: boolean;
  uc: boolean;
  chars: boolean;
  append: boolean;
  settings: boolean;
  seed: boolean;
  clean: boolean;
};

export type StudioPop = "token" | "sampler" | "gender" | "album" | "paramSet" | "download" | "enhance" | null;

export type StudioDownloadKind = "original" | "nai" | "clean";

/** 图生图底图。图片和蒙版都已经上传到后端 blob，这里只存哈希和预览地址。 */
export type I2iBase = {
  hash: string;
  url: string;
  width: number;
  height: number;
  strength: number;
  noise: number;
  /** 有蒙版就走局部重绘。 */
  maskHash?: string;
  maskUrl?: string;
  inpaintStrength: number;
};

export type EnhanceAmount = "1x" | "1.5x" | "max";

export type EnhanceOpts = {
  upscaleAmount: EnhanceAmount;
  /** 官方 Magnitude 1~5，对应一组 strength/noise。 */
  magnitude: number;
  /** Show Advanced：直接填 strength / noise。 */
  advanced: boolean;
  strength: number;
  noise: number;
};

export type EditorMode = "draw" | "mask";

export type JobKind = "generate" | "img2img" | "variation" | "infill" | "enhance" | "upscale";

/** 工具栏按钮旁边显示的 Anlas 估算（后端 /api/nai/estimate）。 */
export type AnlasEstimate = {
  generate: number;
  variation: number;
  upscale: number;
  enhance: number;
  upscaleScale: number;
  refSurcharge?: number;
  estimated: boolean;
};

export type PreciseRefType = "character&style" | "character" | "style" | "outfit";

/** 精确参考条目（图片已上传至后端 Bucket::Inputs，仅存哈希与预览地址）。 */
export type PreciseRef = {
  id: string;
  blobHash: string;
  url: string;
  width: number;
  height: number;
  type: PreciseRefType;
  /** 仅 character / character&style 生效：character 默认 false，character&style 默认 true。 */
  preferSameOutfit: boolean;
  /** V5 滑块 0..5（1.0 居中），数字输入支持负值与 >5。 */
  strength: number;
  enabled: boolean;
};