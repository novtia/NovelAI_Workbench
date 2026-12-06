import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useQuery } from "@tanstack/react-query";
import { galleryApi } from "@/api";
import { artistLibraryNames, indexArtistPreviews, isSingleArtistAlbum, queryKeys, stripArtist, tagKey } from "@/data";
import type { Artwork } from "@/data/types";
import { getSettings, useAlbumsQuery, useArtistQuickGen, useSession } from "@/state";
import { BasketAddButton } from "./BasketAddButton";

type HoverState = {
  name: string;
  key: string;
  items: Artwork[];
  index: number;
  rect: DOMRect;
};

type ArtistHoverApi = {
  show: (name: string, rect: DOMRect) => void;
  delayHide: () => void;
  cancelHide: () => void;
};

const ArtistHoverContext = createContext<ArtistHoverApi | null>(null);
/** 鼠标停留在画师名上多久后弹出预览：避免鼠标划过时误触发。 */
const SHOW_MS = 450;
/** 鼠标离开画师名后多久收起预览：要留够时间把鼠标从画师名挪到预览图上（比如点「生成」按钮）。 */
const HIDE_MS = 450;

const noop: ArtistHoverApi = {
  show() {},
  delayHide() {},
  cancelHide() {},
};

let libraryArmed = false;
const libraryArmers = new Set<() => void>();

/** 第一次进入提示词输入框时才去拉「单画师」库。 */
export function armArtistLibrary() {
  if (libraryArmed) return;
  libraryArmed = true;
  libraryArmers.forEach((fn) => fn());
}

const NO_ITEMS: Artwork[] = [];

const NamesContext = createContext<string[]>([]);
const PreviewsContext = createContext<Map<string, Artwork[]>>(new Map());

function useSingleArtistItems(enabled: boolean) {
  const albumsQ = useAlbumsQuery();
  const album = (albumsQ.data || []).find(isSingleArtistAlbum);
  const itemsQ = useQuery({
    queryKey: queryKeys.items(album?.id || "_none_"),
    queryFn: () => galleryApi.listItems(album!.id),
    enabled: enabled && Boolean(album?.id),
  });
  // ready：单画师库已经加载完，「没有这位画师」的判断才可信。
  return { items: itemsQ.data || NO_ITEMS, ready: Boolean(album?.id) && itemsQ.isSuccess };
}

/** 图库里选中的测试集图片：悬停预览要显示测试集画面。 */
function useTestSetItems() {
  const testSetId = useSession((s) => s.testSetId);
  const itemsQ = useQuery({
    queryKey: queryKeys.items(testSetId || "_none_"),
    queryFn: () => galleryApi.listItems(testSetId),
    enabled: Boolean(testSetId),
  });
  return testSetId ? itemsQ.data || NO_ITEMS : NO_ITEMS;
}

/** 画师 tagKey -> 测试图（最新在前），联想列表右侧预览用。 */
export function useArtistPreviews() {
  return useContext(PreviewsContext);
}

/** 「单画师」库里去重后的画师名，输入联想用。 */
export function useArtistLibrary() {
  return useContext(NamesContext);
}

export function useArtistHover() {
  return useContext(ArtistHoverContext) || noop;
}

export function ArtistHoverProvider({ children }: { children: ReactNode }) {
  const [armed, setArmed] = useState(libraryArmed);
  useEffect(() => {
    if (libraryArmed) return;
    const fn = () => setArmed(true);
    libraryArmers.add(fn);
    return () => {
      libraryArmers.delete(fn);
    };
  }, []);
  const testSetId = useSession((s) => s.testSetId);
  // 选了测试集时也要有默认图，用来给没有皮肤的画师兜底。
  const { items, ready } = useSingleArtistItems(armed || Boolean(testSetId));
  const quick = useArtistQuickGen();
  const names = useMemo(() => artistLibraryNames(items), [items]);
  const testItems = useTestSetItems();
  // 测试集是皮肤：有皮肤的画师先显示测试集里的画面，其余（以及皮肤之后）是「单画师」库里的默认图。
  const previews = useMemo(() => {
    const base = indexArtistPreviews(items);
    if (!testSetId) return base;
    const merged = new Map(base);
    for (const [key, list] of indexArtistPreviews(testItems)) merged.set(key, [...list, ...(base.get(key) || [])]);
    return merged;
  }, [testSetId, testItems, items]);
  const [state, setState] = useState<HoverState | null>(null);
  const showTimer = useRef(0);
  const pendingShow = useRef<{ key: string; name: string; rect: DOMRect } | null>(null);
  const hideTimer = useRef(0);
  const stateRef = useRef(state);
  const previewsRef = useRef(previews);
  const readyRef = useRef(ready);
  stateRef.current = state;
  previewsRef.current = previews;
  readyRef.current = ready;

  const cancelShow = useCallback(() => {
    window.clearTimeout(showTimer.current);
    showTimer.current = 0;
    pendingShow.current = null;
  }, []);

  const cancelHide = useCallback(() => {
    window.clearTimeout(hideTimer.current);
    hideTimer.current = 0;
  }, []);

  const delayHide = useCallback(() => {
    cancelShow();
    cancelHide();
    hideTimer.current = window.setTimeout(() => setState(null), HIDE_MS);
  }, [cancelShow, cancelHide]);

  const commitShow = useCallback((name: string, key: string, rect: DOMRect) => {
    const items = previewsRef.current.get(key) || [];
    if (!key || !getSettings().gallery.hoverPreview) {
      setState(null);
      return;
    }
    if (!items.length && !readyRef.current) {
      // 单画师库还没加载：先去拉，加载完下一次鼠标移动就能判断有没有图。
      armArtistLibrary();
      setState(null);
      return;
    }
    setState((prev) => {
      if (
        prev?.key === key &&
        Math.abs(prev.rect.left - rect.left) < 4 &&
        Math.abs(prev.rect.top - rect.top) < 4 &&
        Math.abs(prev.rect.width - rect.width) < 4
      ) {
        return prev;
      }
      if (prev?.key === key) return { ...prev, name, rect, items };
      return { name, key, items, index: 0, rect };
    });
  }, []);

  const show = useCallback(
    (name: string, rect: DOMRect) => {
      const key = tagKey(name);
      cancelHide();
      if (!key || !getSettings().gallery.hoverPreview) {
        cancelShow();
        setState(null);
        return;
      }
      const items = previewsRef.current.get(key) || [];
      if (!items.length && !readyRef.current) {
        cancelShow();
        armArtistLibrary();
        setState(null);
        return;
      }
      // 已在显示当前画师：直接保持/更新位置，无需重新延迟。
      if (stateRef.current?.key === key) {
        cancelShow();
        commitShow(name, key, rect);
        return;
      }
      // 正在等待显示同一画师：仅刷新坐标，不重置倒计时，避免鼠标微动导致一直弹不出。
      if (pendingShow.current?.key === key && showTimer.current) {
        pendingShow.current = { key, name, rect };
        return;
      }
      cancelShow();
      pendingShow.current = { key, name, rect };
      showTimer.current = window.setTimeout(() => {
        const next = pendingShow.current;
        showTimer.current = 0;
        pendingShow.current = null;
        if (!next) return;
        commitShow(next.name, next.key, next.rect);
      }, SHOW_MS);
    },
    [cancelHide, cancelShow, commitShow],
  );

  useEffect(() => {
    setState((prev) => {
      if (!prev) return prev;
      const items = previews.get(prev.key) || [];
      if (!items.length && !readyRef.current) return null;
      return { ...prev, items, index: Math.max(0, Math.min(prev.index, items.length - 1)) };
    });
  }, [previews]);

  useEffect(() => {
    if (!state) return;
    function onWheel(e: WheelEvent) {
      const cur = stateRef.current;
      if (!cur || cur.items.length < 2) return;
      const t = e.target as HTMLElement | null;
      if (!t?.closest("[data-artist-hover], .artist-hover-pop")) return;
      e.preventDefault();
      const dir = e.deltaY > 0 ? 1 : -1;
      const n = cur.items.length;
      setState((prev) => (prev ? { ...prev, index: (prev.index + dir + n) % n } : prev));
    }
    window.addEventListener("wheel", onWheel, { passive: false });
    return () => window.removeEventListener("wheel", onWheel);
  }, [Boolean(state)]);

  useEffect(
    () => () => {
      window.clearTimeout(showTimer.current);
      window.clearTimeout(hideTimer.current);
    },
    [],
  );

  const api = useMemo<ArtistHoverApi>(() => ({ show, delayHide, cancelHide }), [show, delayHide, cancelHide]);

  return (
    <NamesContext.Provider value={names}>
      <PreviewsContext.Provider value={previews}>
        <ArtistHoverContext.Provider value={api}>
          {children}
          <ArtistHoverPop
            state={state}
            onEnter={cancelHide}
            onLeave={delayHide}
            pending={Boolean(state && quick.pending.has(state.key))}
            onGenerate={(name) => void quick.generate(name)}
          />
        </ArtistHoverContext.Provider>
      </PreviewsContext.Provider>
    </NamesContext.Provider>
  );
}

export function ArtistHoverTrigger({
  name,
  children,
  className,
}: {
  name: string;
  children: ReactNode;
  className?: string;
}) {
  const hover = useArtistHover();
  if (!name) return children;
  return (
    <span
      className={`artist-tok${className ? ` ${className}` : ""}`}
      data-artist-hover=""
      onMouseEnter={(e) => hover.show(name, e.currentTarget.getBoundingClientRect())}
      onMouseMove={(e) => hover.show(name, e.currentTarget.getBoundingClientRect())}
      onMouseLeave={() => hover.delayHide()}
    >
      {children}
    </span>
  );
}

/** 预览只贴在画师名左侧或右侧：哪边放得下用哪边，两边都够就用更宽的一边。不改到上下。 */
function placePop(rect: DOMRect, w: number, h: number) {
  const gap = 10;
  const edge = 8;
  const spaceRight = window.innerWidth - rect.right - gap;
  const spaceLeft = rect.left - gap;
  const left = spaceRight >= w || spaceRight >= spaceLeft ? rect.right + gap : rect.left - gap - w;
  let top = rect.top + rect.height / 2 - h / 2;
  top = Math.max(edge, Math.min(top, window.innerHeight - h - edge));
  return {
    left: Math.max(edge, Math.min(left, window.innerWidth - w - edge)),
    top,
  };
}

function ArtistHoverPop({
  state,
  onEnter,
  onLeave,
  pending,
  onGenerate,
}: {
  state: HoverState | null;
  onEnter: () => void;
  onLeave: () => void;
  pending: boolean;
  onGenerate: (name: string) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);

  useLayoutEffect(() => {
    if (!state) {
      setPos(null);
      return;
    }
    if (!ref.current) return;
    setPos(placePop(state.rect, ref.current.offsetWidth, ref.current.offsetHeight));
  }, [state]);

  if (!state) return null;
  const item = state.items[state.index];
  const missing = state.items.length === 0;
  if (!item && !missing) return null;
  const shown = pos || placePop(state.rect, 220, 260);
  return createPortal(
    <div
      ref={ref}
      className="artist-hover-pop"
      style={{ left: shown.left, top: shown.top }}
      onMouseEnter={onEnter}
      onMouseLeave={onLeave}
    >
      <div className="cap">
        <span>{`artist:${stripArtist(state.name)}`}</span>
        {state.items.length > 1 && (
          <span className="idx">
            {state.index + 1}/{state.items.length}
          </span>
        )}
      </div>
      {missing || !item ? (
        <div className="pop-img pop-empty">
          {pending ? (
            <>
              <span className="load-dots" aria-label="生成中">
                <i />
                <i />
                <i />
              </span>
              <span className="pe-text pe-busy">正在生成，完成后自动存进单画师</span>
            </>
          ) : (
            <>
              <span className="pe-text">单画师图库里还没有这位画师的图</span>
              <button type="button" className="btn btn-primary pe-btn" onClick={() => onGenerate(state.name)}>
                添加到单画师并生成
              </button>
            </>
          )}
          <BasketAddButton className="on-image" names={[state.name]} />
        </div>
      ) : (
        <div className="pop-img">
          <img src={item.thumbUrl} alt="" width={item.width || undefined} height={item.height || undefined} />
          <BasketAddButton className="on-image" names={[state.name]} />
        </div>
      )}
    </div>,
    document.body,
  );
}
