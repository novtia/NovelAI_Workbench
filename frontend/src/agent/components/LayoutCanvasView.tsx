import { memo, useMemo } from "react";
import type { PromptCardCharacter } from "./PromptCardView";

export type LayoutPanel = {
  x: number;
  y: number;
  w: number;
  h: number;
  title: string;
  desc: string;
  style: "normal" | "overlay" | "borderless" | "angled" | "tilted" | "jagged";
};

export type ParsedLayout = {
  ratio: string;
  borderless: boolean;
  panels: LayoutPanel[];
};

function clampPct(v: unknown, fallback: number): number {
  const n = Number(v);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(0, Math.min(100, n));
}

function parseAttr(tag: string, name: string): string | undefined {
  const re = new RegExp(`\\b${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`, "i");
  const m = re.exec(tag);
  return m ? (m[1] ?? m[2]) : undefined;
}

/** 轻量安全解析 `<canvas ...><panel ...>...</panel></canvas>`，不执行任何 HTML/脚本。 */
export function parseLayoutXml(xml: string): ParsedLayout | null {
  const raw = String(xml || "").trim();
  if (!raw || !raw.includes("<panel")) return null;

  const canvasMatch = /<canvas\b([^>]*)>/i.exec(raw);
  const canvasAttrs = canvasMatch ? canvasMatch[1] : "";
  const ratio = parseAttr(canvasAttrs, "ratio") || "2:3";
  const borderless = parseAttr(canvasAttrs, "borderless") === "true";

  const panels: LayoutPanel[] = [];
  const panelRe = /<panel\b([^>]*)(?:\/>|>([\s\S]*?)<\/panel>)/gi;
  let m: RegExpExecArray | null;
  while ((m = panelRe.exec(raw)) !== null) {
    const attrs = m[1] || "";
    const body = (m[2] || "").replace(/\s+/g, " ").trim();
    const rawStyle = (parseAttr(attrs, "style") || "normal").toLowerCase();
    const style: LayoutPanel["style"] =
      rawStyle === "overlay" ||
      rawStyle === "borderless" ||
      rawStyle === "angled" ||
      rawStyle === "tilted" ||
      rawStyle === "jagged"
        ? rawStyle
        : "normal";
    panels.push({
      x: clampPct(parseAttr(attrs, "x"), 0),
      y: clampPct(parseAttr(attrs, "y"), 0),
      w: Math.max(8, clampPct(parseAttr(attrs, "w"), 100)),
      h: Math.max(8, clampPct(parseAttr(attrs, "h"), 100)),
      title: (parseAttr(attrs, "title") || "").trim(),
      desc: body,
      style,
    });
  }

  if (panels.length === 0) return null;
  return { ratio, borderless, panels };
}

function aspectRatioCss(ratio: string, width?: number, height?: number): string {
  if (width && height && width > 0 && height > 0) {
    return `${width} / ${height}`;
  }
  const m = /^(\d+(?:\.\d+)?)\s*[:/]\s*(\d+(?:\.\d+)?)$/.exec(ratio.trim());
  if (m) return `${m[1]} / ${m[2]}`;
  return "2 / 3";
}

export const LayoutCanvasView = memo(function LayoutCanvasView({
  xml,
  characters,
  mode,
  width,
  height,
}: {
  xml: string;
  characters: PromptCardCharacter[];
  mode?: string;
  width?: number;
  height?: number;
}) {
  const parsed = useMemo(() => parseLayoutXml(xml), [xml]);
  if (!parsed) return null;

  const ratioCss = aspectRatioCss(parsed.ratio, width, height);
  const isComic =
    mode === "multi_panel_comic" || mode === "single_panel_comic" || parsed.panels.length > 1;
  const isMultiPanel = mode === "multi_panel_comic" || parsed.panels.length > 1;
  const gutterPx = isMultiPanel && !parsed.borderless ? 3 : 0;

  return (
    <div className="ag-lcv-wrap">
      <div
        className={`ag-lcv-stage${isComic ? " is-comic" : ""}${parsed.borderless ? " is-borderless" : ""}`}
        style={{ aspectRatio: ratioCss }}
      >
        {parsed.panels.map((p, idx) => {
          const isOverlay = p.style === "overlay" || p.style === "tilted";
          const inset = !isOverlay && p.style !== "borderless" ? gutterPx : 0;
          const clampedW = Math.min(100 - p.x, p.w);
          const clampedH = Math.min(100 - p.y, p.h);
          return (
            <div
              key={idx}
              className={`ag-lcv-panel st-${p.style}`}
              style={{
                left: inset ? `calc(${p.x}% + ${inset}px)` : `${p.x}%`,
                top: inset ? `calc(${p.y}% + ${inset}px)` : `${p.y}%`,
                width: inset ? `calc(${clampedW}% - ${inset * 2}px)` : `${clampedW}%`,
                height: inset ? `calc(${clampedH}% - ${inset * 2}px)` : `${clampedH}%`,
              }}
            >
              <div className="ag-lcv-panel-head">
                {isMultiPanel ? <span className="ag-lcv-panel-num">P{idx + 1}</span> : null}
                {p.title ? <span className="ag-lcv-panel-title">{p.title}</span> : null}
                {isOverlay ? <span className="ag-lcv-panel-chip">上叠</span> : null}
              </div>
              {p.desc ? <div className="ag-lcv-panel-desc">{p.desc}</div> : null}
            </div>
          );
        })}

        {characters.map((c, idx) => {
          const x = typeof c.x === "number" ? Math.max(0, Math.min(1, c.x)) : 0.5;
          const y = typeof c.y === "number" ? Math.max(0, Math.min(1, c.y)) : 0.5;
          const g = c.gender || "f";
          const tip = `${c.label || `角色 ${idx + 1}`} (${x.toFixed(2)}, ${y.toFixed(2)})`;
          return (
            <div
              key={idx}
              className={`ag-lcv-pin g-${g}`}
              style={{ left: `${x * 100}%`, top: `${y * 100}%` }}
              title={tip}
            >
              {idx + 1}
            </div>
          );
        })}
      </div>

      {characters.length > 0 ? (
        <div className="ag-lcv-legend">
          {characters.map((c, idx) => {
            const g = c.gender || "f";
            const x = typeof c.x === "number" ? c.x.toFixed(2) : "0.50";
            const y = typeof c.y === "number" ? c.y.toFixed(2) : "0.50";
            return (
              <span key={idx} className="ag-lcv-leg-item">
                <i className={`ag-lcv-dot g-${g}`}>{idx + 1}</i>
                <span>{c.label || `角色 ${idx + 1}`}</span>
                <em className="ag-lcv-leg-xy">
                  ({x}, {y})
                </em>
              </span>
            );
          })}
        </div>
      ) : null}
    </div>
  );
});
