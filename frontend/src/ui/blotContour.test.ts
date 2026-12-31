import { describe, expect, it } from "vitest";
import { buildBlotGeometry, traceBlot } from "./blotContour";

function fakeCanvas(W: number, inside: (x: number, y: number) => boolean) {
  const data = new Uint8ClampedArray(W * W * 4);
  for (let y = 0; y < W; y++) for (let x = 0; x < W; x++) data[(y * W + x) * 4 + 3] = inside(x, y) ? 255 : 0;
  return { width: W, height: W, getContext: () => ({ getImageData: () => ({ data }) }) } as unknown as HTMLCanvasElement;
}

describe("traceBlot", () => {
  it("traces a disc and a separate drop as closed loops", () => {
    const W = 512;
    const c = fakeCanvas(W, (x, y) => Math.hypot(x - 256, y - 256) < 150 || Math.hypot(x - 460, y - 60) < 20);
    const loops = traceBlot(c, 128);
    expect(loops.length).toBe(2);
    const main = loops.reduce((a, b) => (a.length > b.length ? a : b));
    for (let k = 0; k < main.length; k += 2) {
      const r = Math.hypot(main[k] - 0.5, main[k + 1] - 0.5);
      expect(Math.abs(r - 150 / 512)).toBeLessThan(0.02);
    }
  });

  it("filters out tiny speckles and computes tight radii and normalized path", () => {
    const W = 512;
    const c = fakeCanvas(
      W,
      (x, y) =>
        Math.hypot(x - 256, y - 256) < 120 ||
        Math.hypot(x - 440, y - 80) < 18 ||
        Math.hypot(x - 50, y - 450) < 2,
    );
    const geo = buildBlotGeometry(c, 128);
    expect(geo.contour.length).toBe(2);
    expect(geo.path.startsWith("M")).toBe(true);
    expect(geo.path.endsWith("Z")).toBe(true);
    expect(geo.minRadius).toBeGreaterThan(0.18);
    expect(geo.minRadius).toBeLessThan(120 / 512);
    expect(geo.maxRadius).toBeGreaterThan(0.4);
  });
});
