/**
 * 把泼墨遮罩图（alpha）描成矢量轮廓：marching squares 取 alpha = 0.5 的等值线，再做简化。
 * 墨幕用它做 clip-path——矢量裁切是同步生效的，不像 CSS 遮罩图那样要等加载/解码（那会让墨幕整块消失一两帧，看起来就是闪烁）。
 * alpha = 0.5 也正是着色器里湿墨边最浓的位置，所以墨幕的边缘和背景画布里的湿墨边是同一条线。
 */

/** 若干条闭合轮廓；每条是 [x0, y0, x1, y1, …]，坐标按遮罩图边长归一化到 0..1 */
export type BlotContour = Float32Array[];

export type BlotGeometry = {
  contour: BlotContour;
  /** 预先生成的归一化 SVG 路径（[0,1] 坐标系），过渡期间每帧只改 transform，不重建字符串 */
  path: string;
  /** 主轮廓距中心 (0.5, 0.5) 的最小/最大半径，用于收紧放大终点并跳过完全落在亮区的洞 */
  minRadius: number;
  maxRadius: number;
};

/** 过滤掉噪点产生的极小碎点（占遮罩面积 < 0.00008） */
const MIN_LOOP_AREA = 0.00008;

export function traceBlot(canvas: HTMLCanvasElement, grid = 200, threshold = 0.5): BlotContour {
  const W = canvas.width;
  const H = canvas.height;
  const ctx = canvas.getContext("2d");
  if (!ctx || !W || !H) return [];
  const data = ctx.getImageData(0, 0, W, H).data;
  const G = grid;
  const N = G + 1;
  // 采样网格；最外一圈强制为 0，保证每条等值线都闭合
  const v = new Float32Array(N * N);
  for (let j = 1; j < G; j++) {
    const py = Math.min(H - 1, Math.round((j * H) / G));
    for (let i = 1; i < G; i++) {
      const px = Math.min(W - 1, Math.round((i * W) / G));
      v[j * N + i] = data[(py * W + px) * 4 + 3] / 255;
    }
  }
  const at = (i: number, j: number) => v[j * N + i];

  // 网格边编号：水平边 (i,j)-(i+1,j) 为 j*N+i，竖直边 (i,j)-(i,j+1) 为 N*N + j*N+i
  const E = 2 * N * N;
  const nb1 = new Int32Array(E).fill(-1);
  const nb2 = new Int32Array(E).fill(-1);
  const link = (a: number, b: number) => {
    if (nb1[a] < 0) nb1[a] = b;
    else nb2[a] = b;
    if (nb1[b] < 0) nb1[b] = a;
    else nb2[b] = a;
  };
  const t = threshold;
  for (let j = 0; j < G; j++) {
    for (let i = 0; i < G; i++) {
      const a = at(i, j);
      const b = at(i + 1, j);
      const c = at(i + 1, j + 1);
      const d = at(i, j + 1);
      const code = (a > t ? 8 : 0) | (b > t ? 4 : 0) | (c > t ? 2 : 0) | (d > t ? 1 : 0);
      if (code === 0 || code === 15) continue;
      const T = j * N + i;
      const B = (j + 1) * N + i;
      const L = N * N + j * N + i;
      const R = N * N + j * N + i + 1;
      const centerIn = (a + b + c + d) / 4 > t;
      switch (code) {
        case 1: case 14: link(L, B); break;
        case 2: case 13: link(B, R); break;
        case 3: case 12: link(L, R); break;
        case 4: case 11: link(T, R); break;
        case 6: case 9: link(T, B); break;
        case 7: case 8: link(T, L); break;
        case 5:
          if (centerIn) { link(T, L); link(R, B); } else { link(T, R); link(L, B); }
          break;
        case 10:
          if (centerIn) { link(T, R); link(L, B); } else { link(T, L); link(R, B); }
          break;
      }
    }
  }

  const point = (e: number): [number, number] => {
    if (e < N * N) {
      const i = e % N;
      const j = (e - i) / N;
      const v0 = at(i, j);
      const v1 = at(i + 1, j);
      return [(i + (t - v0) / (v1 - v0)) / G, j / G];
    }
    const k = e - N * N;
    const i = k % N;
    const j = (k - i) / N;
    const v0 = at(i, j);
    const v1 = at(i, j + 1);
    return [i / G, (j + (t - v0) / (v1 - v0)) / G];
  };

  const seen = new Uint8Array(E);
  const loops: BlotContour = [];
  const eps = 0.85 / G;
  for (let s = 0; s < E; s++) {
    if (nb1[s] < 0 || seen[s]) continue;
    const pts: number[] = [];
    let prev = -1;
    let cur = s;
    while (cur >= 0 && !seen[cur]) {
      seen[cur] = 1;
      const [x, y] = point(cur);
      pts.push(x, y);
      const next = nb1[cur] !== prev ? nb1[cur] : nb2[cur];
      prev = cur;
      cur = next;
    }
    if (pts.length >= 6 && loopArea(pts) >= MIN_LOOP_AREA) {
      loops.push(simplifyLoop(pts, eps));
    }
  }
  return loops;
}

function loopArea(pts: number[]): number {
  const n = pts.length / 2;
  let sum = 0;
  for (let k = 0; k < n; k++) {
    const nk = (k + 1) % n;
    sum += pts[2 * k] * pts[2 * nk + 1] - pts[2 * nk] * pts[2 * k + 1];
  }
  return Math.abs(sum) * 0.5;
}

function pointInLoop(loop: Float32Array, px: number, py: number): boolean {
  const n = loop.length / 2;
  let inside = false;
  for (let i = 0, j = n - 1; i < n; j = i++) {
    const xi = loop[2 * i];
    const yi = loop[2 * i + 1];
    const xj = loop[2 * j];
    const yj = loop[2 * j + 1];
    if (yi > py !== yj > py && px < ((xj - xi) * (py - yi)) / (yj - yi) + xi) {
      inside = !inside;
    }
  }
  return inside;
}

const f4 = (v: number) => (Math.round(v * 10000) / 10000).toString();

/** 生成归一化 [0,1] 坐标的平滑二次贝塞尔 SVG path（每条轮廓穿过相邻顶点中点） */
export function normalizedBlotPath(contour: BlotContour): string {
  let d = "";
  for (const loop of contour) {
    const n = loop.length / 2;
    const px = (k: number) => loop[2 * (k % n)];
    const py = (k: number) => loop[2 * (k % n) + 1];
    d += `M${f4((px(n - 1) + px(0)) / 2)} ${f4((py(n - 1) + py(0)) / 2)}`;
    for (let k = 0; k < n; k++) {
      d += `Q${f4(px(k))} ${f4(py(k))} ${f4((px(k) + px(k + 1)) / 2)} ${f4((py(k) + py(k + 1)) / 2)}`;
    }
    d += "Z";
  }
  return d;
}

/** 一次提取轮廓、归一化路径与最小/最大覆盖半径 */
export function buildBlotGeometry(canvas: HTMLCanvasElement, grid = 200, threshold = 0.5): BlotGeometry {
  const contour = traceBlot(canvas, grid, threshold);
  let main: Float32Array | null = null;
  let maxRadius = 0;
  for (const loop of contour) {
    if (!main || loop.length > main.length) main = loop;
    for (let k = 0; k < loop.length; k += 2) {
      const r = Math.hypot(loop[k] - 0.5, loop[k + 1] - 0.5);
      if (r > maxRadius) maxRadius = r;
    }
  }
  let minRadius = 0.17;
  if (main && pointInLoop(main, 0.5, 0.5)) {
    const n = main.length / 2;
    let best = Number.POSITIVE_INFINITY;
    for (let i = 0; i < n; i++) {
      const j = (i + 1) % n;
      const ax = main[2 * i] - 0.5;
      const ay = main[2 * i + 1] - 0.5;
      const bx = main[2 * j] - 0.5;
      const by = main[2 * j + 1] - 0.5;
      const abx = bx - ax;
      const aby = by - ay;
      const lenSq = abx * abx + aby * aby;
      const t = lenSq > 1e-12 ? Math.max(0, Math.min(1, -(ax * abx + ay * aby) / lenSq)) : 0;
      const d = Math.hypot(ax + abx * t, ay + aby * t);
      if (d < best) best = d;
    }
    // 预留 6% 余量，确保二次曲线内收与着色器软边在终点时也完全盖住视口四角
    if (Number.isFinite(best) && best > 0.1) minRadius = Math.max(0.15, best * 0.94);
  }
  return {
    contour,
    path: normalizedBlotPath(contour),
    minRadius,
    maxRadius: Math.max(maxRadius, minRadius),
  };
}

/** 闭合折线的 Ramer–Douglas–Peucker 简化：从第 0 点和离它最远的点切成两段分别简化 */
function simplifyLoop(pts: number[], eps: number): Float32Array {
  const n = pts.length / 2;
  if (n < 8) return Float32Array.from(pts);
  let far = 0;
  let best = -1;
  for (let k = 1; k < n; k++) {
    const d = (pts[2 * k] - pts[0]) ** 2 + (pts[2 * k + 1] - pts[1]) ** 2;
    if (d > best) {
      best = d;
      far = k;
    }
  }
  const keep = new Uint8Array(n);
  keep[0] = 1;
  keep[far] = 1;
  const stack: [number, number][] = [
    [0, far],
    [far, n],
  ];
  while (stack.length) {
    const [s, e] = stack.pop()!;
    const ei = e % n;
    const ax = pts[2 * s];
    const ay = pts[2 * s + 1];
    const bx = pts[2 * ei];
    const by = pts[2 * ei + 1];
    const dx = bx - ax;
    const dy = by - ay;
    const len = Math.hypot(dx, dy) || 1e-9;
    let idx = -1;
    let dmax = eps;
    for (let k = s + 1; k < e; k++) {
      const d = Math.abs((pts[2 * k] - ax) * dy - (pts[2 * k + 1] - ay) * dx) / len;
      if (d > dmax) {
        dmax = d;
        idx = k;
      }
    }
    if (idx >= 0) {
      keep[idx] = 1;
      stack.push([s, idx], [idx, e]);
    }
  }
  const out: number[] = [];
  for (let k = 0; k < n; k++) if (keep[k]) out.push(pts[2 * k], pts[2 * k + 1]);
  return Float32Array.from(out);
}
