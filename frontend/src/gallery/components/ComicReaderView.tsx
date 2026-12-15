import { useEffect, useMemo, useState } from "react";
import {
  Check,
  ChevronLeft,
  ChevronRight,
  Columns2,
  ScrollText,
  ShoppingBasket,
  Square,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { singleArtistName } from "@/data";
import type { ReadingDirection } from "@/data/types";
import { useBasketActions, useBasketHas, useCollection, useCommands } from "@/state";

type ReaderMode = "webtoon" | "single" | "spread";

function ReaderArtistBadge({ artist, compact = false }: { artist: string; compact?: boolean }) {
  const names = useMemo(() => [artist], [artist]);
  const inBasket = useBasketHas(names);
  const { toggle } = useBasketActions();

  return (
    <div className={`wb-reader-artist${compact ? " is-compact" : ""}`}>
      <span className="wb-reader-artist-name" title={`artist:${artist}`}>
        <span className="wb-reader-artist-pre">artist:</span>
        {artist}
      </span>
      <button
        type="button"
        className={`btn wb-reader-basket-btn${inBasket ? " in-basket" : ""}`}
        title={inBasket ? `已在画师串篮中，点击移出：${artist}` : `将 ${artist} 加入画师串篮`}
        aria-pressed={inBasket}
        onClick={(e) => {
          e.stopPropagation();
          toggle(names);
        }}
      >
        {inBasket ? <Check size={13} /> : <ShoppingBasket size={13} />}
        <span>{inBasket ? "已在画师串篮" : "加入画师串篮"}</span>
      </button>
    </div>
  );
}

export function ComicReaderView() {
  const { filtered, projectRoot, isComicContext } = useCollection();
  const { openItemById } = useCommands();
  const defaultDir: ReadingDirection = projectRoot?.meta?.readingDirection || "rtl";
  const [mode, setMode] = useState<ReaderMode>(defaultDir === "webtoon" ? "webtoon" : "single");
  const [direction, setDirection] = useState<"rtl" | "ltr">(defaultDir === "ltr" ? "ltr" : "rtl");
  const [pageIndex, setPageIndex] = useState(0);
  const [zoom, setZoom] = useState(100);

  const total = filtered.length;
  const clamped = total > 0 ? Math.min(pageIndex, total - 1) : 0;

  useEffect(() => {
    setPageIndex(0);
  }, [total]);

  const step = mode === "spread" ? 2 : 1;
  const goNext = () => setPageIndex((i) => Math.min(total - 1, i + step));
  const goPrev = () => setPageIndex((i) => Math.max(0, i - step));

  useEffect(() => {
    if (mode === "webtoon" || total === 0) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLElement && /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName)) {
        return;
      }
      if (e.key === "ArrowRight") {
        e.preventDefault();
        if (direction === "rtl") goPrev();
        else goNext();
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        if (direction === "rtl") goNext();
        else goPrev();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  if (total === 0) {
    return (
      <div className="wb-reader-empty">
        <p>当前目录没有可阅读的图片页面</p>
      </div>
    );
  }

  const spreadPages =
    mode === "spread"
      ? direction === "rtl"
        ? [filtered[clamped + 1], filtered[clamped]].filter(Boolean)
        : [filtered[clamped], filtered[clamped + 1]].filter(Boolean)
      : [filtered[clamped]];

  const footerArtists =
    !isComicContext && mode !== "webtoon"
      ? spreadPages
          .map((it) => ({ id: it.id, artist: singleArtistName(it.artists) }))
          .filter((entry): entry is { id: string; artist: string } => Boolean(entry.artist))
      : [];

  return (
    <div className={`wb-reader${footerArtists.length > 0 ? " has-footer" : ""}`}>
      <div className="wb-reader-bar">
        <div className="wb-seg">
          <button
            type="button"
            className={mode === "webtoon" ? "active" : ""}
            onClick={() => setMode("webtoon")}
            title="条漫纵向连读"
          >
            <ScrollText size={13} /> 条漫
          </button>
          <button
            type="button"
            className={mode === "single" ? "active" : ""}
            onClick={() => setMode("single")}
            title="单页翻页"
          >
            <Square size={13} /> 单页
          </button>
          <button
            type="button"
            className={mode === "spread" ? "active" : ""}
            onClick={() => setMode("spread")}
            title="双页跨页"
          >
            <Columns2 size={13} /> 双页
          </button>
        </div>

        {mode !== "webtoon" && (
          <>
            <button
              type="button"
              className="btn"
              onClick={() => setDirection((d) => (d === "rtl" ? "ltr" : "rtl"))}
              title="切换翻页方向"
            >
              {direction === "rtl" ? "日漫 (右→左)" : "普通 (左→右)"}
            </button>
            <div className="wb-reader-pager">
              <button
                type="button"
                className="btn"
                onClick={direction === "rtl" ? goNext : goPrev}
                disabled={direction === "rtl" ? clamped + step >= total : clamped <= 0}
              >
                <ChevronLeft size={14} />
              </button>
              <span>
                P{String(clamped + 1).padStart(2, "0")} / {total}
              </span>
              <button
                type="button"
                className="btn"
                onClick={direction === "rtl" ? goPrev : goNext}
                disabled={direction === "rtl" ? clamped <= 0 : clamped + step >= total}
              >
                <ChevronRight size={14} />
              </button>
            </div>
          </>
        )}

        <div className="wb-reader-zoom">
          <button
            type="button"
            className="btn"
            onClick={() => setZoom((z) => Math.max(40, z - 15))}
            title="缩小"
          >
            <ZoomOut size={13} />
          </button>
          <span>{zoom}%</span>
          <button
            type="button"
            className="btn"
            onClick={() => setZoom((z) => Math.min(200, z + 15))}
            title="放大"
          >
            <ZoomIn size={13} />
          </button>
        </div>
      </div>

      {mode === "webtoon" ? (
        <div className="wb-reader-webtoon">
          {filtered.map((it, idx) => {
            const artist = !isComicContext ? singleArtistName(it.artists) : null;
            return (
              <figure
                key={it.id}
                className="wb-reader-page-card"
                style={{ width: `${Math.round((720 * zoom) / 100)}px` }}
              >
                <img
                  src={it.imageUrl}
                  alt={it.name}
                  loading="lazy"
                  onClick={() => openItemById(it.id)}
                />
                <figcaption>
                  <span>
                    P{String(idx + 1).padStart(2, "0")} · {artist ? `artist:${artist}` : it.name}
                  </span>
                  {artist && <ReaderArtistBadge artist={artist} compact />}
                </figcaption>
              </figure>
            );
          })}
        </div>
      ) : (
        <>
          <div className="wb-reader-stage">
            <div
              className={`wb-reader-spread${mode === "spread" ? " is-double" : ""}`}
              style={{ transform: `scale(${zoom / 100})` }}
            >
              {spreadPages.map((it) => (
                <img
                  key={it.id}
                  src={it.imageUrl}
                  alt={it.name}
                  onClick={() => openItemById(it.id)}
                />
              ))}
            </div>
          </div>
          {footerArtists.length > 0 && (
            <div className="wb-reader-footer">
              {footerArtists.map((entry) => (
                <ReaderArtistBadge key={entry.id} artist={entry.artist} />
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}
