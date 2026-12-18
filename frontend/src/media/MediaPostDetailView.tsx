import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  ArrowLeft,
  Copy,
  ExternalLink,
  FolderPlus,
  ShoppingBasket,
  Sparkles,
  UserPlus,
} from "lucide-react";
import { mediaApi } from "@/api";
import { focusStudioTab } from "@/state/agentBridge";
import {
  buildArtistGrabMeta,
  copyText,
  formFromMeta,
  isSingleArtistAlbum,
  mediaProxyImageUrl,
  mergeStudioForm,
  queryKeys,
  resolvePostArtists,
  SINGLE_ARTIST_ALBUM_ID,
  writeStudioShotDrag,
  type MediaPost,
  type MediaPostPage,
} from "@/data";
import { fitCamera, zoomAt, type Box, type Camera } from "@/data/studioCanvas";
import { IconExpand } from "@/generation/components/icons";
import {
  pushToast,
  useAlbumsQuery,
  useBasketActions,
  useMediaPostDetailQuery,
  useMediaStore,
  useSession,
  useStudioStore,
  useTabs,
  type MediaAiTypeFilter,
} from "@/state";

type AiMetaMode = "readable" | "json" | "instruction";
type Pan = { id: number; sx: number; sy: number; cam: Camera; moved: boolean };

function extractCharPrompts(
  params?: Record<string, unknown>,
): Array<{ prompt: string; uc: string; pos?: string }> {
  if (!params || typeof params !== "object") return [];
  const v4Prompt = params.v4_prompt as Record<string, unknown> | undefined;
  const v4Neg = params.v4_negative_prompt as Record<string, unknown> | undefined;
  const posChars = (v4Prompt?.caption as Record<string, unknown> | undefined)
    ?.char_captions;
  const negChars = (v4Neg?.caption as Record<string, unknown> | undefined)
    ?.char_captions;
  if (!Array.isArray(posChars)) return [];
  return posChars
    .map((item, idx) => {
      const obj = item && typeof item === "object" ? (item as Record<string, unknown>) : {};
      const p = String(obj.char_caption || "").trim();
      const centers = Array.isArray(obj.centers) ? obj.centers : [];
      const c0 = centers[0] as Record<string, unknown> | undefined;
      const pos =
        c0 && c0.x != null && c0.y != null
          ? `(${Number(c0.x).toFixed(2)}, ${Number(c0.y).toFixed(2)})`
          : undefined;
      const negItem = Array.isArray(negChars) ? negChars[idx] : null;
      const u =
        negItem && typeof negItem === "object"
          ? String((negItem as Record<string, unknown>).char_caption || "").trim()
          : "";
      return { prompt: p, uc: u, pos };
    })
    .filter((c) => c.prompt || c.uc);
}

function formatInstructionText(page: MediaPostPage, post: MediaPost): string {
  const params = page.params || post.rawParams || {};
  const lines: string[] = [];
  if (page.prompt) {
    lines.push(`Positive Prompt:\n${page.prompt}`);
  }
  const chars = extractCharPrompts(params);
  chars.forEach((c, idx) => {
    lines.push(
      `Character #${idx + 1}${c.pos ? ` ${c.pos}` : ""}:\n${c.prompt}${c.uc ? `\nUC: ${c.uc}` : ""}`,
    );
  });
  if (page.negativePrompt) {
    lines.push(`Negative Prompt (UC):\n${page.negativePrompt}`);
  }
  const metaParts: string[] = [];
  if (page.model || post.model) metaParts.push(`Model: ${page.model || post.model}`);
  if (params.steps != null) metaParts.push(`Steps: ${String(params.steps)}`);
  if (params.scale != null) metaParts.push(`CFG: ${String(params.scale)}`);
  if (params.sampler) metaParts.push(`Sampler: ${String(params.sampler)}`);
  if (params.noise_schedule) metaParts.push(`Schedule: ${String(params.noise_schedule)}`);
  if (params.seed != null) metaParts.push(`Seed: ${String(params.seed)}`);
  if (params.width && params.height) {
    metaParts.push(`Size: ${String(params.width)} × ${String(params.height)}`);
  }
  if (metaParts.length) {
    lines.push(metaParts.join(" | "));
  }
  return lines.join("\n\n");
}

function formatPostDate(raw?: string): string {
  const s = (raw || "").trim();
  if (!s) return "";
  // 兼容 ISO8601（如 2026-12-18T14:55:10+09:00 / 2026-12-18T14:55:10Z）与标准空格格式
  const m = s.match(/^(\d{4}-\d{2}-\d{2})[T\s](\d{2}:\d{2}:\d{2})/);
  if (m) return `${m[1]} ${m[2]}`;
  return s;
}

function formatAiTagSearchQuery(tag: string): string {
  const clean = tag.trim();
  if (!clean) return "";
  return /\s/.test(clean) ? `"${clean}"` : clean;
}

function Field({ label, value }: { label: string; value: string }) {
  return (
    <div className="album-field">
      <div className="k">{label}</div>
      <div className="v">{value}</div>
    </div>
  );
}

/**
 * 中间画布：与收藏夹详细页 `AlbumCanvas` 完全一致的交互——
 * 支持滚轮缩放、左/中键拖拽平移、双击适应窗口。
 */
function MediaDetailCanvas({
  src,
  width,
  height,
  pageKey,
}: {
  src: string;
  width: number;
  height: number;
  pageKey: string;
}) {
  const [naturalSize, setNaturalSize] = useState<{ w: number; h: number } | null>(
    null,
  );
  useEffect(() => {
    setNaturalSize(null);
  }, [pageKey]);

  const w = naturalSize?.w || width || 832;
  const h = naturalSize?.h || height || 1216;
  const box = useMemo<Box>(
    () => ({ x: -w / 2, y: -h / 2, w, h }),
    [w, h],
  );

  const viewRef = useRef<HTMLDivElement>(null);
  const [cam, setCam] = useState<Camera>({ x: 0, y: 0, z: 1 });
  const camRef = useRef(cam);
  camRef.current = cam;
  const pan = useRef<Pan | null>(null);
  const ready = useRef(false);
  const [ease, setEase] = useState(false);
  const easeRef = useRef(false);
  const boxRef = useRef(box);
  boxRef.current = box;

  function viewSize() {
    const el = viewRef.current;
    return { w: el?.clientWidth || 1, h: el?.clientHeight || 1 };
  }

  function stopEase() {
    if (!easeRef.current) return;
    easeRef.current = false;
    setEase(false);
  }

  function moveCam(next: Camera, animated: boolean) {
    easeRef.current = animated;
    setEase(animated);
    setCam(next);
  }

  function fit() {
    const current = boxRef.current;
    const { w: vw, h: vh } = viewSize();
    moveCam(fitCamera(current, vw, vh, 0.88), true);
  }

  useLayoutEffect(() => {
    const first = !ready.current;
    ready.current = true;
    const { w: vw, h: vh } = viewSize();
    moveCam(fitCamera(box, vw, vh, 0.88), !first);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pageKey, w, h]);

  useEffect(() => {
    const el = viewRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const r = el.getBoundingClientRect();
      stopEase();
      const c = camRef.current;
      setCam(
        zoomAt(
          c,
          e.clientX - r.left,
          e.clientY - r.top,
          c.z * Math.exp(-e.deltaY * 0.0015),
        ),
      );
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [pageKey]);

  function onDown(e: ReactPointerEvent<HTMLDivElement>) {
    if ((e.target as HTMLElement).closest(".cv-hud")) return;
    if (e.button !== 0 && e.button !== 1) return;
    stopEase();
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    pan.current = {
      id: e.pointerId,
      sx: e.clientX,
      sy: e.clientY,
      cam: camRef.current,
      moved: false,
    };
  }

  function onMove(e: ReactPointerEvent<HTMLDivElement>) {
    const p = pan.current;
    if (!p || p.id !== e.pointerId) return;
    const dx = e.clientX - p.sx;
    const dy = e.clientY - p.sy;
    if (Math.abs(dx) + Math.abs(dy) > 2) p.moved = true;
    setCam({ ...p.cam, x: p.cam.x + dx, y: p.cam.y + dy });
  }

  function onUp(e: ReactPointerEvent<HTMLDivElement>) {
    if (pan.current?.id === e.pointerId) pan.current = null;
  }

  if (!src) {
    return <p className="album-empty">正在加载图片…</p>;
  }

  return (
    <div
      ref={viewRef}
      className="cv"
      onPointerDown={onDown}
      onPointerMove={onMove}
      onPointerUp={onUp}
      onPointerCancel={onUp}
      onAuxClick={(e) => e.preventDefault()}
      onDoubleClick={(e) => {
        if (!(e.target as HTMLElement).closest(".cv-hud")) fit();
      }}
    >
      <div
        className={`cv-world${ease ? " ease" : ""}`}
        style={{
          transform: `translate(${cam.x}px, ${cam.y}px) scale(${cam.z})`,
          visibility: ready.current ? "visible" : "hidden",
        }}
      >
        <div
          className="cv-cell on"
          style={{ left: box.x, top: box.y, width: box.w, height: box.h }}
        >
          <img
            src={src}
            alt=""
            draggable={false}
            onLoad={(e) => {
              const nw = e.currentTarget.naturalWidth;
              const nh = e.currentTarget.naturalHeight;
              if (nw > 0 && nh > 0) {
                setNaturalSize({ w: nw, h: nh });
              }
            }}
          />
        </div>
      </div>
      <div className="cv-hud">
        <span className="mchip">{Math.round(cam.z * 100)}%</span>
        <button
          className="sbtn"
          type="button"
          title="适应窗口（双击画布）"
          onClick={fit}
        >
          <IconExpand />
        </button>
      </div>
    </div>
  );
}

/**
 * 作品完整详细页：
 * 采用与本地「收藏夹详细页 (`.album-detail`)」完全一致的三栏工作台布局：
 * - 左栏 (`.hist`)：返回按钮 + 该作品下的全部图片分P缩略图导航轨（P1, P2, P3...）
 * - 中栏 (`.stage` + `.cv`)：当前选中图片的高清画布（支持滚轮缩放、拖拽平移、双击复位）
 * - 右栏 (`.album-side`)：画师与存入单画师库、2×N 参数网格、作品标签（含中文翻译）、Prompt / Negative 左右双栏对照、底部操作条
 */
export function MediaPostDetailView({
  post: initialPost,
}: {
  post: MediaPost;
}) {
  const detailQ = useMediaPostDetailQuery(initialPost.siteId, initialPost.id);
  const full = detailQ.data || initialPost;

  const goBack = useMediaStore((s) => s.goBackFromDetail);
  const submitSearch = useMediaStore((s) => s.submitSearch);
  const openArtistDetail = useMediaStore((s) => s.openArtistDetail);
  const setAiTypeFilter = useMediaStore((s) => s.setAiTypeFilter);
  const setShowR18 = useMediaStore((s) => s.setShowR18);

  const [pageIdx, setPageIdx] = useState(0);
  const [metaMode, setMetaMode] = useState<AiMetaMode>("readable");
  const [targetAlbumId, setTargetAlbumId] = useState("");
  const [importing, setImporting] = useState(false);
  const [grabbingArtist, setGrabbingArtist] = useState<string | null>(null);

  const albumsQ = useAlbumsQuery();
  const sessionAlbumId = useSession((s) => s.albumId);
  const { add: addToBasket } = useBasketActions();
  const qc = useQueryClient();

  const albums = albumsQ.data || [];
  const singleAlbum =
    albums.find((a) => isSingleArtistAlbum(a)) ||
    albums.find((a) => a.id === SINGLE_ARTIST_ALBUM_ID) ||
    null;
  const singleAlbumId = singleAlbum?.id || SINGLE_ARTIST_ALBUM_ID;

  useEffect(() => {
    setPageIdx(0);
  }, [initialPost.id]);

  useEffect(() => {
    if (!targetAlbumId && albums.length) {
      const preferred =
        albums.find((a) => a.id === sessionAlbumId) ||
        singleAlbum ||
        albums[0];
      if (preferred) setTargetAlbumId(preferred.id);
    }
  }, [albums, sessionAlbumId, singleAlbum, targetAlbumId]);

  const artists = resolvePostArtists(initialPost, detailQ.data);
  const pages: MediaPostPage[] =
    full.pages && full.pages.length > 0
      ? full.pages
      : [
          {
            index: 0,
            previewUrl: full.previewUrl,
            fileUrl: full.sampleUrl || full.fileUrl || full.previewUrl,
            model: full.model,
            prompt: full.prompt,
            negativePrompt: full.negativePrompt,
            rawJson: "",
            params: full.rawParams,
          },
        ];

  const activePage = pages[Math.min(pageIdx, pages.length - 1)] || pages[0];
  const rawImgUrl =
    activePage?.fileUrl ||
    activePage?.previewUrl ||
    full.sampleUrl ||
    full.fileUrl ||
    full.previewUrl;
  const displayImgUrl = mediaProxyImageUrl(full.siteId, rawImgUrl);

  const pageParams = activePage?.params || full.rawParams || {};
  const prompt = activePage?.prompt || full.prompt || "";
  const negativePrompt = activePage?.negativePrompt || full.negativePrompt || "";
  const model = activePage?.model || full.model || full.aiType || "—";
  const pageW = Number(pageParams.width) || full.width || 832;
  const pageH = Number(pageParams.height) || full.height || 1216;
  const sizeStr = `${pageW} × ${pageH}`;
  const chars = extractCharPrompts(pageParams);
  const isAiTag = full.siteKind === "aitag";
  const createdAtStr = formatPostDate(full.createdAt);
  const authorDisplay = full.authorName
    ? full.authorId
      ? `${full.authorName} (${full.authorId})`
      : full.authorName
    : full.authorId || "";
  const pixivArtworkUrl =
    isAiTag && /^\d+$/.test(full.id)
      ? `https://www.pixiv.net/artworks/${full.id}`
      : "";
  const pixivAuthorUrl =
    isAiTag && /^\d+$/.test(full.authorId)
      ? `https://www.pixiv.net/users/${full.authorId}`
      : "";

  function handleJumpAiType(aiTypeRaw: string) {
    const upper = aiTypeRaw.trim().toUpperCase();
    const mapped: MediaAiTypeFilter =
      upper === "NAI"
        ? "NAI"
        : upper === "SD"
          ? "SD"
          : upper === "COMFYUI"
            ? "ComfyUI"
            : "all";
    setAiTypeFilter(mapped);
    submitSearch(mapped === "all" ? aiTypeRaw.trim() : "", "");
  }

  function handleJumpAiTag(tagName: string) {
    const clean = tagName.trim();
    if (!clean) return;
    if (/^r-?18g?$/i.test(clean)) {
      setShowR18(true);
    }
    submitSearch(formatAiTagSearchQuery(clean), "");
  }

  function handleJumpAuthor() {
    const q = (full.authorId || full.authorName || "").trim();
    if (!q) return;
    submitSearch(q, "");
  }

  function handleOpenPixivExternal(url: string) {
    if (!url) return;
    void mediaApi.openExternalUrl(url);
  }

  async function handleCopyPrompt() {
    const text =
      metaMode === "json"
        ? activePage?.rawJson || JSON.stringify(pageParams, null, 2)
        : metaMode === "instruction"
          ? formatInstructionText(activePage, full)
          : prompt;
    if (!text.trim()) {
      pushToast("当前图片没有可复制的提示词或元数据", "warn");
      return;
    }
    await copyText(text);
    pushToast(
      metaMode === "json"
        ? "已复制原始 JSON"
        : metaMode === "instruction"
          ? "已复制完整指令"
          : "已复制 Prompt",
    );
  }

  function handleSendToStudio() {
    const tabId = focusStudioTab();
    if (!tabId) return;
    const store = useStudioStore.forTab(tabId);
    const curForm = store.getState().form;
    const mergedMeta: Record<string, unknown> = {
      ...pageParams,
      prompt: prompt || pageParams.prompt,
      uc: negativePrompt || pageParams.uc,
      model: model && model !== "—" ? model : pageParams.model,
      width: pageW || pageParams.width,
      height: pageH || pageParams.height,
    };
    const nextForm = mergeStudioForm(curForm, formFromMeta(mergedMeta));
    store.getState().setForm(nextForm);
    pushToast("已将完整参数带入生图室");
  }

  async function handleImportCurrentPage() {
    if (!targetAlbumId || !rawImgUrl || importing) return;
    setImporting(true);
    try {
      const targetAlbum = albums.find((a) => a.id === targetAlbumId);
      const isSingleTarget = isSingleArtistAlbum(targetAlbum);
      const meta =
        isSingleTarget && artists.length >= 1
          ? buildArtistGrabMeta(
              { ...full, prompt, negativePrompt, model },
              artists[0],
            )
          : {
              name: `${full.siteKind}-${full.id}-p${pageIdx + 1}`,
              artists,
              artistLine: artists.map((a) => `artist:${a}`).join(", "),
              width: pageW,
              height: pageH,
              params: {
                prompt,
                uc: negativePrompt,
                source: full.sourceUrl,
                model,
              },
            };

      await mediaApi.importToAlbum({
        albumId: targetAlbumId,
        siteId: full.siteId,
        imageUrl: rawImgUrl,
        meta,
      });
      await Promise.all([
        qc.invalidateQueries({ queryKey: queryKeys.items(targetAlbumId) }),
        qc.invalidateQueries({ queryKey: queryKeys.albums }),
      ]);
      pushToast(`已将 P${pageIdx + 1} 存入「${targetAlbum?.name || "收藏夹"}」`);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "导入失败", "error");
    } finally {
      setImporting(false);
    }
  }

  async function handleGrabArtist(artistName: string) {
    if (!rawImgUrl || grabbingArtist) return;
    setGrabbingArtist(artistName);
    try {
      await mediaApi.importToAlbum({
        albumId: singleAlbumId,
        siteId: full.siteId,
        imageUrl: rawImgUrl,
        meta: buildArtistGrabMeta(
          { ...full, prompt, negativePrompt, model },
          artistName,
        ),
      });
      addToBasket([artistName]);
      await Promise.all([
        qc.invalidateQueries({ queryKey: queryKeys.items(singleAlbumId) }),
        qc.invalidateQueries({ queryKey: queryKeys.albums }),
      ]);
      pushToast(`已将画师「${artistName}」与当前图存入单画师库`);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "入库失败", "error");
    } finally {
      setGrabbingArtist(null);
    }
  }

  return (
    <div className="album-detail m-post-detail">
      {/* 左栏：返回列表 + 分P缩略图导航轨（与 AlbumRail 风格一致） */}
      <aside className="hist m-pd-rail">
        <div className="hist-head m-pd-rail-head">
          <button
            type="button"
            className="btn m-back-btn"
            title="返回作品列表"
            onClick={goBack}
          >
            <ArrowLeft />
            <span>返回</span>
          </button>
          <span className="name" title={full.title}>
            {full.title || `#${full.id}`}
          </span>
          <span className="hist-n">{pages.length}P</span>
        </div>

        <div className="hist-grid">
          {pages.map((p, idx) => {
            const thumb = mediaProxyImageUrl(
              full.siteId,
              p.previewUrl || p.fileUrl || full.previewUrl,
            );
            const fullSrc = mediaProxyImageUrl(
              full.siteId,
              p.fileUrl || p.previewUrl || full.fileUrl || full.previewUrl,
            );
            return (
              <button
                key={p.index}
                type="button"
                className={`thumb${idx === pageIdx ? " on" : ""}`}
                title={`第 ${idx + 1} 张`}
                draggable={Boolean(fullSrc || thumb)}
                onDragStart={(e) => {
                  if (!e.dataTransfer) return;
                  const src = fullSrc || thumb;
                  if (!src) return;
                  writeStudioShotDrag(e.dataTransfer, {
                    id: `media:${full.siteId}:${full.id}:${p.index}`,
                    url: src,
                    name: `${full.id}_p${idx + 1}.png`,
                  });
                }}
                onClick={() => setPageIdx(idx)}
              >
                <span className="thumb-frame">
                  {thumb ? (
                    <img
                      src={thumb}
                      alt={`P${idx + 1}`}
                      loading="lazy"
                      decoding="async"
                      draggable={false}
                    />
                  ) : null}
                  <span className="thumb-x">P{idx + 1}</span>
                </span>
              </button>
            );
          })}
        </div>

        {full.sourceUrl ? (
          <div className="hist-foot">
            <button
              type="button"
              className="btn mini"
              style={{ width: "100%", justifyContent: "center" }}
              onClick={() =>
                useTabs.getState().openWebTab({
                  name: full.title || `#${full.id}`,
                  baseUrl: full.sourceUrl,
                })
              }
            >
              <ExternalLink /> 内置标签打开原网页
            </button>
          </div>
        ) : null}
      </aside>

      {/* 中栏：可滚轮缩放、拖拽平移、双击复位的高清画布（与 AlbumCanvas 一致） */}
      <div className="stage">
        <MediaDetailCanvas
          src={displayImgUrl}
          width={pageW}
          height={pageH}
          pageKey={`${full.id}-${pageIdx}`}
        />
      </div>

      {/* 右栏：参数与提示词面板（与 AlbumParams 风格一致） */}
      <aside className="album-side m-pd-side">
        <div className="album-side-head">
          <span className="pane-title">
            参数 · P{pageIdx + 1}/{pages.length}
          </span>
          <div className="m-site-pills" role="tablist">
            <button
              type="button"
              role="tab"
              aria-selected={metaMode === "readable"}
              className={`m-site-pill${metaMode === "readable" ? " on" : ""}`}
              onClick={() => setMetaMode("readable")}
            >
              易读
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={metaMode === "instruction"}
              className={`m-site-pill${metaMode === "instruction" ? " on" : ""}`}
              onClick={() => setMetaMode("instruction")}
            >
              指令
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={metaMode === "json"}
              className={`m-site-pill${metaMode === "json" ? " on" : ""}`}
              onClick={() => setMetaMode("json")}
            >
              JSON
            </button>
          </div>
        </div>

        <div className="album-side-body">
          {detailQ.isLoading ? (
            <div className="m-drawer-loading">正在同步完整元数据…</div>
          ) : null}

          {/* AI TAG 作品基础信息头：标题 / 类型 / Pixiv ID / 作者 / 标签 / 投稿时间 / 浏览·收藏（全项支持跳转） */}
          {isAiTag ? (
            <div className="m-aitag-meta-card">
              <div className="m-aitag-meta-title-row">
                <h2 className="m-aitag-meta-title" title={full.title}>
                  {full.title || `作品 #${full.id}`}
                </h2>
                <button
                  type="button"
                  className="mini"
                  title="复制作品标题"
                  onClick={() => {
                    void copyText(full.title || full.id);
                    pushToast("已复制作品标题");
                  }}
                >
                  <Copy />
                </button>
              </div>

              <div className="m-aitag-meta-rows">
                {full.aiType ? (
                  <div className="m-aitag-meta-row">
                    <span className="m-aitag-meta-k">类型:</span>
                    <button
                      type="button"
                      className={`m-aitag-pill type kind-${full.aiType.toLowerCase()}`}
                      title={`点击筛选「${full.aiType}」类型作品`}
                      onClick={() => handleJumpAiType(full.aiType)}
                    >
                      {full.aiType}
                    </button>
                  </div>
                ) : null}

                {full.id ? (
                  <div className="m-aitag-meta-row">
                    <span className="m-aitag-meta-k">Pixiv ID:</span>
                    <button
                      type="button"
                      className="m-aitag-pill id"
                      title={
                        pixivArtworkUrl
                          ? `点击在浏览器打开 Pixiv 作品页 (${pixivArtworkUrl})`
                          : "点击检索该作品 ID"
                      }
                      onClick={() => {
                        if (pixivArtworkUrl) {
                          handleOpenPixivExternal(pixivArtworkUrl);
                        } else {
                          submitSearch(full.id, "");
                        }
                      }}
                    >
                      <span>{full.id}</span>
                      {pixivArtworkUrl ? <ExternalLink /> : null}
                    </button>
                  </div>
                ) : null}

                {authorDisplay ? (
                  <div className="m-aitag-meta-row">
                    <span className="m-aitag-meta-k">作者:</span>
                    <button
                      type="button"
                      className="m-aitag-pill author"
                      title={`点击在 AI TAG 中检索作者「${full.authorName || full.authorId}」的全部作品`}
                      onClick={handleJumpAuthor}
                    >
                      {authorDisplay}
                    </button>
                    {pixivAuthorUrl ? (
                      <button
                        type="button"
                        className="m-aitag-link-sub"
                        title={`在浏览器打开 Pixiv 作者主页 (${pixivAuthorUrl})`}
                        onClick={() => handleOpenPixivExternal(pixivAuthorUrl)}
                      >
                        <ExternalLink /> Pixiv 主页
                      </button>
                    ) : null}
                  </div>
                ) : null}

                {(full.tagTranslations && full.tagTranslations.length > 0) ||
                full.tagsGeneral.length > 0 ? (
                  <div className="m-aitag-meta-row tags">
                    <span className="m-aitag-meta-k">标签:</span>
                    <div className="m-tag-list m-aitag-meta-tags">
                      {full.tagTranslations && full.tagTranslations.length > 0
                        ? full.tagTranslations.map((item) => (
                            <button
                              key={item.name}
                              type="button"
                              className={`m-tag m-aitag-tag${/^r-?18g?$/i.test(item.name) ? " r18" : ""}`}
                              title={`点击跳转检索标签「${item.name}」`}
                              onClick={() => handleJumpAiTag(item.name)}
                            >
                              <span>{item.name}</span>
                              {item.translated ? (
                                <em className="m-tag-trans">({item.translated})</em>
                              ) : null}
                            </button>
                          ))
                        : full.tagsGeneral.slice(0, 80).map((t) => (
                            <button
                              key={t}
                              type="button"
                              className={`m-tag m-aitag-tag${/^r-?18g?$/i.test(t) ? " r18" : ""}`}
                              title={`点击跳转检索标签「${t}」`}
                              onClick={() => handleJumpAiTag(t)}
                            >
                              {t}
                            </button>
                          ))}
                    </div>
                  </div>
                ) : null}

                {createdAtStr ? (
                  <div className="m-aitag-meta-row stat">
                    <span className="m-aitag-meta-k">投稿时间:</span>
                    <span className="m-aitag-meta-v">{createdAtStr}</span>
                  </div>
                ) : null}

                <div className="m-aitag-meta-row stat">
                  <span className="m-aitag-meta-v">
                    浏览: <strong>{full.score.toLocaleString()}</strong> · 收藏:{" "}
                    <strong>{full.favCount.toLocaleString()}</strong>
                  </span>
                </div>
              </div>
            </div>
          ) : null}

          {/* 识别出的画师行 */}
          <div className="artist-row m-pd-artist-row">
            {artists.length > 0 ? (
              artists.map((a) => (
                <div key={a} className="m-pd-artist-chip-group">
                  <button
                    type="button"
                    className="m-tag artist"
                    title={
                      full.siteKind === "danbooru"
                        ? "点击进入该画师的详细页"
                        : "点击检索该画师作品"
                    }
                    onClick={() => {
                      if (full.siteKind === "danbooru") {
                        openArtistDetail({
                          id: a,
                          name: a.replace(/\s+/g, "_"),
                          otherNames: [],
                          groupName: "",
                          postCount: 0,
                          isDeleted: false,
                          updatedAt: "",
                          urls: [],
                          previewPost: full,
                        });
                      } else {
                        submitSearch(a);
                      }
                    }}
                  >
                    artist:{a}
                  </button>
                  <button
                    type="button"
                    className="mini"
                    title="加入画师串"
                    onClick={() => {
                      addToBasket([a]);
                      pushToast(`已将 ${a} 加入画师串`);
                    }}
                  >
                    <ShoppingBasket />
                  </button>
                  <button
                    type="button"
                    className="mini mini-accent"
                    disabled={grabbingArtist === a}
                    title="将该画师与当前图存入单画师库"
                    onClick={() => void handleGrabArtist(a)}
                  >
                    <UserPlus />
                    {grabbingArtist === a ? "…" : "入画师库"}
                  </button>
                </div>
              ))
            ) : (
              <span className="chip">未识别画师 Tag</span>
            )}
          </div>

          {/* 2×N 标准参数网格 */}
          <div className="album-fields">
            <Field label={isAiTag ? "Pixiv ID" : "作品 ID"} value={`#${full.id}`} />
            <Field
              label="作者"
              value={
                full.authorName
                  ? full.authorId
                    ? `${full.authorName} (${full.authorId})`
                    : full.authorName
                  : full.authorId || "—"
              }
            />
            <Field label="模型" value={model} />
            <Field label="分辨率" value={sizeStr} />
            <Field
              label="步数"
              value={pageParams.steps != null ? String(pageParams.steps) : "—"}
            />
            <Field
              label="Sampler"
              value={pageParams.sampler ? String(pageParams.sampler) : "—"}
            />
            <Field
              label="CFG"
              value={pageParams.scale != null ? String(pageParams.scale) : "—"}
            />
            <Field
              label="Seed"
              value={pageParams.seed != null ? String(pageParams.seed) : "—"}
            />
            <Field
              label="噪声"
              value={
                pageParams.noise_schedule
                  ? String(pageParams.noise_schedule)
                  : "—"
              }
            />
            <Field
              label="互动"
              value={`${isAiTag ? "浏览" : "评分"} ${full.score} · 收藏 ${full.favCount}`}
            />
          </div>

          {/* 收藏夹选择行 */}
          {albums.length > 0 ? (
            <div className="move-row">
              <label htmlFor="media-detail-album">存入收藏夹</label>
              <select
                id="media-detail-album"
                value={targetAlbumId}
                onChange={(e) => setTargetAlbumId(e.target.value)}
              >
                {albums.map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.name}
                  </option>
                ))}
              </select>
            </div>
          ) : null}

          {/* Prompt / Negative 双栏或 JSON / 指令视图 */}
          {metaMode === "readable" ? (
            <>
              <div className="album-cols">
                <section className="album-col">
                  <div className="k">Prompt</div>
                  <pre>{prompt || "—"}</pre>
                </section>
                <section className="album-col">
                  <div className="k">Negative</div>
                  <pre>{negativePrompt || "—"}</pre>
                </section>
              </div>

              {chars.length > 0 ? (
                <div className="album-cols">
                  {chars.map((c, idx) => (
                    <section className="album-col" key={idx}>
                      <div className="k">
                        角色 {idx + 1} {c.pos || ""}
                      </div>
                      <pre>
                        {c.prompt}
                        {c.uc ? `\n\n[UC] ${c.uc}` : ""}
                      </pre>
                    </section>
                  ))}
                </div>
              ) : null}
            </>
          ) : metaMode === "instruction" ? (
            <section className="album-col">
              <div className="k">完整生成指令 (Instruction)</div>
              <pre>{formatInstructionText(activePage, full) || "—"}</pre>
            </section>
          ) : (
            <section className="album-col">
              <div className="k">原始 AI 元数据 (JSON)</div>
              <pre>
                {activePage?.rawJson ||
                  JSON.stringify(pageParams, null, 2) ||
                  "—"}
              </pre>
            </section>
          )}

          {/* 作品标签（Danbooru 详情保留在底部；AI TAG 已在顶部信息卡片中完整展示并支持跳转） */}
          {!isAiTag &&
          ((full.tagTranslations && full.tagTranslations.length > 0) ||
            full.tagsGeneral.length > 0) ? (
            <section className="album-col">
              <div className="k">
                作品标签 ({full.tagsGeneral.length}) · 点击检索
              </div>
              <div className="m-tag-list" style={{ marginTop: 4 }}>
                {full.tagTranslations && full.tagTranslations.length > 0
                  ? full.tagTranslations.map((item) => (
                      <button
                        key={item.name}
                        type="button"
                        className="m-tag"
                        onClick={() => submitSearch(`"${item.name}"`)}
                      >
                        <span>{item.name}</span>
                        {item.translated ? (
                          <em className="m-tag-trans">({item.translated})</em>
                        ) : null}
                      </button>
                    ))
                  : full.tagsGeneral.slice(0, 80).map((t) => (
                      <button
                        key={t}
                        type="button"
                        className="m-tag"
                        onClick={() =>
                          submitSearch(
                            isAiTag ? `"${t}"` : t.replace(/\s+/g, "_"),
                          )
                        }
                      >
                        {t}
                      </button>
                    ))}
              </div>
            </section>
          ) : null}

          {/* 作品简介 */}
          {full.caption ? (
            <section className="album-col">
              <div className="k">作品简介</div>
              <pre>
                {full.caption
                  .replace(/<br\s*\/?>/gi, "\n")
                  .replace(/<[^>]+>/g, "")}
              </pre>
            </section>
          ) : null}
        </div>

        {/* 底部操作栏（与 AlbumParams 底部按钮对齐） */}
        <div className="album-side-foot">
          <button
            className="btn"
            type="button"
            disabled={!rawImgUrl || importing}
            onClick={() => void handleImportCurrentPage()}
          >
            <FolderPlus />
            {importing ? "正在存入收藏夹…" : `存入收藏夹 (P${pageIdx + 1})`}
          </button>
          <button
            className="btn"
            type="button"
            onClick={() => void handleCopyPrompt()}
          >
            <Copy />
            复制 Prompt
          </button>
          <button
            className="btn btn-primary"
            type="button"
            disabled={!prompt}
            onClick={handleSendToStudio}
          >
            <Sparkles />
            用此参数生图
          </button>
        </div>
      </aside>
    </div>
  );
}
