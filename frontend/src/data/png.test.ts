import { describe, expect, it } from "vitest";
import { decodeStealthFromPixels, parseImageMeta, PNG_SIG, rewritePngAsNaiOfficial, scrubStealth, type PixelData } from "./png";

/** 和 NovelAI 一样：按列优先，把每个 bit 写进 alpha 的最低位（alpha 只会是 254/255）。 */
function stealthAlphaBytes(width: number, height: number, bytes: Uint8Array): PixelData {
  const data = new Uint8ClampedArray(width * height * 4);
  for (let p = 0; p < width * height; p++) data.set([120, 90, 60, 255], p * 4);
  const bits: number[] = [];
  for (const byte of bytes) for (let b = 7; b >= 0; b--) bits.push((byte >> b) & 1);
  bits.forEach((bit, i) => {
    const x = Math.floor(i / height);
    const y = i % height;
    data[(y * width + x) * 4 + 3] = 254 + bit;
  });
  return { data, width, height };
}

function stealthAlpha(width: number, height: number, text: string): PixelData {
  return stealthAlphaBytes(width, height, new TextEncoder().encode(text));
}

function packStealth(magic: string, payload: Uint8Array): Uint8Array {
  const head = new TextEncoder().encode(magic);
  const bitLen = payload.length * 8;
  const out = new Uint8Array(head.length + 4 + payload.length);
  out.set(head, 0);
  out[head.length] = (bitLen >>> 24) & 0xff;
  out[head.length + 1] = (bitLen >>> 16) & 0xff;
  out[head.length + 2] = (bitLen >>> 8) & 0xff;
  out[head.length + 3] = bitLen & 0xff;
  out.set(payload, head.length + 4);
  return out;
}

function makePngChunk(type: string, data: Uint8Array): Uint8Array {
  const out = new Uint8Array(12 + data.length);
  const len = data.length;
  out[0] = (len >>> 24) & 0xff;
  out[1] = (len >>> 16) & 0xff;
  out[2] = (len >>> 8) & 0xff;
  out[3] = len & 0xff;
  for (let i = 0; i < 4; i++) out[4 + i] = type.charCodeAt(i);
  out.set(data, 8);
  return out;
}

function makeTextChunk(keyword: string, text: string): Uint8Array {
  const k = new TextEncoder().encode(keyword);
  const t = new TextEncoder().encode(text);
  const data = new Uint8Array(k.length + 1 + t.length);
  data.set(k, 0);
  data[k.length] = 0;
  data.set(t, k.length + 1);
  return makePngChunk("tEXt", data);
}

function makeItxtChunk(keyword: string, text: string): Uint8Array {
  const k = new TextEncoder().encode(keyword);
  const t = new TextEncoder().encode(text);
  const data = new Uint8Array(k.length + 5 + t.length);
  data.set(k, 0);
  data.set(t, k.length + 5);
  return makePngChunk("iTXt", data);
}

describe("decodeStealthFromPixels", () => {
  it("decodes 15-byte magic stealth_pnginfo payload", async () => {
    const json = JSON.stringify({
      Software: "NovelAI",
      Source: "NovelAI Diffusion V4.5",
      Comment: JSON.stringify({ prompt: "1girl, solo", steps: 28, sampler: "k_euler_ancestral" }),
    });
    const packed = packStealth("stealth_pnginfo", new TextEncoder().encode(json));
    const img = stealthAlphaBytes(64, 64, packed);
    const decoded = await decodeStealthFromPixels(img);
    expect(decoded?.Software).toBe("NovelAI");
    expect((decoded?.Comment as Record<string, unknown>)?.prompt).toBe("1girl, solo");
    expect((decoded?.Comment as Record<string, unknown>)?.steps).toBe(28);
  });

  it("decodes column-major stealth_rgbinfo payload", async () => {
    const json = JSON.stringify({ Software: "NovelAI", Comment: JSON.stringify({ prompt: "cat", steps: 14 }) });
    const packed = packStealth("stealth_rgbinfo", new TextEncoder().encode(json));
    const width = 48;
    const height = 48;
    const data = new Uint8ClampedArray(width * height * 4).fill(255);
    const bits: number[] = [];
    for (const byte of packed) for (let b = 7; b >= 0; b--) bits.push((byte >> b) & 1);
    bits.forEach((bit, i) => {
      const pixel = Math.floor(i / 3);
      const x = Math.floor(pixel / height);
      const y = pixel % height;
      data[(y * width + x) * 4 + (i % 3)] = 200 + bit;
    });
    const decoded = await decodeStealthFromPixels({ data, width, height });
    expect((decoded?.Comment as Record<string, unknown>)?.prompt).toBe("cat");
  });
});

describe("parseImageMeta WorkbenchMeta iTXt", () => {
  it("keeps official NAI metadata and reads WorkbenchMeta iTXt groups", async () => {
    const chunks = [
      new Uint8Array(PNG_SIG),
      makeTextChunk("Software", "NovelAI"),
      makeTextChunk("Description", "artist:foo, 1girl"),
      makeTextChunk("Comment", JSON.stringify({ prompt: "artist:foo, 1girl", steps: 28 })),
      makeItxtChunk(
        "WorkbenchMeta",
        JSON.stringify({
          version: 1,
          prompt: "[[#画师串|artist:foo]]§[[#人物外貌|1girl]]",
          uc: "lowres",
          characters: [{ prompt: "[[#服装|white dress]]", uc: "", x: 0.5, y: 0.5 }],
        }),
      ),
      makePngChunk("IEND", new Uint8Array()),
    ];
    const total = chunks.reduce((n, c) => n + c.length, 0);
    const png = new Uint8Array(total);
    let offset = 0;
    for (const c of chunks) {
      png.set(c, offset);
      offset += c.length;
    }
    const meta = await parseImageMeta(new Blob([png], { type: "image/png" }), png.buffer);
    expect(meta.source).toBe("png-text");
    expect(meta.prompt).toBe("artist:foo, 1girl");
    expect(meta.workbenchMeta?.prompt).toBe("[[#画师串|artist:foo]]§[[#人物外貌|1girl]]");
    expect(meta.workbenchMeta?.characters?.[0]?.prompt).toBe("[[#服装|white dress]]");
  });

  it("rewrites workbench-grouped PNG metadata into clean NAI official format", async () => {
    const groupedComment = {
      prompt: "[[#画师串|artist:foo]]§[[#人物外貌|1girl, solo]]",
      uc: "[[#画质|lowres]]",
      steps: 28,
      v4_prompt: {
        caption: {
          base_caption: "[[#画师串|artist:foo]]§[[#人物外貌|1girl, solo]]",
          char_captions: [{ char_caption: "[[#服装|white dress]]", centers: [{ x: 0.5, y: 0.5 }] }],
        },
      },
      v4_negative_prompt: {
        caption: {
          base_caption: "[[#画质|lowres]]",
          char_captions: [{ char_caption: "[[#负向|bad]]", centers: [{ x: 0.5, y: 0.5 }] }],
        },
      },
    };
    const chunks = [
      new Uint8Array(PNG_SIG),
      makeTextChunk("Software", "NovelAI"),
      makeItxtChunk("Description", groupedComment.prompt),
      makeItxtChunk("Comment", JSON.stringify(groupedComment)),
      makePngChunk("IEND", new Uint8Array()),
    ];
    const total = chunks.reduce((n, c) => n + c.length, 0);
    const png = new Uint8Array(total);
    let offset = 0;
    for (const c of chunks) {
      png.set(c, offset);
      offset += c.length;
    }

    const naiBytes = await rewritePngAsNaiOfficial(png);
    const naiMeta = await parseImageMeta(new Blob([naiBytes.slice()], { type: "image/png" }), naiBytes.slice().buffer);
    expect(naiMeta.software).toBe("NovelAI");
    expect(naiMeta.steps).toBe(28);
    expect(naiMeta.prompt).toBe("artist:foo, 1girl, solo");
    expect(naiMeta.uc).toBe("lowres");
    expect(naiMeta.v4Prompt?.caption?.base_caption).toBe("artist:foo, 1girl, solo");
    expect(naiMeta.v4Prompt?.caption?.char_captions?.[0]?.char_caption).toBe("white dress");
    expect(naiMeta.workbenchMeta).toBeNull();
  });
});

describe("scrubStealth", () => {
  it("flattens alpha-channel stealth data to fully opaque", () => {
    const img = stealthAlpha(16, 16, "stealth_pngcomp-secret");
    expect(img.data.some((_, i) => i % 4 === 3 && img.data[i] === 254)).toBe(true);
    scrubStealth(img);
    for (let i = 3; i < img.data.length; i += 4) expect(img.data[i]).toBe(255);
  });

  it("keeps real transparency and does not touch RGB without an RGB stealth header", () => {
    const img: PixelData = { data: new Uint8ClampedArray([10, 20, 30, 0, 40, 50, 60, 128, 70, 80, 90, 255]), width: 3, height: 1 };
    scrubStealth(img);
    expect([...img.data]).toEqual([10, 20, 30, 0, 40, 50, 60, 128, 70, 80, 90, 255]);
  });

  it("scrambles the RGB LSBs when an RGB stealth header is present", () => {
    const width = 16;
    const height = 16;
    const data = new Uint8ClampedArray(width * height * 4).fill(255);
    const bits: number[] = [];
    for (const byte of new TextEncoder().encode("stealth_rgbinfo")) for (let b = 7; b >= 0; b--) bits.push((byte >> b) & 1);
    bits.forEach((bit, i) => {
      const pixel = Math.floor(i / 3);
      const x = Math.floor(pixel / height);
      const y = pixel % height;
      data[(y * width + x) * 4 + (i % 3)] = 200 + bit;
    });
    const before = [...data];
    scrubStealth({ data, width, height });
    // 高 7 位保持不变，只有最低位被打乱
    for (let i = 0; i < data.length; i++) if (i % 4 !== 3) expect(data[i] >> 1).toBe(before[i] >> 1);
    const head = new Uint8Array(48).map((_, i) => {
      const pixel = Math.floor(i / 3);
      const x = Math.floor(pixel / height);
      const y = pixel % height;
      return data[(y * width + x) * 4 + (i % 3)] & 1;
    });
    expect([...head]).not.toEqual(bits.slice(0, 48));
  });
});
