import { stripMutedArtists } from "./artistCards";
import { tagKey } from "./hashKey";
import { stripPromptGroups } from "./promptGroups";
import { ARTIST_RE } from "./singleArtist";

export const PNG_SIG = [137, 80, 78, 71, 13, 10, 26, 10];

export type CharCaption = {
  char_caption?: string;
  centers?: Array<{ x: number; y: number }>;
};

export type WorkbenchCharMeta = {
  prompt?: string;
  uc?: string;
  x?: number;
  y?: number;
};

export type WorkbenchMeta = {
  version?: number;
  prompt?: string;
  uc?: string;
  characters?: WorkbenchCharMeta[];
};

export type ImageMeta = {
  source: "png-text" | "stealth" | "exif" | "none";
  software: string;
  model: string;
  title: string;
  generatedAt: string;
  prompt: string;
  uc: string;
  steps: number | null;
  sampler: string;
  scale: number | null;
  seed: number | null;
  width: number | null;
  height: number | null;
  noiseSchedule: string;
  requestType: string;
  v4Prompt: { caption?: { base_caption?: string; char_captions?: CharCaption[] } } | null;
  v4Negative: { caption?: { base_caption?: string } } | null;
  rawComment: Record<string, unknown>;
  workbenchMeta: WorkbenchMeta | null;
  artists: string[];
  artistLine: string;
  artistChain: string;
};

function decodeText(bytes: Uint8Array, utf8 = true) {
  return new TextDecoder(utf8 ? "utf-8" : "iso-8859-1", { fatal: false }).decode(bytes);
}

function readU32(bytes: Uint8Array, offset: number) {
  return ((bytes[offset] << 24) | (bytes[offset + 1] << 16) | (bytes[offset + 2] << 8) | bytes[offset + 3]) >>> 0;
}

async function inflate(data: Uint8Array, format: CompressionFormat) {
  const ds = new DecompressionStream(format);
  const stream = new Blob([data.slice()]).stream().pipeThrough(ds);
  const buf = await new Response(stream).arrayBuffer();
  return new Uint8Array(buf);
}

function splitNull(data: Uint8Array): [Uint8Array, Uint8Array] {
  const i = data.indexOf(0);
  if (i < 0) return [data, new Uint8Array()];
  return [data.subarray(0, i), data.subarray(i + 1)];
}

function tryJson(value: unknown) {
  if (typeof value !== "string") return value && typeof value === "object" ? (value as Record<string, unknown>) : null;
  try {
    return JSON.parse(value) as Record<string, unknown>;
  } catch {
    return null;
  }
}

function isPng(bytes: Uint8Array) {
  return bytes.length >= 8 && PNG_SIG.every((b, i) => bytes[i] === b);
}

function readChunks(bytes: Uint8Array) {
  const chunks: Array<{ type: string; data: Uint8Array }> = [];
  let offset = 8;
  while (offset + 12 <= bytes.length) {
    const length = readU32(bytes, offset);
    const type = decodeText(bytes.subarray(offset + 4, offset + 8), false);
    const start = offset + 8;
    const end = start + length;
    if (end + 4 > bytes.length) break;
    chunks.push({ type, data: bytes.subarray(start, end) });
    offset = end + 4;
    if (type === "IEND") break;
  }
  return chunks;
}

async function decodeZtxt(data: Uint8Array) {
  const [keyBytes, rest] = splitNull(data);
  if (!rest.length || rest[0] !== 0) return null;
  const raw = await inflate(rest.subarray(1), "deflate");
  return { key: decodeText(keyBytes, false), text: decodeText(raw) };
}

function decodeTextChunk(data: Uint8Array) {
  const [keyBytes, textBytes] = splitNull(data);
  return { key: decodeText(keyBytes, false), text: decodeText(textBytes) };
}

async function decodeItxt(data: Uint8Array) {
  const [keyBytes, rest] = splitNull(data);
  if (rest.length < 2) return null;
  const compressed = rest[0] === 1;
  let p = 2;
  const skipNull = () => {
    const i = rest.indexOf(0, p);
    p = i < 0 ? rest.length : i + 1;
  };
  skipNull();
  skipNull();
  let textBytes = rest.subarray(p);
  if (compressed) textBytes = await inflate(textBytes, "deflate");
  return { key: decodeText(keyBytes, false), text: decodeText(textBytes) };
}

async function parsePngText(buffer: ArrayBuffer | Uint8Array) {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
  if (!isPng(bytes)) return null;
  const fields: Record<string, string> = {};
  for (const chunk of readChunks(bytes)) {
    let pair: { key: string; text: string } | null = null;
    try {
      if (chunk.type === "tEXt") pair = decodeTextChunk(chunk.data);
      else if (chunk.type === "zTXt") pair = await decodeZtxt(chunk.data);
      else if (chunk.type === "iTXt") pair = await decodeItxt(chunk.data);
    } catch {
      pair = null;
    }
    if (pair?.key && pair.text != null && fields[pair.key] == null) fields[pair.key] = pair.text;
  }
  return Object.keys(fields).length ? fields : null;
}

class BitReader {
  pos = 0;
  constructor(
    private readBit: (i: number) => number,
    private limit: number,
  ) {}
  readByte() {
    let byte = 0;
    for (let i = 0; i < 8; i++) {
      if (this.pos >= this.limit) return -1;
      byte = (byte << 1) | (this.readBit(this.pos++) & 1);
    }
    return byte;
  }
  readBytes(n: number) {
    const out = new Uint8Array(n);
    for (let i = 0; i < n; i++) {
      const b = this.readByte();
      if (b < 0) return out.subarray(0, i);
      out[i] = b;
    }
    return out;
  }
  readU32() {
    const b = this.readBytes(4);
    if (b.length < 4) return null;
    return ((b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3]) >>> 0;
  }
}

export type PixelData = { data: Uint8ClampedArray; width: number; height: number };

const STEALTH_MAGICS = ["stealth_pngcomp", "stealth_pnginfo", "stealth_rgbcomp", "stealth_rgbinfo"];
const STEALTH_MAGIC_LEN = 15;

function alphaBitReader(imageData: PixelData) {
  const { data, width, height } = imageData;
  return new BitReader((i) => {
    const x = Math.floor(i / height);
    const y = i % height;
    return data[(y * width + x) * 4 + 3];
  }, width * height);
}

/** 标准 stealth_pnginfo RGB 模式：列优先遍历像素，每像素依次取 R/G/B 最低位。 */
function rgbBitReader(imageData: PixelData) {
  const { data, width, height } = imageData;
  return new BitReader((i) => {
    const pixel = Math.floor(i / 3);
    const channel = i % 3;
    const x = Math.floor(pixel / height);
    const y = pixel % height;
    return data[(y * width + x) * 4 + channel];
  }, width * height * 3);
}

/** 兼容少数按行优先写入 RGB 隐写的第三方工具。 */
function rgbRowBitReader(imageData: PixelData) {
  const { data, width, height } = imageData;
  return new BitReader((i) => {
    const pixel = Math.floor(i / 3);
    const channel = i % 3;
    const x = pixel % width;
    const y = Math.floor(pixel / width);
    return data[(y * width + x) * 4 + channel];
  }, width * height * 3);
}

async function decodeStealthPayload(reader: BitReader) {
  const head = reader.readBytes(STEALTH_MAGIC_LEN);
  if (head.length < STEALTH_MAGIC_LEN) return null;
  const magic = decodeText(head, false);
  const matched = STEALTH_MAGICS.find((m) => magic === m);
  if (!matched) return null;
  const bitLen = reader.readU32();
  if (bitLen == null || bitLen === 0) return null;
  const byteLen = Math.floor(bitLen / 8);
  if (byteLen <= 0 || byteLen > 8 * 1024 * 1024) return null;
  const payload = reader.readBytes(byteLen);
  if (payload.length < byteLen) return null;
  const raw = matched.endsWith("comp") ? await inflate(payload, "gzip") : payload;
  const json = JSON.parse(decodeText(raw)) as Record<string, unknown>;
  if (typeof json.Comment === "string") {
    const inner = tryJson(json.Comment);
    if (inner) json.Comment = inner;
  }
  return json;
}

export async function decodeStealthFromPixels(imageData: PixelData) {
  for (const reader of [alphaBitReader(imageData), rgbBitReader(imageData), rgbRowBitReader(imageData)]) {
    try {
      const parsed = await decodeStealthPayload(reader);
      if (parsed) return parsed;
    } catch {
      /* try next reader */
    }
  }
  return null;
}

async function parseStealth(file: Blob) {
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file, {
      premultiplyAlpha: "none",
      colorSpaceConversion: "none",
    });
  } catch {
    try {
      bitmap = await createImageBitmap(file);
    } catch {
      return null;
    }
  }
  const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
  const ctx = canvas.getContext("2d", { willReadFrequently: true, alpha: true });
  if (!ctx) {
    bitmap.close();
    return null;
  }
  ctx.drawImage(bitmap, 0, 0);
  const imageData = ctx.getImageData(0, 0, bitmap.width, bitmap.height);
  bitmap.close();
  return decodeStealthFromPixels(imageData);
}

function readU16(bytes: Uint8Array, offset: number, littleEndian: boolean) {
  if (offset + 2 > bytes.length) return 0;
  return littleEndian ? bytes[offset] | (bytes[offset + 1] << 8) : (bytes[offset] << 8) | bytes[offset + 1];
}

function readU32Endian(bytes: Uint8Array, offset: number, littleEndian: boolean) {
  if (offset + 4 > bytes.length) return 0;
  if (littleEndian) {
    return (bytes[offset] | (bytes[offset + 1] << 8) | (bytes[offset + 2] << 16) | (bytes[offset + 3] << 24)) >>> 0;
  }
  return readU32(bytes, offset);
}

function decodeExifUserComment(raw: Uint8Array): string {
  if (raw.length < 8) return decodeText(raw).replace(/\0+$/, "");
  const prefix = decodeText(raw.subarray(0, 8), false);
  const body = raw.subarray(8);
  if (prefix.startsWith("ASCII")) return decodeText(body).replace(/\0+$/, "");
  if (prefix.startsWith("UNICODE")) {
    const isLe = body.length >= 2 && body[0] !== 0 && body[1] === 0;
    try {
      return new TextDecoder(isLe ? "utf-16le" : "utf-16be", { fatal: false }).decode(body).replace(/\0+$/, "");
    } catch {
      return decodeText(body).replace(/\0+$/, "");
    }
  }
  return decodeText(raw).replace(/\0+$/, "");
}

function extractTiffBytes(bytes: Uint8Array): Uint8Array | null {
  // JPEG: SOI (FF D8) -> APP1 (FF E1) with "Exif\0\0"
  if (bytes.length >= 4 && bytes[0] === 0xff && bytes[1] === 0xd8) {
    let p = 2;
    while (p + 4 <= bytes.length) {
      if (bytes[p] !== 0xff) break;
      const marker = bytes[p + 1];
      if (marker === 0xda || marker === 0xd9) break;
      const segLen = (bytes[p + 2] << 8) | bytes[p + 3];
      if (segLen < 2 || p + 2 + segLen > bytes.length) break;
      if (marker === 0xe1 && segLen >= 8 && decodeText(bytes.subarray(p + 4, p + 10), false) === "Exif\0\0") {
        return bytes.subarray(p + 10, p + 2 + segLen);
      }
      p += 2 + segLen;
    }
    return null;
  }
  // WebP: RIFF....WEBP -> EXIF chunk
  if (
    bytes.length >= 16 &&
    decodeText(bytes.subarray(0, 4), false) === "RIFF" &&
    decodeText(bytes.subarray(8, 12), false) === "WEBP"
  ) {
    let p = 12;
    while (p + 8 <= bytes.length) {
      const fourcc = decodeText(bytes.subarray(p, p + 4), false);
      const size = readU32Endian(bytes, p + 4, true);
      const start = p + 8;
      const end = Math.min(bytes.length, start + size);
      if (fourcc === "EXIF") {
        const chunk = bytes.subarray(start, end);
        if (chunk.length >= 6 && decodeText(chunk.subarray(0, 6), false) === "Exif\0\0") {
          return chunk.subarray(6);
        }
        return chunk;
      }
      p = start + size + (size & 1);
    }
  }
  return null;
}

function parseExifFields(bytes: Uint8Array): Record<string, string> | null {
  const tiff = extractTiffBytes(bytes);
  if (!tiff || tiff.length < 8) return null;
  const order = decodeText(tiff.subarray(0, 2), false);
  const le = order === "II";
  if (!le && order !== "MM") return null;
  if (readU16(tiff, 2, le) !== 42) return null;
  const ifd0 = readU32Endian(tiff, 4, le);
  const fields: Record<string, string> = {};
  let exifIfdOffset = 0;

  const readIfd = (offset: number) => {
    if (!offset || offset + 2 > tiff.length) return;
    const count = readU16(tiff, offset, le);
    for (let i = 0; i < count; i++) {
      const entry = offset + 2 + i * 12;
      if (entry + 12 > tiff.length) break;
      const tag = readU16(tiff, entry, le);
      const type = readU16(tiff, entry + 2, le);
      const num = readU32Endian(tiff, entry + 4, le);
      const valOff = readU32Endian(tiff, entry + 8, le);
      if (tag === 0x8769) {
        exifIfdOffset = valOff;
        continue;
      }
      if (tag !== 0x010e && tag !== 0x0131 && tag !== 0x9286) continue;
      if (type !== 2 && type !== 7 && type !== 1) continue;
      const raw = num <= 4 ? tiff.subarray(entry + 8, entry + 8 + num) : tiff.subarray(valOff, Math.min(tiff.length, valOff + num));
      if (!raw.length) continue;
      if (tag === 0x010e) fields.Description = decodeText(raw).replace(/\0+$/, "");
      else if (tag === 0x0131) fields.Software = decodeText(raw).replace(/\0+$/, "");
      else if (tag === 0x9286) {
        const text = decodeExifUserComment(raw).trim();
        const parsed = tryJson(text);
        if (parsed) {
          if (typeof parsed.Comment === "string") fields.Comment = parsed.Comment;
          else if (parsed.Comment && typeof parsed.Comment === "object") fields.Comment = JSON.stringify(parsed.Comment);
          else fields.Comment = text;
          if (typeof parsed.Description === "string" && !fields.Description) fields.Description = parsed.Description;
          if (typeof parsed.Software === "string" && !fields.Software) fields.Software = parsed.Software;
          if (typeof parsed.Source === "string") fields.Source = parsed.Source;
          if (typeof parsed.Title === "string") fields.Title = parsed.Title;
          if (typeof parsed["Generation time"] === "string") fields["Generation time"] = parsed["Generation time"];
        } else if (text) {
          fields.Comment = text;
        }
      }
    }
  };

  readIfd(ifd0);
  if (exifIfdOffset) readIfd(exifIfdOffset);
  return Object.keys(fields).length ? fields : null;
}

export function extractArtists(text: string) {
  if (!text) return { names: [] as string[], line: "", chain: "" };
  const names: string[] = [];
  const chunks: string[] = [];
  const seen = new Set<string>();
  const re = new RegExp(ARTIST_RE.source, "gi");
  let m: RegExpExecArray | null;
  while ((m = re.exec(text))) {
    const name = (m[2] || m[3] || "").trim().replace(/\s+/g, " ");
    if (!name) continue;
    const key = tagKey(name);
    if (!key || seen.has(key)) continue;
    seen.add(key);
    names.push(name);
    const weight = (m[1] || "").trim();
    chunks.push(weight ? `${weight}artist:${name}::` : `artist:${name}`);
  }
  return {
    names,
    line: names.map((n) => `artist:${n}`).join(", "),
    chain: chunks.join(", "),
  };
}

function collectPromptText(comment: Record<string, unknown>, fields: Record<string, string>) {
  const parts: string[] = [];
  const push = (v: unknown) => {
    if (typeof v === "string" && v.trim()) parts.push(v);
  };
  push(fields.Description);
  push(comment.prompt);
  const v4 = (comment.v4_prompt as { caption?: { base_caption?: string; char_captions?: CharCaption[] } } | undefined)?.caption;
  push(v4?.base_caption);
  if (Array.isArray(v4?.char_captions)) {
    for (const c of v4.char_captions) push(c?.char_caption);
  }
  return parts.join("\n");
}

function parseWorkbenchMeta(raw: unknown): WorkbenchMeta | null {
  const obj = tryJson(raw);
  if (!obj) return null;
  const prompt = typeof obj.prompt === "string" ? obj.prompt : undefined;
  const uc = typeof obj.uc === "string" ? obj.uc : undefined;
  const characters = Array.isArray(obj.characters)
    ? obj.characters
        .filter((c): c is Record<string, unknown> => Boolean(c && typeof c === "object"))
        .map((c) => ({
          prompt: typeof c.prompt === "string" ? c.prompt : "",
          uc: typeof c.uc === "string" ? c.uc : "",
          x: typeof c.x === "number" ? c.x : undefined,
          y: typeof c.y === "number" ? c.y : undefined,
        }))
    : undefined;
  if (!prompt && !uc && (!characters || !characters.length)) return null;
  return {
    version: typeof obj.version === "number" ? obj.version : 1,
    prompt,
    uc,
    characters,
  };
}

function normalizeMeta(fields: Record<string, string> | null, stealth: Record<string, unknown> | null, source: ImageMeta["source"]): ImageMeta {
  const comment =
    tryJson(fields?.Comment) ||
    (stealth && typeof stealth.Comment === "object" ? (stealth.Comment as Record<string, unknown>) : tryJson(stealth?.Comment)) ||
    (stealth && !stealth.Comment ? stealth : null) ||
    {};

  const workbenchMeta =
    parseWorkbenchMeta(fields?.WorkbenchMeta) ||
    parseWorkbenchMeta(comment.workbench_meta) ||
    parseWorkbenchMeta(stealth?.WorkbenchMeta);

  const mergedFields = {
    Title: fields?.Title || String(stealth?.Title || ""),
    Description: fields?.Description || String(stealth?.Description || comment.prompt || ""),
    Software: fields?.Software || String(stealth?.Software || ""),
    Source: fields?.Source || String(stealth?.Source || ""),
    "Generation time": fields?.["Generation time"] || String(stealth?.["Generation time"] || ""),
  };

  const blob = collectPromptText(comment, mergedFields);
  const extracted = extractArtists(blob);
  const v4 = comment.v4_prompt as ImageMeta["v4Prompt"];
  const prompt = String(comment.prompt || v4?.caption?.base_caption || mergedFields.Description || "");
  const neg = comment.v4_negative_prompt as ImageMeta["v4Negative"];

  return {
    source,
    software: mergedFields.Software,
    model: mergedFields.Source,
    title: mergedFields.Title,
    generatedAt: mergedFields["Generation time"],
    prompt,
    uc: String(comment.uc || comment.negative_prompt || neg?.caption?.base_caption || ""),
    steps: typeof comment.steps === "number" ? comment.steps : null,
    sampler: String(comment.sampler || ""),
    scale: typeof comment.scale === "number" ? comment.scale : null,
    seed: typeof comment.seed === "number" ? comment.seed : null,
    width: typeof comment.width === "number" ? comment.width : null,
    height: typeof comment.height === "number" ? comment.height : null,
    noiseSchedule: String(comment.noise_schedule || ""),
    requestType: String(comment.request_type || ""),
    v4Prompt: v4 || null,
    v4Negative: neg || null,
    rawComment: comment,
    workbenchMeta,
    artists: extracted.names,
    artistLine: extracted.line,
    artistChain: extracted.chain || extracted.line,
  };
}

function isNaiFields(fields: Record<string, string> | null) {
  if (!fields) return false;
  if (fields.Software === "NovelAI") return true;
  if (fields.WorkbenchMeta) return true;
  const comment = tryJson(fields.Comment);
  return Boolean(comment && (comment.prompt != null || comment.sampler != null || comment.v4_prompt));
}

export async function parseImageMeta(file: Blob, buffer?: ArrayBuffer): Promise<ImageMeta> {
  const buf = buffer || (await file.arrayBuffer());
  const bytes = new Uint8Array(buf);
  const fields = await parsePngText(bytes);
  if (isNaiFields(fields)) return normalizeMeta(fields, null, "png-text");
  const exifFields = parseExifFields(bytes);
  if (isNaiFields(exifFields)) return normalizeMeta(exifFields, null, "exif");
  const stealth = await parseStealth(file instanceof File ? file : new Blob([buf], { type: file.type || "image/png" }));
  if (stealth) return normalizeMeta(fields || exifFields, stealth, "stealth");
  if (fields) return normalizeMeta(fields, null, "png-text");
  if (exifFields) return normalizeMeta(exifFields, null, "exif");
  return normalizeMeta(null, null, "none");
}

export function isImageFile(file: File | null | undefined) {
  if (!file) return false;
  if (file.type.startsWith("image/")) return true;
  return /\.(png|webp|jpe?g)$/i.test(file.name || "");
}

export async function sha256Hex(buffer: ArrayBuffer) {
  const digest = await crypto.subtle.digest("SHA-256", buffer);
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export async function makeThumb(file: Blob, max = 320, quality = 0.82) {
  const bitmap = await createImageBitmap(file);
  const scale = Math.min(1, max / Math.max(bitmap.width, bitmap.height));
  const w = Math.max(1, Math.round(bitmap.width * scale));
  const h = Math.max(1, Math.round(bitmap.height * scale));
  const canvas = new OffscreenCanvas(w, h);
  const ctx = canvas.getContext("2d");
  ctx?.drawImage(bitmap, 0, 0, w, h);
  const width = bitmap.width;
  const height = bitmap.height;
  bitmap.close();
  const blob = await canvas.convertToBlob({ type: "image/webp", quality });
  return { blob, width, height };
}

/**
 * 抹掉像素里的隐写信息（原地修改）。NovelAI 把参数写在 alpha 通道的最低位里，canvas 重新编码并不会改动 alpha，
 * 所以只丢掉 PNG 文本块是不够的：
 *  - alpha：>= 254 的一律拉成 255（隐写只会用到 254/255）；真有半透明的像素则只清最低位；
 *  - RGB：只有检测到 RGB 隐写头时才把最低位打乱，避免无谓地改动画面。
 */
export function scrubStealth(img: PixelData) {
  const d = img.data;
  const hasRgbMagic = (reader: BitReader) => {
    const head = reader.readBytes(STEALTH_MAGIC_LEN);
    return head.length === STEALTH_MAGIC_LEN && STEALTH_MAGICS.some((m) => decodeText(head, false) === m);
  };
  const rgbStealth = hasRgbMagic(rgbBitReader(img)) || hasRgbMagic(rgbRowBitReader(img));
  for (let i = 0; i < d.length; i += 4) {
    if (rgbStealth) {
      for (let c = 0; c < 3; c++) d[i + c] = (d[i + c] & 0xfe) | (Math.random() < 0.5 ? 1 : 0);
    }
    const a = d[i + 3];
    d[i + 3] = a >= 254 ? 255 : a & 0xfe;
  }
}

export async function reencodePngClean(blob: Blob) {
  const bitmap = await createImageBitmap(blob);
  const canvas = document.createElement("canvas");
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) {
    bitmap.close();
    throw new Error("无法导出图片");
  }
  ctx.drawImage(bitmap, 0, 0);
  bitmap.close();
  const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height);
  scrubStealth(pixels);
  ctx.putImageData(pixels, 0, 0);
  const out = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
  if (!out) throw new Error("无法导出图片");
  return out;
}

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function pngCrc32(typeBytes: Uint8Array, data: Uint8Array) {
  let c = 0xffffffff;
  for (let i = 0; i < typeBytes.length; i++) c = CRC_TABLE[(c ^ typeBytes[i]) & 0xff] ^ (c >>> 8);
  for (let i = 0; i < data.length; i++) c = CRC_TABLE[(c ^ data[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function encodePngChunk(type: string, data: Uint8Array) {
  const typeBytes = new TextEncoder().encode(type);
  const out = new Uint8Array(12 + data.length);
  const len = data.length;
  out[0] = (len >>> 24) & 0xff;
  out[1] = (len >>> 16) & 0xff;
  out[2] = (len >>> 8) & 0xff;
  out[3] = len & 0xff;
  out.set(typeBytes, 4);
  out.set(data, 8);
  const crc = pngCrc32(typeBytes, data);
  out[8 + len] = (crc >>> 24) & 0xff;
  out[9 + len] = (crc >>> 16) & 0xff;
  out[10 + len] = (crc >>> 8) & 0xff;
  out[11 + len] = crc & 0xff;
  return out;
}

function encodeTextOrItxtChunk(keyword: string, text: string) {
  const enc = new TextEncoder();
  const keyBytes = enc.encode(keyword);
  const asciiOnly = /^[\x00-\x7f]*$/.test(text);
  const textBytes = enc.encode(text);
  if (asciiOnly) {
    const data = new Uint8Array(keyBytes.length + 1 + textBytes.length);
    data.set(keyBytes, 0);
    data[keyBytes.length] = 0;
    data.set(textBytes, keyBytes.length + 1);
    return encodePngChunk("tEXt", data);
  }
  const data = new Uint8Array(keyBytes.length + 5 + textBytes.length);
  data.set(keyBytes, 0);
  data.set(textBytes, keyBytes.length + 5);
  return encodePngChunk("iTXt", data);
}

function stripWorkbenchSyntax(text: string) {
  return stripPromptGroups(stripMutedArtists(text));
}

function stripCommentWorkbenchSyntax(comment: Record<string, unknown>) {
  const next: Record<string, unknown> = { ...comment };
  delete next.workbench_meta;
  if (typeof next.prompt === "string") next.prompt = stripWorkbenchSyntax(next.prompt);
  if (typeof next.uc === "string") next.uc = stripWorkbenchSyntax(next.uc);
  if (typeof next.negative_prompt === "string") next.negative_prompt = stripWorkbenchSyntax(next.negative_prompt);

  const cleanV4 = (val: unknown) => {
    if (!val || typeof val !== "object") return val;
    const obj = { ...(val as Record<string, unknown>) };
    if (obj.caption && typeof obj.caption === "object") {
      const cap = { ...(obj.caption as Record<string, unknown>) };
      if (typeof cap.base_caption === "string") cap.base_caption = stripWorkbenchSyntax(cap.base_caption);
      if (Array.isArray(cap.char_captions)) {
        cap.char_captions = cap.char_captions.map((c) => {
          if (!c || typeof c !== "object") return c;
          const item = { ...(c as Record<string, unknown>) };
          if (typeof item.char_caption === "string") item.char_caption = stripWorkbenchSyntax(item.char_caption);
          return item;
        });
      }
      obj.caption = cap;
    }
    return obj;
  };

  if (next.v4_prompt) next.v4_prompt = cleanV4(next.v4_prompt);
  if (next.v4_negative_prompt) next.v4_negative_prompt = cleanV4(next.v4_negative_prompt);
  if (Array.isArray(next.characterPrompts)) {
    next.characterPrompts = next.characterPrompts.map((c) => {
      if (!c || typeof c !== "object") return c;
      const item = { ...(c as Record<string, unknown>) };
      if (typeof item.prompt === "string") item.prompt = stripWorkbenchSyntax(item.prompt);
      if (typeof item.uc === "string") item.uc = stripWorkbenchSyntax(item.uc);
      return item;
    });
  }
  return next;
}

/** 零损重写 PNG 文本块：剥离工作台分组语法与静音标记，还原为标准 NovelAI 官方元数据格式。 */
export async function rewritePngAsNaiOfficial(buffer: ArrayBuffer | Uint8Array): Promise<Uint8Array> {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
  if (!isPng(bytes)) return bytes;

  const parts: Uint8Array[] = [new Uint8Array(PNG_SIG)];
  let offset = 8;
  while (offset + 12 <= bytes.length) {
    const length = readU32(bytes, offset);
    const type = decodeText(bytes.subarray(offset + 4, offset + 8), false);
    const dataStart = offset + 8;
    const dataEnd = dataStart + length;
    const chunkEnd = dataEnd + 4;
    if (chunkEnd > bytes.length) return bytes;
    const data = bytes.subarray(dataStart, dataEnd);

    if (type === "tEXt" || type === "iTXt" || type === "zTXt") {
      let pair: { key: string; text: string } | null = null;
      try {
        if (type === "tEXt") pair = decodeTextChunk(data);
        else if (type === "iTXt") pair = await decodeItxt(data);
        else if (type === "zTXt") pair = await decodeZtxt(data);
      } catch {
        pair = null;
      }
      if (pair?.key === "WorkbenchMeta") {
        offset = chunkEnd;
        continue;
      }
      if (pair?.key === "Description") {
        parts.push(encodeTextOrItxtChunk("Description", stripWorkbenchSyntax(pair.text)));
        offset = chunkEnd;
        continue;
      }
      if (pair?.key === "Comment") {
        const parsed = tryJson(pair.text);
        if (parsed) {
          parts.push(encodeTextOrItxtChunk("Comment", JSON.stringify(stripCommentWorkbenchSyntax(parsed))));
          offset = chunkEnd;
          continue;
        }
      }
    }

    parts.push(bytes.subarray(offset, chunkEnd));
    offset = chunkEnd;
    if (type === "IEND") {
      if (offset < bytes.length) parts.push(bytes.subarray(offset));
      break;
    }
  }

  const total = parts.reduce((n, p) => n + p.length, 0);
  const out = new Uint8Array(total);
  let p = 0;
  for (const part of parts) {
    out.set(part, p);
    p += part.length;
  }
  return out;
}

export async function reencodePngNai(blob: Blob) {
  const buf = await blob.arrayBuffer();
  const rewritten = await rewritePngAsNaiOfficial(buf);
  const bytes = new Uint8Array(rewritten.byteLength);
  bytes.set(rewritten);
  return new Blob([bytes], { type: "image/png" });
}

export async function triggerBlobDownload(blob: Blob, filename: string): Promise<{ path?: string; filename: string }> {
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    const { invoke } = await import("@tauri-apps/api/core");
    const buf = new Uint8Array(await blob.arrayBuffer());
    const res = await invoke<{ path?: string; filename?: string }>("save_download_file", {
      filename,
      bytes: Array.from(buf),
    });
    return { path: res?.path, filename: res?.filename || filename };
  }
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1500);
  return { filename };
}

/** 下载原图（带工作台分组数据）、NAI 官方格式图（剥离分组标记），或去掉隐写和元数据的纯净 PNG。 */
export async function downloadImageFile(src: string, filename: string, mode: "original" | "nai" | "clean" | boolean) {
  if (!src) throw new Error("没有可下载的图片");
  const res = await fetch(src);
  if (!res.ok) throw new Error("无法读取图片");
  const raw = await res.blob();
  const resolved = typeof mode === "boolean" ? (mode ? "clean" : "original") : mode;
  const out =
    resolved === "clean" ? await reencodePngClean(raw) : resolved === "nai" ? await reencodePngNai(raw) : raw;
  return await triggerBlobDownload(out, filename);
}
