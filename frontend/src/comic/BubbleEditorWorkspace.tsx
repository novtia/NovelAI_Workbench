import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ArrowLeft } from "lucide-react";
import {
  getComicModelsStatus,
  lookupComicBubbles,
  parseComicBubblesProject,
  renderComicBubbles,
  type ComicBubbleDirection,
  type ComicBubbleItem,
  type ComicBubblesProject,
  type ComicBubbleStyle,
  type ComicFontOption,
} from "@/api/comic";
import { buildAlbumTree, flattenAlbumTree, getAlbumPathLabel } from "@/data";
import { queryKeys } from "@/data/queryKeys";
import type { Artwork } from "@/data/types";
import { pushToast, useAlbumsQuery, useCollection } from "@/state";
import { useBubbleEditorStore } from "@/state/bubbleEditorStore";
import "./bubbleEditor.css";

const STYLE_OPTIONS: Array<{ value: ComicBubbleStyle; label: string }> = [
  { value: "speech", label: "对话" },
  { value: "shout", label: "喊叫" },
  { value: "flash", label: "惊叹" },
  { value: "monologue", label: "独白" },
  { value: "narration", label: "旁白" },
];

const DIR_OPTIONS: Array<{ value: ComicBubbleDirection; label: string }> = [
  { value: "auto", label: "自动" },
  { value: "vertical", label: "竖排" },
  { value: "horizontal", label: "横排" },
];

const COLOR_PRESETS = [
  { label: "白底黑边", fill: "#FFFFFF", border: "#111111", text: "#111111" },
  { label: "女主红边", fill: "#FFF5F7", border: "#E11D48", text: "#1F1215" },
  { label: "反派黄边", fill: "#FEFCE8", border: "#D97706", text: "#1F1608" },
  { label: "主角琥珀", fill: "#FFFBEB", border: "#B45309", text: "#1C1917" },
  { label: "浅粉独白", fill: "#FDF2F8", border: "#EC4899", text: "#3B0726" },
];

function clamp01(v: number, min = 0.02, max = 0.98) {
  return Math.max(min, Math.min(max, v));
}

function round3(v: number) {
  return Math.round(v * 1000) / 1000;
}

function cloneBubbles(list: ComicBubbleItem[]): ComicBubbleItem[] {
  return list.map((b) => ({ ...b }));
}

function styleLabel(style: ComicBubbleStyle): string {
  return STYLE_OPTIONS.find((o) => o.value === style)?.label ?? style;
}

function artworkComicProject(item: Artwork): ComicBubblesProject | null {
  const rawParams = item.params as Record<string, unknown> | undefined;
  return parseComicBubblesProject(rawParams?.comicBubbles);
}

function projectFromArtwork(item: Artwork): ComicBubblesProject | null {
  const saved = artworkComicProject(item);
  if (saved) return saved;
  if (item.hash) {
    return { sourceBlobHash: item.hash, font: "", bubbles: [] };
  }
  return null;
}

type ResizeHandle = "nw" | "n" | "ne" | "e" | "se" | "s" | "sw" | "w";

type DragState =
  | { kind: "move"; idx: number; offsetX: number; offsetY: number }
  | { kind: "tail"; idx: number }
  | {
      kind: "resize";
      idx: number;
      handle: ResizeHandle;
      left: number;
      right: number;
      top: number;
      bottom: number;
    };

type NormBox = { cx: number; cy: number; w: number; h: number };

const RESIZE_HANDLES: ResizeHandle[] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];
const EDGE_HANDLES: Array<"n" | "s" | "w" | "e"> = ["n", "s", "w", "e"];

function bubbleCacheKey(srcHash: string, font: string, list: ComicBubbleItem[]): string {
  return `${srcHash}|${font}|${JSON.stringify(list)}`;
}

function estimateBubbleBox(b: ComicBubbleItem): NormBox {
  const chars = Math.max(1, b.text.replace(/\s+/g, "").length);
  const isHoriz = b.direction === "horizontal" || b.style === "narration";
  const estW = isHoriz ? Math.min(0.46, Math.max(0.16, 0.12 + chars * 0.015)) : Math.min(0.32, Math.max(0.12, 0.10 + chars * 0.008));
  const estH = isHoriz ? Math.min(0.28, Math.max(0.10, 0.08 + Math.ceil(chars / 8) * 0.04)) : Math.min(0.42, Math.max(0.16, 0.14 + Math.min(chars, 12) * 0.016));
  return {
    cx: b.x,
    cy: b.y,
    w: b.width != null && b.width > 0 ? b.width : estW,
    h: b.height != null && b.height > 0 ? b.height : estH,
  };
}

export function BubbleEditorWorkspace() {
  const queryClient = useQueryClient();
  const { albumId, filtered: galleryItems } = useCollection();
  const { data: albums = [] } = useAlbumsQuery();
  const flatAlbums = useMemo(() => flattenAlbumTree(buildAlbumTree(albums)), [albums]);

  const target = useBubbleEditorStore((s) => s.target);
  const revision = useBubbleEditorStore((s) => s.revision);
  const closeEditor = useBubbleEditorStore((s) => s.close);

  // Active item state: either a gallery artwork id, or "__detached__" for an unsaved chat tool image
  const [activeKey, setActiveKey] = useState<string>("");
  const [sourceBlobHash, setSourceBlobHash] = useState<string>("");
  const [bubbles, setBubbles] = useState<ComicBubbleItem[]>([]);
  const [font, setFont] = useState<string>("");
  const [fonts, setFonts] = useState<ComicFontOption[]>([]);
  const [selectedIdx, setSelectedIdx] = useState<number>(-1);
  const [previewUrl, setPreviewUrl] = useState<string>("");
  const [drawnCount, setDrawnCount] = useState<number>(0);
  const [drawnBoxes, setDrawnBoxes] = useState<Array<NormBox | null>>([]);
  const [rendering, setRendering] = useState(false);
  const [lookingUp, setLookingUp] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showOverlay, setShowOverlay] = useState(true);
  const [addMode, setAddMode] = useState(false);
  const [saveAlbumId, setSaveAlbumId] = useState<string>(albumId || "");
  const [recoveredMap, setRecoveredMap] = useState<Record<string, ComicBubblesProject | null>>({});

  const canvasBoxRef = useRef<HTMLDivElement | null>(null);
  const reqSeqRef = useRef(0);
  const lookupSeqRef = useRef(0);
  const skipNextAutoRenderRef = useRef(false);
  const immediateRenderRef = useRef(false);
  const drawnBoxesCacheRef = useRef<Map<string, Array<NormBox | null>>>(new Map());
  const prefetchedIdsRef = useRef<Set<string>>(new Set());
  const pendingActiveIdRef = useRef<string | null>(null);
  const draggingRef = useRef<DragState | null>(null);
  const [isDragging, setIsDragging] = useState(false);

  // 自动批量预取当前目录下所有旧版嵌字图的气泡元数据，无需逐张点击即可在文件列表直接显示「N 气泡」
  useEffect(() => {
    const missing = galleryItems.filter(
      (it) => artworkComicProject(it) === null && !prefetchedIdsRef.current.has(it.id),
    );
    if (missing.length === 0) return;
    for (const it of missing) {
      prefetchedIdsRef.current.add(it.id);
    }
    let cancelled = false;
    void Promise.all(
      missing.map(async (it) => {
        try {
          const res = await lookupComicBubbles(it.id, it.hash);
          return [it.id, res.found ? parseComicBubblesProject(res.comicBubbles) : null] as const;
        } catch {
          return [it.id, null] as const;
        }
      }),
    ).then((entries) => {
      if (cancelled) return;
      setRecoveredMap((prev) => {
        const next = { ...prev };
        for (const [id, proj] of entries) {
          next[id] = proj;
        }
        return next;
      });
    });
    return () => {
      cancelled = true;
    };
  }, [galleryItems]);

  // Load installed comic fonts once
  useEffect(() => {
    let cancelled = false;
    getComicModelsStatus()
      .then((res) => {
        if (!cancelled) setFonts(res.fonts ?? []);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  // Keep saveAlbumId synced with current album by default
  useEffect(() => {
    if (albumId) {
      setSaveAlbumId(albumId);
    } else if (!saveAlbumId && flatAlbums.length > 0) {
      setSaveAlbumId(flatAlbums[0].album.id);
    }
  }, [albumId, flatAlbums, saveAlbumId]);

  const loadArtworkIntoEditor = useCallback(
    (item: Artwork) => {
      const direct = artworkComicProject(item);
      const cached = direct ?? (item.id in recoveredMap ? recoveredMap[item.id] : undefined);
      const proj = cached ?? projectFromArtwork(item);
      const srcHash = proj?.sourceBlobHash ?? "";
      const nextFont = proj?.font ?? "";
      const nextBubbles = proj ? cloneBubbles(proj.bubbles) : [];
      const cachedBoxes = srcHash
        ? drawnBoxesCacheRef.current.get(bubbleCacheKey(srcHash, nextFont, nextBubbles))
        : undefined;

      setActiveKey(item.id);
      setSourceBlobHash(srcHash);
      setBubbles(nextBubbles);
      setFont(nextFont);
      setSelectedIdx(nextBubbles.length > 0 ? 0 : -1);
      setPreviewUrl(item.imageUrl || item.thumbUrl || "");
      setDrawnCount(nextBubbles.length);
      setDrawnBoxes(cachedBoxes ?? []);
      setError(null);
      setAddMode(false);
      // 命中缓存或无气泡时无需重绘；否则 0ms 立即获取精确绘制边界框，避免方框先错位再跳动
      skipNextAutoRenderRef.current = nextBubbles.length === 0 || Boolean(cachedBoxes);
      immediateRenderRef.current = nextBubbles.length > 0 && !cachedBoxes;

      // 若图库条目本身没有 comicBubbles 且尚未回溯过，自动从历史 Agent 对话记录中恢复
      if (!direct && !(item.id in recoveredMap)) {
        const seq = ++lookupSeqRef.current;
        setLookingUp(true);
        lookupComicBubbles(item.id, item.hash)
          .then((res) => {
            const parsed = res.found ? parseComicBubblesProject(res.comicBubbles) : null;
            setRecoveredMap((prev) => ({ ...prev, [item.id]: parsed }));
            if (seq !== lookupSeqRef.current) return;
            if (parsed) {
              const recoveredBubbles = cloneBubbles(parsed.bubbles);
              const rFont = parsed.font ?? "";
              const rCached = drawnBoxesCacheRef.current.get(
                bubbleCacheKey(parsed.sourceBlobHash, rFont, recoveredBubbles),
              );
              setSourceBlobHash(parsed.sourceBlobHash);
              setBubbles(recoveredBubbles);
              setFont(rFont);
              setSelectedIdx(recoveredBubbles.length > 0 ? 0 : -1);
              setDrawnCount(recoveredBubbles.length);
              setDrawnBoxes(rCached ?? []);
              skipNextAutoRenderRef.current = recoveredBubbles.length === 0 || Boolean(rCached);
              immediateRenderRef.current = recoveredBubbles.length > 0 && !rCached;
            }
          })
          .catch(() => {})
          .finally(() => {
            if (seq === lookupSeqRef.current) setLookingUp(false);
          });
      } else {
        setLookingUp(false);
      }
    },
    [recoveredMap],
  );

  const loadDetachedTarget = useCallback(() => {
    if (!target?.project) return;
    const srcHash = target.project.sourceBlobHash;
    const nextFont = target.project.font ?? "";
    const nextBubbles = cloneBubbles(target.project.bubbles);
    const cachedBoxes = drawnBoxesCacheRef.current.get(bubbleCacheKey(srcHash, nextFont, nextBubbles));
    setActiveKey("__detached__");
    setSourceBlobHash(srcHash);
    setBubbles(nextBubbles);
    setFont(nextFont);
    setSelectedIdx(nextBubbles.length > 0 ? 0 : -1);
    setPreviewUrl(target.previewUrl ?? "");
    setDrawnCount(nextBubbles.length);
    setDrawnBoxes(cachedBoxes ?? []);
    setError(null);
    setAddMode(false);
    skipNextAutoRenderRef.current = nextBubbles.length === 0 || Boolean(cachedBoxes);
    immediateRenderRef.current = nextBubbles.length > 0 && !cachedBoxes;
  }, [target]);

  // Apply external jump target whenever revision changes or galleryItems finish loading
  const appliedRevRef = useRef<number>(-1);
  useEffect(() => {
    if (appliedRevRef.current === revision) return;

    if (target?.artworkId) {
      const found = galleryItems.find((it) => it.id === target.artworkId);
      if (found) {
        appliedRevRef.current = revision;
        // If target also carries fresher project data, prefer it while binding to found artwork
        if (target.project) {
          setActiveKey(found.id);
          setSourceBlobHash(target.project.sourceBlobHash);
          const nextBubbles = cloneBubbles(target.project.bubbles);
          setBubbles(nextBubbles);
          setFont(target.project.font ?? "");
          setSelectedIdx(nextBubbles.length > 0 ? 0 : -1);
          setPreviewUrl(target.previewUrl || found.imageUrl || "");
          setDrawnCount(nextBubbles.length);
          setError(null);
          setAddMode(false);
          skipNextAutoRenderRef.current = Boolean(target.previewUrl || found.imageUrl);
        } else {
          loadArtworkIntoEditor(found);
        }
        return;
      }
      // If items haven't loaded yet, still show target.project immediately while keeping revision pending
      if (target.project && !sourceBlobHash) {
        loadDetachedTarget();
      }
      return;
    }

    if (target?.project) {
      appliedRevRef.current = revision;
      loadDetachedTarget();
      return;
    }

    // No explicit target: auto-pick first artwork with bubbles, else first artwork in current folder
    if (galleryItems.length > 0) {
      appliedRevRef.current = revision;
      const preferred = galleryItems.find((it) => artworkComicProject(it) !== null) ?? galleryItems[0];
      loadArtworkIntoEditor(preferred);
    }
  }, [revision, target, galleryItems, loadArtworkIntoEditor, loadDetachedTarget, sourceBlobHash]);

  // When user switches folder in AlbumSidebar, if activeKey is not in the new folder (and not detached), select first item
  useEffect(() => {
    if (activeKey === "__detached__") return;
    if (galleryItems.length === 0) return;
    if (pendingActiveIdRef.current) {
      if (galleryItems.some((it) => it.id === pendingActiveIdRef.current)) {
        pendingActiveIdRef.current = null;
      }
      return;
    }
    if (activeKey && galleryItems.some((it) => it.id === activeKey)) return;
    if (target?.artworkId && galleryItems.some((it) => it.id === target.artworkId)) return;
    const preferred = galleryItems.find((it) => artworkComicProject(it) !== null) ?? galleryItems[0];
    loadArtworkIntoEditor(preferred);
  }, [albumId, galleryItems, activeKey, target?.artworkId, loadArtworkIntoEditor]);

  const runPreview = useCallback(
    async (srcHash: string, nextBubbles: ComicBubbleItem[], nextFont: string) => {
      if (!srcHash) return;
      const seq = ++reqSeqRef.current;
      setRendering(true);
      setError(null);
      try {
        const res = await renderComicBubbles({
          sourceBlobHash: srcHash,
          bubbles: nextBubbles,
          font: nextFont || undefined,
          saveMode: "preview",
        });
        if (seq !== reqSeqRef.current) return;
        setPreviewUrl(res.url);
        setDrawnCount(res.drawnCount);
        if (Array.isArray(res.drawn) && res.width > 0 && res.height > 0) {
          let di = 0;
          const mapped: Array<NormBox | null> = nextBubbles.map((b) => {
            if (!b.text.trim()) return null;
            const info = res.drawn![di++];
            if (!info || !Array.isArray(info.bbox) || info.bbox.length < 4) return null;
            const [x1, y1, x2, y2] = info.bbox;
            return {
              cx: (x1 + x2) / 2 / res.width,
              cy: (y1 + y2) / 2 / res.height,
              w: Math.max(0.06, (x2 - x1) / res.width),
              h: Math.max(0.05, (y2 - y1) / res.height),
            };
          });
          drawnBoxesCacheRef.current.set(bubbleCacheKey(srcHash, nextFont, nextBubbles), mapped);
          setDrawnBoxes(mapped);
        }
      } catch (e) {
        if (seq !== reqSeqRef.current) return;
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        if (seq === reqSeqRef.current) setRendering(false);
      }
    },
    [],
  );

  // Debounced live preview whenever bubbles or font change (paused while dragging; 0ms on initial load)
  useEffect(() => {
    if (!sourceBlobHash || isDragging) return;
    if (skipNextAutoRenderRef.current) {
      skipNextAutoRenderRef.current = false;
      return;
    }
    const delay = immediateRenderRef.current ? 0 : 220;
    immediateRenderRef.current = false;
    const timer = window.setTimeout(() => {
      void runPreview(sourceBlobHash, bubbles, font);
    }, delay);
    return () => window.clearTimeout(timer);
  }, [sourceBlobHash, bubbles, font, isDragging, runPreview]);

  const activeArtwork = useMemo(
    () => (activeKey && activeKey !== "__detached__" ? galleryItems.find((it) => it.id === activeKey) ?? null : null),
    [activeKey, galleryItems],
  );
  const replaceArtworkId = activeArtwork?.id ?? (activeKey === "__detached__" ? target?.artworkId : undefined);
  const selected = selectedIdx >= 0 && selectedIdx < bubbles.length ? bubbles[selectedIdx] : null;
  const showDetachedEntry = Boolean(
    target?.project && (!target.artworkId || !galleryItems.some((it) => it.id === target.artworkId)),
  );

  const updateSelected = useCallback(
    (patch: Partial<ComicBubbleItem>) => {
      setBubbles((prev) => prev.map((item, i) => (i === selectedIdx ? { ...item, ...patch } : item)));
    },
    [selectedIdx],
  );

  const addBubbleAt = useCallback((x = 0.5, y = 0.5) => {
    const nb: ComicBubbleItem = {
      x: round3(clamp01(x)),
      y: round3(clamp01(y)),
      width: null,
      height: null,
      tailX: round3(clamp01(x)),
      tailY: round3(clamp01(y + 0.08, 0.02, 0.98)),
      style: "speech",
      text: "新台词",
      direction: "auto",
      fillColor: "#FFFFFF",
      borderColor: "#111111",
      textColor: null,
      fontSize: null,
      stroke: null,
    };
    setBubbles((prev) => {
      const next = [...prev, nb];
      setSelectedIdx(next.length - 1);
      return next;
    });
  }, []);

  const duplicateSelected = useCallback(() => {
    if (!selected) return;
    const copy: ComicBubbleItem = {
      ...selected,
      x: round3(clamp01(selected.x + 0.05)),
      y: round3(clamp01(selected.y + 0.05)),
      tailX: selected.tailX != null ? round3(clamp01(selected.tailX + 0.05)) : null,
      tailY: selected.tailY != null ? round3(clamp01(selected.tailY + 0.05)) : null,
    };
    setBubbles((prev) => {
      const next = [...prev, copy];
      setSelectedIdx(next.length - 1);
      return next;
    });
  }, [selected]);

  const deleteSelected = useCallback(() => {
    if (selectedIdx < 0) return;
    setBubbles((prev) => {
      const next = prev.filter((_, i) => i !== selectedIdx);
      setSelectedIdx(next.length === 0 ? -1 : Math.min(selectedIdx, next.length - 1));
      return next;
    });
  }, [selectedIdx]);

  const getNormalizedCoords = (clientX: number, clientY: number) => {
    const box = canvasBoxRef.current;
    if (!box) return null;
    const rect = box.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    const nx = round3(clamp01((clientX - rect.left) / rect.width, 0.01, 0.99));
    const ny = round3(clamp01((clientY - rect.top) / rect.height, 0.01, 0.99));
    return { nx, ny };
  };

  const getBubbleBox = useCallback(
    (b: ComicBubbleItem, i: number): NormBox => {
      const activeDrag = draggingRef.current;
      const isThisDragging = activeDrag != null && activeDrag.idx === i && activeDrag.kind !== "tail";
      if (isThisDragging) {
        const d = drawnBoxes[i];
        return {
          cx: b.x,
          cy: b.y,
          w: b.exactSize && b.width != null ? b.width : d?.w ?? estimateBubbleBox(b).w,
          h: b.exactSize && b.height != null ? b.height : d?.h ?? estimateBubbleBox(b).h,
        };
      }
      const d = drawnBoxes[i];
      if (d) {
        return {
          cx: d.cx,
          cy: d.cy,
          w: b.exactSize && b.width != null ? b.width : d.w,
          h: b.exactSize && b.height != null ? b.height : d.h,
        };
      }
      if (b.exactSize && b.width != null && b.height != null) {
        return { cx: b.x, cy: b.y, w: b.width, h: b.height };
      }
      return estimateBubbleBox(b);
    },
    [drawnBoxes],
  );

  const handlePointerDownMove = (e: React.PointerEvent<HTMLDivElement>, idx: number) => {
    e.stopPropagation();
    e.preventDefault();
    setSelectedIdx(idx);
    const pos = getNormalizedCoords(e.clientX, e.clientY);
    const b = bubbles[idx];
    if (!pos || !b) return;
    const box = getBubbleBox(b, idx);
    draggingRef.current = {
      kind: "move",
      idx,
      offsetX: pos.nx - box.cx,
      offsetY: pos.ny - box.cy,
    };
    setIsDragging(true);
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handlePointerDownResize = (
    e: React.PointerEvent<HTMLDivElement>,
    idx: number,
    handle: ResizeHandle,
  ) => {
    e.stopPropagation();
    e.preventDefault();
    setSelectedIdx(idx);
    const b = bubbles[idx];
    if (!b) return;
    const box = getBubbleBox(b, idx);
    draggingRef.current = {
      kind: "resize",
      idx,
      handle,
      left: box.cx - box.w / 2,
      right: box.cx + box.w / 2,
      top: box.cy - box.h / 2,
      bottom: box.cy + box.h / 2,
    };
    setIsDragging(true);
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handlePointerDownTail = (e: React.PointerEvent<HTMLDivElement>, idx: number) => {
    e.stopPropagation();
    e.preventDefault();
    setSelectedIdx(idx);
    draggingRef.current = { kind: "tail", idx };
    setIsDragging(true);
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handlePointerMoveHandle = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = draggingRef.current;
    if (!drag) return;
    const pos = getNormalizedCoords(e.clientX, e.clientY);
    if (!pos) return;
    setBubbles((prev) =>
      prev.map((item, i) => {
        if (i !== drag.idx) return item;
        if (drag.kind === "move") {
          return {
            ...item,
            x: round3(clamp01(pos.nx - drag.offsetX, 0.02, 0.98)),
            y: round3(clamp01(pos.ny - drag.offsetY, 0.02, 0.98)),
          };
        }
        if (drag.kind === "tail") {
          return { ...item, tailX: pos.nx, tailY: pos.ny };
        }
        // Resize with opposite-edge anchoring
        const minW = 0.06;
        const minH = 0.05;
        let { left, right, top, bottom } = drag;
        const h = drag.handle;
        if (h.includes("w")) left = Math.min(right - minW, Math.max(0.01, pos.nx));
        if (h.includes("e")) right = Math.max(left + minW, Math.min(0.99, pos.nx));
        if (h.includes("n")) top = Math.min(bottom - minH, Math.max(0.01, pos.ny));
        if (h.includes("s")) bottom = Math.max(top + minH, Math.min(0.99, pos.ny));
        const newW = round3(Math.min(0.92, Math.max(minW, right - left)));
        const newH = round3(Math.min(0.92, Math.max(minH, bottom - top)));
        const newX = round3(clamp01((left + right) / 2, 0.02, 0.98));
        const newY = round3(clamp01((top + bottom) / 2, 0.02, 0.98));
        return {
          ...item,
          x: newX,
          y: newY,
          width: newW,
          height: newH,
          exactSize: true,
        };
      }),
    );
  };

  const handlePointerUpHandle = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!draggingRef.current) return;
    draggingRef.current = null;
    setIsDragging(false);
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // ignore
    }
  };

  const handleCanvasClick = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!addMode || !sourceBlobHash) return;
    const pos = getNormalizedCoords(e.clientX, e.clientY);
    if (!pos) return;
    addBubbleAt(pos.nx, pos.ny);
    setAddMode(false);
  };

  const handleSave = async (mode: "replace" | "save_new") => {
    if (saving || !sourceBlobHash) return;
    if (mode === "save_new" && !saveAlbumId) {
      pushToast("请先选择保存目录", "warn");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const res = await renderComicBubbles({
        sourceBlobHash,
        bubbles,
        font: font || undefined,
        saveMode: mode,
        targetAlbumId: mode === "save_new" ? saveAlbumId : undefined,
        replaceArtworkId: mode === "replace" ? replaceArtworkId : undefined,
      });
      setPreviewUrl(res.url);
      if (mode === "replace" && res.item && typeof res.item.id === "string" && res.item.id) {
        const newId = res.item.id;
        pendingActiveIdRef.current = newId;
        setActiveKey(newId);
        setRecoveredMap((prev) => ({ ...prev, [newId]: res.comicBubbles }));
      }
      void queryClient.invalidateQueries({ queryKey: queryKeys.albums });
      void queryClient.invalidateQueries({ queryKey: ["items"] });
      void queryClient.invalidateQueries({ queryKey: queryKeys.history });
      pushToast(mode === "replace" ? "已覆盖更新原图" : "已另存为新图到图库", "ok");
      target?.onSaved?.(res);
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
      pushToast(`保存失败：${msg}`, "error");
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="be-workspace" aria-label="漫画气泡二次编辑工作区">
      {/* 左侧（黄色框）：当前目录文件列表 */}
      <aside className="be-file-rail" aria-label="文件列表">
        <div className="be-rail-head">
          <span>文件列表</span>
          <span className="be-rail-count">{galleryItems.length} 张</span>
        </div>
        <div className="be-rail-list">
          {showDetachedEntry && (
            <button
              type="button"
              className={`be-file-item${activeKey === "__detached__" ? " active" : ""}`}
              onClick={loadDetachedTarget}
            >
              <div className="be-file-thumb">
                {(target?.previewUrl || previewUrl) && (
                  <img src={target?.previewUrl || previewUrl} alt="当前对话嵌字图" />
                )}
                <span className="be-file-page">对话</span>
              </div>
              <div className="be-file-meta">
                <span className="be-file-name">当前对话嵌字图</span>
                <span className="be-file-sub">
                  <span className="be-file-badge">{target?.project?.bubbles.length ?? 0} 气泡</span>
                </span>
              </div>
            </button>
          )}

          {galleryItems.length === 0 && !showDetachedEntry ? (
            <div className="be-rail-empty">当前目录暂无图片</div>
          ) : (
            galleryItems.map((it, idx) => {
              const proj = artworkComicProject(it) ?? recoveredMap[it.id] ?? null;
              const pageCode = `P${String(idx + 1).padStart(2, "0")}`;
              const isAct = activeKey === it.id;
              return (
                <button
                  key={it.id}
                  type="button"
                  className={`be-file-item${isAct ? " active" : ""}`}
                  title={it.name}
                  onClick={() => loadArtworkIntoEditor(it)}
                >
                  <div className="be-file-thumb">
                    <img src={it.thumbUrl || it.imageUrl} alt={it.name} loading="lazy" />
                    <span className="be-file-page">{pageCode}</span>
                  </div>
                  <div className="be-file-meta">
                    <span className="be-file-name">{it.name || pageCode}</span>
                    <span className="be-file-sub">
                      {proj ? (
                        <span className="be-file-badge">{proj.bubbles.length} 气泡</span>
                      ) : (
                        <span>原图</span>
                      )}
                    </span>
                  </div>
                </button>
              );
            })
          )}
        </div>
      </aside>

      {/* 中间（红色框）：图片查看与拖拽画布 */}
      <div className="be-stage-col">
        <div className="be-stage-bar">
          <div className="be-stage-bar-group">
            <button type="button" className="be-pill-btn" onClick={closeEditor} title="退出气泡编辑，返回图库">
              <ArrowLeft size={13} /> 返回图库
            </button>
            <button
              type="button"
              className={`be-pill-btn${showOverlay ? " active" : ""}`}
              onClick={() => setShowOverlay((v) => !v)}
            >
              {showOverlay ? "隐藏锚点" : "显示锚点"}
            </button>
            <button
              type="button"
              className={`be-pill-btn${addMode ? " active" : ""}`}
              disabled={!sourceBlobHash}
              onClick={() => setAddMode((v) => !v)}
            >
              {addMode ? "点击画面放置气泡…" : "+ 点击画面新增"}
            </button>
            <button
              type="button"
              className="be-pill-btn"
              disabled={rendering || !sourceBlobHash}
              onClick={() => void runPreview(sourceBlobHash, bubbles, font)}
            >
              刷新预览
            </button>
          </div>
          <div className={`be-status-badge${error ? " error" : ""}`}>
            {error
              ? `错误：${error}`
              : lookingUp
                ? "正在从历史对话回溯气泡…"
                : !sourceBlobHash
                  ? "请从左侧选择图片"
                  : rendering
                    ? "正在重绘预览…"
                    : `共 ${bubbles.length} 个气泡（已渲染 ${drawnCount}）`}
          </div>
        </div>

        <div className="be-stage-viewport">
          <div
            ref={canvasBoxRef}
            className={`be-canvas-box${addMode ? " add-mode" : ""}`}
            onClick={handleCanvasClick}
          >
            {previewUrl ? (
              <img className="be-canvas-img" src={previewUrl} alt="气泡预览" draggable={false} />
            ) : (
              <div style={{ padding: "80px 100px", color: "var(--ink-4)", fontSize: 13 }}>
                {rendering ? "正在渲染底图预览…" : "从左侧列表选择一张图片开始查看或编辑气泡"}
              </div>
            )}

            {showOverlay && previewUrl && (
              <>
                <svg className="be-overlay-svg" aria-hidden="true">
                  {bubbles.map((b, i) => {
                    if (b.tailX == null || b.tailY == null) return null;
                    const isSel = i === selectedIdx;
                    return (
                      <line
                        key={`line-${i}`}
                        x1={`${b.x * 100}%`}
                        y1={`${b.y * 100}%`}
                        x2={`${b.tailX * 100}%`}
                        y2={`${b.tailY * 100}%`}
                        stroke={isSel ? "#fde047" : "rgba(255,255,255,0.85)"}
                        strokeWidth={isSel ? 2 : 1.5}
                        strokeDasharray="4 3"
                      />
                    );
                  })}
                </svg>

                {bubbles.map((b, i) => {
                  const isSel = i === selectedIdx;
                  const hasExactBox =
                    isDragging ||
                    !b.text.trim() ||
                    (b.exactSize && b.width != null && b.height != null) ||
                    drawnBoxes[i] != null;
                  if (!hasExactBox) return null;
                  const box = getBubbleBox(b, i);
                  const leftPct = (box.cx - box.w / 2) * 100;
                  const topPct = (box.cy - box.h / 2) * 100;
                  return (
                    <div key={`handles-${i}`}>
                      {b.tailX != null && b.tailY != null && (
                        <div
                          className={`be-handle-tail${isSel ? " selected" : ""}`}
                          style={{ left: `${b.tailX * 100}%`, top: `${b.tailY * 100}%` }}
                          title={`气泡 #${i + 1} 尾巴尖端 (${b.tailX.toFixed(2)}, ${b.tailY.toFixed(2)})`}
                          onPointerDown={(e) => handlePointerDownTail(e, i)}
                          onPointerMove={handlePointerMoveHandle}
                          onPointerUp={handlePointerUpHandle}
                          onPointerCancel={handlePointerUpHandle}
                          onClick={(e) => e.stopPropagation()}
                        />
                      )}
                      <div
                        className={`be-bbox${isSel ? " selected" : ""}`}
                        style={{
                          left: `${leftPct}%`,
                          top: `${topPct}%`,
                          width: `${box.w * 100}%`,
                          height: `${box.h * 100}%`,
                        }}
                        title={`气泡 #${i + 1} · 拖拽框内移动，拖拽边框或角点缩放`}
                        onPointerDown={(e) => handlePointerDownMove(e, i)}
                        onPointerMove={handlePointerMoveHandle}
                        onPointerUp={handlePointerUpHandle}
                        onPointerCancel={handlePointerUpHandle}
                        onClick={(e) => e.stopPropagation()}
                      >
                        <span className="be-bbox-badge">#{i + 1}</span>
                        {EDGE_HANDLES.map((edge) => (
                          <div
                            key={edge}
                            className={`be-edge be-edge-${edge}`}
                            onPointerDown={(e) => handlePointerDownResize(e, i, edge)}
                            onPointerMove={handlePointerMoveHandle}
                            onPointerUp={handlePointerUpHandle}
                            onPointerCancel={handlePointerUpHandle}
                            onClick={(e) => e.stopPropagation()}
                          />
                        ))}
                        {isSel &&
                          RESIZE_HANDLES.map((h) => (
                            <div
                              key={h}
                              className={`be-resize-dot be-resize-${h}`}
                              onPointerDown={(e) => handlePointerDownResize(e, i, h)}
                              onPointerMove={handlePointerMoveHandle}
                              onPointerUp={handlePointerUpHandle}
                              onPointerCancel={handlePointerUpHandle}
                              onClick={(e) => e.stopPropagation()}
                            />
                          ))}
                      </div>
                    </div>
                  );
                })}
              </>
            )}
          </div>
        </div>
      </div>

      {/* 右侧（蓝色框）：编辑参数面板 */}
      <aside className="be-inspector" aria-label="气泡参数编辑面板">
        <div className="be-inspector-scroll">
          <div className="be-section">
            <div className="be-section-head">
              <span>气泡列表 ({bubbles.length})</span>
              <div style={{ display: "flex", gap: 4 }}>
                <button
                  type="button"
                  className="be-pill-btn"
                  disabled={!sourceBlobHash}
                  onClick={() => addBubbleAt(0.5, 0.5)}
                >
                  + 新增
                </button>
                <button
                  type="button"
                  className="be-pill-btn"
                  disabled={!selected}
                  onClick={duplicateSelected}
                >
                  复制
                </button>
                <button
                  type="button"
                  className="be-pill-btn"
                  disabled={!selected}
                  onClick={deleteSelected}
                  style={{ color: selected ? "var(--zhu)" : undefined }}
                >
                  删除
                </button>
              </div>
            </div>
            <div className="be-bubble-list">
              {bubbles.length === 0 ? (
                <div style={{ fontSize: 11.5, color: "var(--ink-4)", padding: "6px 2px" }}>
                  {sourceBlobHash
                    ? "当前图片暂无气泡，可点击「+ 新增」或「+ 点击画面新增」直接添加。"
                    : "请选择图片"}
                </div>
              ) : (
                bubbles.map((b, i) => (
                  <button
                    key={i}
                    type="button"
                    className={`be-bubble-row${i === selectedIdx ? " selected" : ""}`}
                    onClick={() => setSelectedIdx(i)}
                  >
                    <span className="be-bubble-num">{i + 1}</span>
                    <span className="be-bubble-preview">{b.text.replace(/\n/g, " ") || "（空台词）"}</span>
                    <span className="be-bubble-tag">{styleLabel(b.style)}</span>
                  </button>
                ))
              )}
            </div>
          </div>

          <div className="be-field">
            <label className="be-label" htmlFor="be-font-select">
              全局字体
            </label>
            <select
              id="be-font-select"
              className="be-select"
              value={font}
              onChange={(e) => setFont(e.target.value)}
            >
              <option value="">跟随系统设置默认字体</option>
              {fonts.map((f) => (
                <option key={f.id} value={f.id}>
                  {f.label} ({f.source === "custom" ? "自定义" : "系统"})
                </option>
              ))}
            </select>
          </div>

          {selected && (
            <>
              <div className="be-field">
                <label className="be-label" htmlFor="be-text-input">
                  <span>台词文本（气泡 #{selectedIdx + 1}）</span>
                  <span>支持换行</span>
                </label>
                <textarea
                  id="be-text-input"
                  className="be-textarea"
                  value={selected.text}
                  onChange={(e) => updateSelected({ text: e.target.value })}
                  placeholder="输入台词内容…"
                />
              </div>

              <div className="be-field">
                <span className="be-label">气泡样式</span>
                <div className="be-seg-grid">
                  {STYLE_OPTIONS.map((opt) => (
                    <button
                      key={opt.value}
                      type="button"
                      className={`be-seg-btn${selected.style === opt.value ? " active" : ""}`}
                      onClick={() => updateSelected({ style: opt.value })}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="be-field">
                <span className="be-label">排版方向</span>
                <div className="be-seg-grid">
                  {DIR_OPTIONS.map((opt) => (
                    <button
                      key={opt.value}
                      type="button"
                      className={`be-seg-btn${selected.direction === opt.value ? " active" : ""}`}
                      onClick={() => updateSelected({ direction: opt.value })}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="be-field">
                <span className="be-label">
                  <span>气泡尾巴</span>
                  <button
                    type="button"
                    className="be-pill-btn"
                    onClick={() => {
                      if (selected.tailX != null && selected.tailY != null) {
                        updateSelected({ tailX: null, tailY: null });
                      } else {
                        updateSelected({
                          tailX: round3(clamp01(selected.x)),
                          tailY: round3(clamp01(selected.y + 0.09, 0.02, 0.98)),
                        });
                      }
                    }}
                  >
                    {selected.tailX != null && selected.tailY != null ? "移除尾巴" : "+ 添加尾巴"}
                  </button>
                </span>
              </div>

              <div className="be-field">
                <span className="be-label">快捷配色</span>
                <div className="be-presets">
                  {COLOR_PRESETS.map((p) => (
                    <button
                      key={p.label}
                      type="button"
                      className="be-preset-chip"
                      onClick={() =>
                        updateSelected({
                          fillColor: p.fill,
                          borderColor: p.border,
                          textColor: p.text,
                        })
                      }
                    >
                      <span className="be-swatch" style={{ background: p.fill, borderColor: p.border }} />
                      {p.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="be-grid-3">
                <div className="be-field">
                  <span className="be-label">底色</span>
                  <div className="be-color-row">
                    <input
                      type="color"
                      className="be-color-picker"
                      value={selected.fillColor || "#FFFFFF"}
                      onChange={(e) => updateSelected({ fillColor: e.target.value })}
                    />
                    <input
                      className="be-input"
                      value={selected.fillColor}
                      onChange={(e) => updateSelected({ fillColor: e.target.value })}
                    />
                  </div>
                </div>
                <div className="be-field">
                  <span className="be-label">边框</span>
                  <div className="be-color-row">
                    <input
                      type="color"
                      className="be-color-picker"
                      value={selected.borderColor || "#111111"}
                      onChange={(e) => updateSelected({ borderColor: e.target.value })}
                    />
                    <input
                      className="be-input"
                      value={selected.borderColor}
                      onChange={(e) => updateSelected({ borderColor: e.target.value })}
                    />
                  </div>
                </div>
                <div className="be-field">
                  <span className="be-label">文字</span>
                  <div className="be-color-row">
                    <input
                      type="color"
                      className="be-color-picker"
                      value={selected.textColor || "#111111"}
                      onChange={(e) => updateSelected({ textColor: e.target.value })}
                    />
                    <input
                      className="be-input"
                      placeholder="自动"
                      value={selected.textColor ?? ""}
                      onChange={(e) => updateSelected({ textColor: e.target.value.trim() || null })}
                    />
                  </div>
                </div>
              </div>

              <div className="be-grid-3">
                <div className="be-field">
                  <span className="be-label">宽度</span>
                  <input
                    className="be-input"
                    type="number"
                    step="0.01"
                    min="0.06"
                    max="0.7"
                    placeholder="自动"
                    value={selected.width ?? ""}
                    onChange={(e) => {
                      const v = parseFloat(e.target.value);
                      const nextW = Number.isFinite(v) ? v : null;
                      updateSelected({
                        width: nextW,
                        exactSize: nextW != null || selected.height != null,
                      });
                    }}
                  />
                </div>
                <div className="be-field">
                  <span className="be-label">高度</span>
                  <input
                    className="be-input"
                    type="number"
                    step="0.01"
                    min="0.05"
                    max="0.92"
                    placeholder="自动"
                    value={selected.height ?? ""}
                    onChange={(e) => {
                      const v = parseFloat(e.target.value);
                      const nextH = Number.isFinite(v) ? v : null;
                      updateSelected({
                        height: nextH,
                        exactSize: selected.width != null || nextH != null,
                      });
                    }}
                  />
                </div>
                <div className="be-field">
                  <span className="be-label">字号 px</span>
                  <input
                    className="be-input"
                    type="number"
                    step="1"
                    min="10"
                    max="120"
                    placeholder="自动"
                    value={selected.fontSize ?? ""}
                    onChange={(e) => {
                      const v = parseFloat(e.target.value);
                      updateSelected({ fontSize: Number.isFinite(v) ? v : null });
                    }}
                  />
                </div>
              </div>

              <div className="be-grid-2">
                <div className="be-field">
                  <span className="be-label">中心 X (0~1)</span>
                  <input
                    className="be-input"
                    type="number"
                    step="0.01"
                    min="0.01"
                    max="0.99"
                    value={selected.x}
                    onChange={(e) => {
                      const v = parseFloat(e.target.value);
                      if (Number.isFinite(v)) updateSelected({ x: round3(clamp01(v)) });
                    }}
                  />
                </div>
                <div className="be-field">
                  <span className="be-label">中心 Y (0~1)</span>
                  <input
                    className="be-input"
                    type="number"
                    step="0.01"
                    min="0.01"
                    max="0.99"
                    value={selected.y}
                    onChange={(e) => {
                      const v = parseFloat(e.target.value);
                      if (Number.isFinite(v)) updateSelected({ y: round3(clamp01(v)) });
                    }}
                  />
                </div>
              </div>

              <label className="be-check-row">
                <input
                  type="checkbox"
                  checked={Boolean(selected.stroke)}
                  onChange={(e) => updateSelected({ stroke: e.target.checked })}
                />
                <span>开启文字描边</span>
              </label>
            </>
          )}
        </div>

        <footer className="be-inspector-foot">
          <div className="be-field">
            <label className="be-label" htmlFor="be-save-album">
              另存目录
            </label>
            <select
              id="be-save-album"
              className="be-select"
              value={saveAlbumId}
              onChange={(e) => setSaveAlbumId(e.target.value)}
            >
              {flatAlbums.map(({ album }) => (
                <option key={album.id} value={album.id}>
                  {getAlbumPathLabel(albums, album.id)}
                </option>
              ))}
            </select>
          </div>
          <div className="be-inspector-foot-actions">
            <button
              type="button"
              className="btn"
              disabled={saving || rendering || !sourceBlobHash}
              onClick={() => void handleSave("save_new")}
            >
              {saving ? "保存中…" : "另存为新图"}
            </button>
            {replaceArtworkId && (
              <button
                type="button"
                className="btn btn-primary"
                disabled={saving || rendering || !sourceBlobHash}
                onClick={() => void handleSave("replace")}
              >
                {saving ? "更新中…" : "覆盖更新原图"}
              </button>
            )}
          </div>
        </footer>
      </aside>
    </div>
  );
}
