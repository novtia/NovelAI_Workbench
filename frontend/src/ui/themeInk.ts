/**
 * 深色/浅色切换时的「水墨扩散」动画。
 *
 * 深色主题本身就是「浅色画面 × 滤镜 F」（F = invert(1) hue-rotate(180deg)，见 styles/theme.css），所以过渡不需要截图：
 * 1. 过渡期间真实页面一律按浅色渲染（themeWipe.active 时 applySettings 把 data-bg / data-ui 写成 light），
 *    页面始终是活的——能点、能滚、能输入、能拖拽，悬停和动画照常，没有任何一帧被冻结；
 * 2. 最上层盖一块不接收鼠标的「墨幕」.ink-veil（pointer-events: none），它的 backdrop-filter 就是 F，
 *    用单个 SVG <mask>（#ink-veil-mask）决定哪一块需要反相：浅→深时是墨迹之内，深→浅时是墨迹之外。
 *    泼墨轮廓在空闲时预先描成归一化矢量路径（ui/blotContour.ts），动画每帧只改这一个 <path> 的 transform，
 *    不重建几十 KB 的 path 字符串、也不重新解析 CSS clip-path；
 * 3. 图片 / 视频 / 内嵌网页这类「真彩」元素在两种主题下看起来一样（深色下会再反相一次还原），
 *    在同一个 SVG <mask> 里用可复用的圆角 <rect> 挖洞（按滚动容器裁切，且跳过视口外与完全落在亮区的元素），
 *    重叠时不会互相抵消，也避开多层 CSS mask-composite 带来的合成卡顿；
 * 4. 背景活墨的着色器用同一张遮罩、同一个半径在前沿画一圈湿墨边（ui/inkFluid.ts），边缘严格对齐。
 *
 * 进度按帧推进且单帧步长有上限（ui/themeWipe.ts）：切换那一两帧页面重绘较重时动画只会稍慢，不会跳到中段。
 * 扩散途中再点一次切换按钮：墨迹沿原路倒退收回。铺满（或收回到零）的那一帧撤掉墨幕、把 data-bg / data-ui 落到最终主题。
 *
 * 不支持 backdrop-filter / SVG mask、开启了「减少动效」时，直接切换。
 */

import { makeBlot } from "./inkBlot";
import { buildBlotGeometry, type BlotGeometry } from "./blotContour";
import { sizeAt, themeWipe, wipeProgress, type ThemeName } from "./themeWipe";

type SetTheme = (theme: ThemeName) => void;
type Prepared = { canvas: HTMLCanvasElement; geo: BlotGeometry };

/** 深色主题下会再反相一次、还原成真实颜色的元素。与各处 CSS 里 html[data-ui="dark"] … { filter: invert(1) hue-rotate(180deg) } 保持一致。 */
const TRUE_COLOR = "img, video, iframe.w-frame, .ied canvas, .ied-color, .be-swatch, .be-color-picker";
const SVG_NS = "http://www.w3.org/2000/svg";
const MASK_ID = "ink-veil-mask";
const DURATION = 760;
/** 墨幕上最多挖多少个洞 */
const MAX_HOLES = 240;
/** 每隔几帧重新扫描真彩元素与可见性（过渡中新出现或显隐变化的图片） */
const RESCAN_EVERY = 8;

type BoxInfo = { pos: string; clips: boolean; radius: number; radiusPct: number };
type Tracked = { el: Element; clips: Element[]; visible: boolean };
type HoleRect = { l: number; t: number; w: number; h: number; r: number };
type PooledHole = { el: SVGRectElement; key: string };

type Session = {
  from: ThemeName;
  to: ThemeName;
  trigger: HTMLElement;
  setTheme: SetTheme;
  blot: Prepared;
  veil: HTMLElement;
  svg: SVGSVGElement;
  mask: SVGMaskElement;
  bgRect: SVGRectElement;
  blotPathEl: SVGPathElement;
  holesGroup: SVGGElement;
  holePool: PooledHole[];
  activeHoles: number;
  tracked: Map<Element, Tracked>;
  boxInfo: Map<Element, BoxInfo>;
  frame: number;
  vw: number;
  vh: number;
  done: boolean;
  onResize: () => void;
};

let session: Session | null = null;
/** 点击时遮罩还没生成好（极少见）：等待期间再点一次 = 撤销这次切换 */
let pending: { cancelled: boolean } | null = null;
/** 下一次切换要用的遮罩和归一化几何（空闲时提前备好，点击时不用等） */
let nextBlot: Promise<Prepared> | null = null;
/** ink-switching 延迟移除的序号，避免连续启停互相覆盖 */
let switchSeq = 0;

function prepareBlot() {
  if (!nextBlot) {
    const p = makeBlot().then((b) => {
      URL.revokeObjectURL(b.url);
      const geo = buildBlotGeometry(b.canvas);
      if (!geo.contour.length || !geo.path) throw new Error("empty blot");
      return { canvas: b.canvas, geo };
    });
    nextBlot = p;
    p.catch(() => {
      if (nextBlot === p) nextBlot = null;
    });
  }
  return nextBlot;
}

/** 空闲时预生成遮罩，点击时不用等。 */
export function warmUpInkSwitch() {
  const idle = (window as Window & { requestIdleCallback?: (cb: () => void) => number }).requestIdleCallback;
  const run = () => void prepareBlot().catch(() => {});
  if (idle) idle(run);
  else setTimeout(run, 1500);
}

function canAnimate() {
  const root = document.documentElement;
  if (root.dataset.motion === "reduce") return false;
  if (typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches) return false;
  return (
    typeof CSS !== "undefined" &&
    typeof CSS.supports === "function" &&
    CSS.supports("backdrop-filter", "invert(1)") &&
    (CSS.supports("mask-image", "url(#a)") || CSS.supports("-webkit-mask-image", "url(#a)"))
  );
}

/**
 * 从切换按钮 trigger 的中心开始让墨迹扩散并切换主题；setTheme(t) 里真正修改主题设置（要同步生效）。
 * 扩散途中再次调用：墨迹倒退，收回到零时回到原主题。
 */
export function inkSwitchTheme(trigger: HTMLElement, setTheme: SetTheme) {
  if (session) {
    reverse(session);
    return;
  }
  if (pending) {
    pending.cancelled = !pending.cancelled;
    return;
  }
  const root = document.documentElement;
  const from: ThemeName = root.dataset.theme === "dark" ? "dark" : "light";
  const to: ThemeName = from === "dark" ? "light" : "dark";
  if (!canAnimate()) {
    setTheme(to);
    return;
  }
  const p = { cancelled: false };
  pending = p;
  // 遮罩通常早已备好：then 回调在本次点击的微任务里执行，和点击同一帧上屏
  prepareBlot().then(
    (blot) => {
      pending = null;
      if (p.cancelled) return; // 遮罩留给下一次
      nextBlot = null;
      start(from, to, trigger, blot, setTheme);
    },
    () => {
      pending = null;
      if (!p.cancelled) setTheme(to);
    },
  );
}

function reverse(s: Session) {
  themeWipe.dir = themeWipe.dir > 0 ? -1 : 1;
  // 设置里的主题立刻跟着改（按钮图标即时平滑翻转）；画面仍由墨幕负责，data-bg / data-ui 在过渡期间固定为浅色
  s.setTheme(themeWipe.dir > 0 ? s.to : s.from);
}

function setLook(theme: string | undefined) {
  const root = document.documentElement;
  const look = theme === "dark" ? "dark" : "light";
  root.dataset.bg = look;
  root.dataset.ui = look;
}

/**
 * 在「关掉 filter 相关元素 CSS 过渡」的状态下改主题，并等当前帧提交后再恢复，
 * 既防止缩略图从底片慢慢褪回来，也避免强制同步 layout（offsetHeight）带来的点击卡顿。
 */
function withoutTransitions(fn: () => void) {
  const root = document.documentElement;
  const seq = ++switchSeq;
  root.classList.add("ink-switching");
  try {
    fn();
  } finally {
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        if (switchSeq === seq) root.classList.remove("ink-switching");
      });
    });
  }
}

function computeOrigin(trigger: HTMLElement, vw: number, vh: number, minRadius: number) {
  const rect = trigger.isConnected ? trigger.getBoundingClientRect() : null;
  const x = rect ? rect.left + rect.width / 2 : vw / 2;
  const y = rect ? rect.top + rect.height / 2 : vh / 2;
  const farthest = Math.max(Math.hypot(x, y), Math.hypot(vw - x, y), Math.hypot(x, vh - y), Math.hypot(vw - x, vh - y));
  // 按当前这团墨迹实测的最小内接半径收紧终点，避免后半段长时间在屏外空跑
  const sizeEnd = farthest / minRadius + 32;
  return { x, y, sizeEnd };
}

function createMaskDom(to: ThemeName, pathData: string, vw: number, vh: number) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("width", "0");
  svg.setAttribute("height", "0");
  svg.setAttribute("aria-hidden", "true");
  svg.style.cssText = "position:fixed;left:0;top:0;pointer-events:none;overflow:visible";

  const mask = document.createElementNS(SVG_NS, "mask");
  mask.setAttribute("id", MASK_ID);
  mask.setAttribute("maskUnits", "userSpaceOnUse");
  mask.setAttribute("maskContentUnits", "userSpaceOnUse");
  mask.setAttribute("x", "0");
  mask.setAttribute("y", "0");
  mask.setAttribute("width", String(vw));
  mask.setAttribute("height", String(vh));

  const bgRect = document.createElementNS(SVG_NS, "rect");
  bgRect.setAttribute("x", "0");
  bgRect.setAttribute("y", "0");
  bgRect.setAttribute("width", String(vw));
  bgRect.setAttribute("height", String(vh));
  bgRect.setAttribute("fill", to === "dark" ? "#000" : "#fff");

  const blotPathEl = document.createElementNS(SVG_NS, "path");
  blotPathEl.setAttribute("d", pathData);
  blotPathEl.setAttribute("fill", to === "dark" ? "#fff" : "#000");
  blotPathEl.setAttribute("fill-rule", "evenodd");

  const holesGroup = document.createElementNS(SVG_NS, "g");
  holesGroup.setAttribute("fill", "#000");

  mask.append(bgRect, blotPathEl, holesGroup);
  svg.append(mask);
  return { svg, mask, bgRect, blotPathEl, holesGroup };
}

function start(from: ThemeName, to: ThemeName, trigger: HTMLElement, blot: Prepared, setTheme: SetTheme) {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const { x, y, sizeEnd } = computeOrigin(trigger, vw, vh, blot.geo.minRadius);

  themeWipe.source = blot.canvas;
  themeWipe.sourceVersion++;
  Object.assign(themeWipe, { x, y, sizeEnd, duration: DURATION, p: 0, dir: 1, lastNow: Number.POSITIVE_INFINITY });
  themeWipe.active = true;

  const { svg, mask, bgRect, blotPathEl, holesGroup } = createMaskDom(to, blot.geo.path, vw, vh);
  const veil = document.createElement("div");
  veil.className = "ink-veil";
  veil.setAttribute("aria-hidden", "true");

  const onResize = () => {
    if (s.done) return;
    s.vw = window.innerWidth;
    s.vh = window.innerHeight;
    const next = computeOrigin(s.trigger, s.vw, s.vh, s.blot.geo.minRadius);
    themeWipe.x = next.x;
    themeWipe.y = next.y;
    themeWipe.sizeEnd = next.sizeEnd;
    s.mask.setAttribute("width", String(s.vw));
    s.mask.setAttribute("height", String(s.vh));
    s.bgRect.setAttribute("width", String(s.vw));
    s.bgRect.setAttribute("height", String(s.vh));
    paint(s, sizeAt(themeWipe.p));
  };

  const s: Session = {
    from,
    to,
    trigger,
    setTheme,
    blot,
    veil,
    svg,
    mask,
    bgRect,
    blotPathEl,
    holesGroup,
    holePool: [],
    activeHoles: 0,
    tracked: new Map(),
    boxInfo: new Map(),
    frame: 0,
    vw,
    vh,
    done: false,
    onResize,
  };
  session = s;
  window.addEventListener("resize", onResize, { passive: true });

  // 同一个任务里：页面换成浅色渲染 + SVG 遮罩与墨幕挂上（初始只露出一个点大小的墨迹），两者同帧上屏
  withoutTransitions(() => {
    setTheme(to);
    setLook("light");
    document.body.append(svg);
    paint(s, sizeAt(0));
    showVeil(veil);
  });

  const tick = (now: number) => {
    if (s.done) return;
    const p = wipeProgress(now);
    if (themeWipe.dir > 0 ? p >= 1 : p <= 0) {
      finish(s);
      return;
    }
    paint(s, sizeAt(p));
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}

type PopoverEl = HTMLElement & { showPopover?: () => void; hidePopover?: () => void };

/** 墨幕放进 top layer（popover），这样已经打开的模态框也会被它盖住、一起换色 */
function showVeil(veil: PopoverEl) {
  if (typeof veil.showPopover === "function") veil.setAttribute("popover", "manual");
  document.body.append(veil);
  try {
    veil.showPopover?.();
  } catch {
    /* 不支持 top layer 时靠 z-index 盖在最上面 */
  }
}

function hideVeil(veil: PopoverEl) {
  try {
    veil.hidePopover?.();
  } catch {
    /* 忽略 */
  }
  veil.remove();
}

function finish(s: Session) {
  s.done = true;
  themeWipe.active = false;
  window.removeEventListener("resize", s.onResize);
  // 设置里的主题已经是最终主题（倒退时 reverse 已改回）；墨幕下的画面此刻与它一致，同一帧里撤掉墨幕、落下真实主题
  withoutTransitions(() => {
    setLook(document.documentElement.dataset.theme);
    hideVeil(s.veil);
    s.svg.remove();
  });
  if (session === s) session = null;
  // 为下一次切换准备新的形状
  warmUpInkSwitch();
}

// ---------------- 墨幕的形状与真彩洞 ----------------

const f1 = (v: number) => (Math.round(v * 10) / 10).toString();
const f3 = (v: number) => (Math.round(v * 1000) / 1000).toString();

function paint(s: Session, size: number) {
  const ox = themeWipe.x - size / 2;
  const oy = themeWipe.y - size / 2;
  s.blotPathEl.setAttribute("transform", `translate(${f1(ox)} ${f1(oy)}) scale(${f3(size)})`);

  if (s.frame++ % RESCAN_EVERY === 0) rescan(s);
  const hs = collectHoles(s, size);
  const count = hs.length;
  for (let i = 0; i < count; i++) {
    const h = hs[i];
    const key = `${f1(h.l)} ${f1(h.t)} ${f1(h.w)} ${f1(h.h)} ${f1(h.r)}`;
    let slot = s.holePool[i];
    if (!slot) {
      const el = document.createElementNS(SVG_NS, "rect");
      s.holesGroup.append(el);
      slot = { el, key: "" };
      s.holePool[i] = slot;
    }
    if (slot.key !== key) {
      slot.key = key;
      slot.el.setAttribute("x", f1(h.l));
      slot.el.setAttribute("y", f1(h.t));
      slot.el.setAttribute("width", f1(h.w));
      slot.el.setAttribute("height", f1(h.h));
      slot.el.setAttribute("rx", f1(h.r));
      slot.el.setAttribute("ry", f1(h.r));
    }
  }
  for (let i = count; i < s.activeHoles; i++) {
    const slot = s.holePool[i];
    if (slot.key !== "") {
      slot.key = "";
      slot.el.setAttribute("width", "0");
    }
  }
  s.activeHoles = count;
}

function parseRadius(raw: string): { radius: number; radiusPct: number } {
  if (!raw) return { radius: 0, radiusPct: 0 };
  const first = raw.split(/\s+/)[0];
  const n = Number.parseFloat(first);
  if (!Number.isFinite(n) || n <= 0) return { radius: 0, radiusPct: 0 };
  return first.endsWith("%") ? { radius: 0, radiusPct: n / 100 } : { radius: n, radiusPct: 0 };
}

function resolvedRadius(info: BoxInfo, w: number, h: number): number {
  return info.radiusPct > 0 ? Math.min(w, h) * info.radiusPct : info.radius;
}

function infoOf(s: Session, el: Element): BoxInfo {
  let info = s.boxInfo.get(el);
  if (!info) {
    const cs = getComputedStyle(el);
    const { radius, radiusPct } = parseRadius(cs.borderTopLeftRadius);
    info = {
      pos: cs.position,
      clips: cs.overflowX !== "visible" || cs.overflowY !== "visible",
      radius,
      radiusPct,
    };
    s.boxInfo.set(el, info);
  }
  return info;
}

/** 找出会裁切 el 的祖先（overflow 非 visible，并且按定位规则确实是它的裁切者） */
function track(s: Session, el: Element): Tracked {
  const clips: Element[] = [];
  let mode = infoOf(s, el).pos;
  for (let a = el.parentElement; a && a !== document.documentElement; a = a.parentElement) {
    if (mode === "fixed") break;
    const info = infoOf(s, a);
    // absolute 元素只被已定位的祖先裁切，中间的静态祖先跳过
    if (mode === "absolute" && info.pos === "static") continue;
    if (info.clips) clips.push(a);
    mode = info.pos;
  }
  return { el, clips, visible: true };
}

function isElementVisible(el: Element): boolean {
  const vis = (el as Element & { checkVisibility?: (o: object) => boolean }).checkVisibility;
  if (vis) return vis.call(el, { opacityProperty: true, visibilityProperty: true });
  const cs = getComputedStyle(el);
  return cs.display !== "none" && cs.visibility !== "hidden" && Number.parseFloat(cs.opacity) > 0.01;
}

function rescan(s: Session) {
  const seen = new Set<Element>();
  for (const el of document.querySelectorAll(TRUE_COLOR)) {
    seen.add(el);
    let t = s.tracked.get(el);
    if (!t) {
      t = track(s, el);
      s.tracked.set(el, t);
    }
    t.visible = isElementVisible(el);
  }
  for (const el of s.tracked.keys()) if (!seen.has(el)) s.tracked.delete(el);
}

function collectHoles(s: Session, size: number): HoleRect[] {
  const out: HoleRect[] = [];
  const { vw, vh, to } = s;
  const bx = themeWipe.x;
  const by = themeWipe.y;
  const minR = s.blot.geo.minRadius * size;
  const maxR = s.blot.geo.maxRadius * size;
  const boxes = new Map<Element, DOMRect>();
  const boxOf = (e: Element) => {
    let b = boxes.get(e);
    if (!b) boxes.set(e, (b = e.getBoundingClientRect()));
    return b;
  };
  for (const t of s.tracked.values()) {
    if (out.length >= MAX_HOLES) break;
    if (!t.visible || !t.el.isConnected) continue;
    const r = t.el.getBoundingClientRect();
    let l = Math.max(0, r.left);
    let tp = Math.max(0, r.top);
    let rt = Math.min(vw, r.right);
    let b = Math.min(vh, r.bottom);
    if (rt - l < 1 || b - tp < 1) continue;
    let rad = resolvedRadius(infoOf(s, t.el), r.width, r.height);
    for (const c of t.clips) {
      const cb = boxOf(c);
      l = Math.max(l, cb.left);
      tp = Math.max(tp, cb.top);
      rt = Math.min(rt, cb.right);
      b = Math.min(b, cb.bottom);
      if (rt - l < 1 || b - tp < 1) break;
      const cRad = resolvedRadius(infoOf(s, c), cb.width, cb.height);
      if (cRad > 0 && (Math.abs(cb.left - l) < 1 || Math.abs(cb.right - rt) < 1 || Math.abs(cb.top - tp) < 1 || Math.abs(cb.bottom - b) < 1)) {
        rad = Math.max(rad, cRad);
      }
    }
    const w = rt - l;
    const h = b - tp;
    if (w < 1 || h < 1) continue;

    // 跳过完全落在亮区（无墨幕反相）的元素，减少无效 SVG 洞
    if (to === "dark") {
      const cx = Math.max(l, Math.min(bx, rt));
      const cy = Math.max(tp, Math.min(by, b));
      if (Math.hypot(cx - bx, cy - by) > maxR + 2) continue;
    } else {
      const fx = Math.max(Math.abs(l - bx), Math.abs(rt - bx));
      const fy = Math.max(Math.abs(tp - by), Math.abs(b - by));
      if (Math.hypot(fx, fy) < minR - 2) continue;
    }

    out.push({ l, t: tp, w, h, r: Math.min(rad, w / 2, h / 2) });
  }
  return out;
}
