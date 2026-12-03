import { invoke } from "@tauri-apps/api/core";

export type ComicModelStatus = {
  id: string;
  name: string;
  filename: string;
  desc: string;
  approxBytes: number;
  installed: boolean;
  sizeBytes: number;
  path: string;
};

export type ComicFontOption = {
  id: string;
  label: string;
  source: "custom" | "system";
  path: string;
};

export type ComicModelsPayload = {
  models: ComicModelStatus[];
  fonts: ComicFontOption[];
  modelsDir: string;
  fontsDir: string;
};

export function getComicModelsStatus() {
  return invoke<ComicModelsPayload>("comic_models_status");
}

export function downloadComicModel(modelId: string) {
  return invoke<ComicModelsPayload>("comic_model_download", { modelId });
}

export function deleteComicModel(modelId: string) {
  return invoke<ComicModelsPayload>("comic_model_delete", { modelId });
}

export function openComicDir(kind: "models" | "fonts") {
  return invoke<{ opened: boolean; path: string }>("comic_open_dir", { kind });
}

export type ComicBubbleStyle = "speech" | "shout" | "flash" | "monologue" | "narration";
export type ComicBubbleDirection = "auto" | "vertical" | "horizontal";

export type ComicBubbleItem = {
  x: number;
  y: number;
  width?: number | null;
  height?: number | null;
  tailX?: number | null;
  tailY?: number | null;
  style: ComicBubbleStyle;
  text: string;
  direction: ComicBubbleDirection;
  fillColor: string;
  borderColor: string;
  textColor?: string | null;
  fontSize?: number | null;
  stroke?: boolean | null;
  exactSize?: boolean | null;
};

export type DrawnBubbleInfo = {
  bbox: [number, number, number, number];
  style: string;
  direction: string;
  font_size: number;
  text: string;
};

export type ComicBubblesProject = {
  sourceBlobHash: string;
  font?: string;
  bubbles: ComicBubbleItem[];
};

export type RenderComicBubblesArgs = {
  sourceBlobHash: string;
  bubbles: ComicBubbleItem[];
  font?: string;
  saveMode?: "preview" | "save_new" | "replace";
  targetAlbumId?: string;
  replaceArtworkId?: string;
  saveName?: string;
};

export type RenderComicBubblesResult = {
  blobHash: string;
  url: string;
  width: number;
  height: number;
  drawnCount: number;
  drawn?: DrawnBubbleInfo[];
  comicBubbles: ComicBubblesProject;
  item?: Record<string, unknown>;
};

export function renderComicBubbles(args: RenderComicBubblesArgs) {
  return invoke<RenderComicBubblesResult>("comic_render_bubbles", { args });
}

export function lookupComicBubbles(artworkId?: string, blobHash?: string) {
  return invoke<{ found: boolean; comicBubbles: unknown }>("comic_lookup_bubbles", {
    artworkId: artworkId || null,
    blobHash: blobHash || null,
  });
}

const VALID_STYLES = new Set<ComicBubbleStyle>([
  "speech",
  "shout",
  "flash",
  "monologue",
  "narration",
]);
const VALID_DIRS = new Set<ComicBubbleDirection>(["auto", "vertical", "horizontal"]);

function numOrNull(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

export function normalizeComicBubbleItem(raw: unknown): ComicBubbleItem | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const x = typeof r.x === "number" && Number.isFinite(r.x) ? r.x : 0.5;
  const y = typeof r.y === "number" && Number.isFinite(r.y) ? r.y : 0.5;
  const text = typeof r.text === "string" ? r.text : "";
  const rawStyle = typeof r.style === "string" ? r.style.trim().toLowerCase() : "speech";
  const style: ComicBubbleStyle = VALID_STYLES.has(rawStyle as ComicBubbleStyle)
    ? (rawStyle as ComicBubbleStyle)
    : "speech";
  const rawDir = typeof r.direction === "string" ? r.direction.trim().toLowerCase() : "auto";
  const direction: ComicBubbleDirection = VALID_DIRS.has(rawDir as ComicBubbleDirection)
    ? (rawDir as ComicBubbleDirection)
    : "auto";
  const fillColor =
    typeof r.fillColor === "string" && r.fillColor.trim()
      ? r.fillColor.trim()
      : typeof r.fill_color === "string" && r.fill_color.trim()
        ? r.fill_color.trim()
        : "#FFFFFF";
  const borderColor =
    typeof r.borderColor === "string" && r.borderColor.trim()
      ? r.borderColor.trim()
      : typeof r.border_color === "string" && r.border_color.trim()
        ? r.border_color.trim()
        : "#111111";
  const textColor =
    typeof r.textColor === "string" && r.textColor.trim()
      ? r.textColor.trim()
      : typeof r.text_color === "string" && r.text_color.trim()
        ? r.text_color.trim()
        : null;
  return {
    x: Math.max(0.02, Math.min(0.98, x)),
    y: Math.max(0.02, Math.min(0.98, y)),
    width: numOrNull(r.width),
    height: numOrNull(r.height),
    tailX: numOrNull(r.tailX ?? r.tail_x),
    tailY: numOrNull(r.tailY ?? r.tail_y),
    style,
    text,
    direction,
    fillColor,
    borderColor,
    textColor,
    fontSize: numOrNull(r.fontSize ?? r.font_size),
    stroke: typeof r.stroke === "boolean" ? r.stroke : null,
    exactSize:
      typeof r.exactSize === "boolean"
        ? r.exactSize
        : typeof r.exact_size === "boolean"
          ? r.exact_size
          : null,
  };
}

export function parseComicBubblesProject(raw: unknown): ComicBubblesProject | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const sourceBlobHash =
    typeof r.sourceBlobHash === "string"
      ? r.sourceBlobHash.trim()
      : typeof r.source_blob_hash === "string"
        ? r.source_blob_hash.trim()
        : "";
  if (!sourceBlobHash) return null;
  const rawList = Array.isArray(r.bubbles) ? r.bubbles : [];
  const bubbles = rawList
    .map(normalizeComicBubbleItem)
    .filter((b): b is ComicBubbleItem => b !== null);
  const font = typeof r.font === "string" ? r.font.trim() : "";
  return { sourceBlobHash, font, bubbles };
}
