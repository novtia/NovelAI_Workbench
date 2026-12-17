import { useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  Check,
  Copy,
  ExternalLink,
  Images,
  Search,
  ShoppingBasket,
  SlidersHorizontal,
  UserPlus,
  X,
} from "lucide-react";
import { mediaApi } from "@/api";
import {
  buildArtistGrabMeta,
  cleanMediaErrorMessage,
  copyText,
  formatRelativeTime,
  mediaProxyImageUrl,
  queryKeys,
  tagKey,
  type MediaArtist,
} from "@/data";
import {
  pushToast,
  useBasketActions,
  useMediaArtistPreviewQuery,
  useMediaStore,
} from "@/state";
import {
  ArtistFilterDialog,
  countActiveArtistFilters,
  type ArtistFilterDraft,
} from "./ArtistFilterDialog";
import { MediaPager } from "./MediaPager";

function ArtistCard({
  artist,
  inSingleLib,
  singleAlbumId,
  onOpenDetail,
}: {
  artist: MediaArtist;
  inSingleLib: boolean;
  singleAlbumId: string;
  onOpenDetail: () => void;
}) {
  const cardRef = useRef<HTMLDivElement>(null);
  const [inView, setInView] = useState(false);

  useEffect(() => {
    const el = cardRef.current;
    if (!el || inView) return;
    if (typeof IntersectionObserver === "undefined") {
      setInView(true);
      return;
    }
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setInView(true);
          io.disconnect();
        }
      },
      { rootMargin: "320px 0px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [inView]);

  // 仅在画师有作品且卡片接近视口时再抓取 1 张代表作品图，避免整页 24 个并发请求风暴
  const shouldFetchPreview = inView && artist.postCount > 0 && !artist.previewPost;
  const previewQ = useMediaArtistPreviewQuery(artist.name, shouldFetchPreview);
  const previewPost = previewQ.data?.post || artist.previewPost || null;
  const thumbUrl = previewPost
    ? mediaProxyImageUrl(
        "danbooru",
        previewPost.previewUrl || previewPost.sampleUrl || previewPost.fileUrl,
      )
    : "";

  const displayName = artist.name.replace(/_/g, " ");
  const { add: addToBasket } = useBasketActions();
  const qc = useQueryClient();
  const [grabbing, setGrabbing] = useState(false);

  async function handleSaveToSingleAlbum(e: React.MouseEvent) {
    e.stopPropagation();
    if (!previewPost || grabbing) return;
    const imgUrl =
      previewPost.sampleUrl || previewPost.fileUrl || previewPost.previewUrl;
    if (!imgUrl) return;
    setGrabbing(true);
    try {
      await mediaApi.importToAlbum({
        albumId: singleAlbumId,
        siteId: "danbooru",
        imageUrl: imgUrl,
        meta: buildArtistGrabMeta(previewPost, displayName),
      });
      addToBasket([displayName]);
      await Promise.all([
        qc.invalidateQueries({ queryKey: queryKeys.items(singleAlbumId) }),
        qc.invalidateQueries({ queryKey: queryKeys.albums }),
      ]);
      pushToast(`已将画师「${displayName}」及代表图存入单画师库`);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "入库失败", "error");
    } finally {
      setGrabbing(false);
    }
  }

  return (
    <div
      ref={cardRef}
      className="m-db-artist-card"
      role="button"
      tabIndex={0}
      onClick={onOpenDetail}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onOpenDetail();
        }
      }}
    >
      {/* 代表作品缩略图区域 */}
      <div className="m-db-artist-thumb">
        {thumbUrl ? (
          <img
            src={thumbUrl}
            alt={artist.name}
            loading="lazy"
            decoding="async"
          />
        ) : previewQ.isLoading ? (
          <div className="m-db-artist-placeholder">
            <div className="m-spinner" />
            <span>正在抓取代表图…</span>
          </div>
        ) : (
          <div className="m-db-artist-placeholder dim">
            <Images />
            <span>{artist.postCount > 0 ? "暂无预览图" : "0 张作品"}</span>
          </div>
        )}

        {/* 左上角作品数量徽标（显示有多少图） */}
        <span className="m-db-artist-count" title={`共 ${artist.postCount} 张作品`}>
          <Images />
          <strong>{artist.postCount.toLocaleString()}</strong> 张图
        </span>

        {/* 悬停快捷操作栏 */}
        <div
          className="m-card-hover-bar"
          onClick={(e) => e.stopPropagation()}
        >
          {previewPost ? (
            <button
              type="button"
              className={`m-hover-grab-btn${inSingleLib ? " owned" : ""}`}
              disabled={grabbing}
              title="将画师名与这张代表图存入本地「单画师」收藏夹"
              onClick={(e) => void handleSaveToSingleAlbum(e)}
            >
              {inSingleLib ? <Check /> : <UserPlus />}
              <span>
                {grabbing
                  ? "入库中…"
                  : inSingleLib
                    ? "已在画师库"
                    : "存入单画师库"}
              </span>
            </button>
          ) : null}
          <button
            type="button"
            className="m-hover-ico-btn"
            title={`将 ${displayName} 加入画师串`}
            onClick={() => {
              addToBasket([displayName]);
              pushToast(`已将 ${displayName} 加入画师串`);
            }}
          >
            <ShoppingBasket />
          </button>
          <button
            type="button"
            className="m-hover-ico-btn"
            title={`复制 artist:${displayName}`}
            onClick={() => {
              void copyText(`artist:${displayName}`);
              pushToast(`已复制 artist:${displayName}`);
            }}
          >
            <Copy />
          </button>
        </div>
      </div>

      {/* 画师信息区（对照原版 Danbooru Artists 列表：Name + 数量、Other Names、Updated） */}
      <div className="m-db-artist-body">
        <div className="m-db-artist-head">
          <span className="m-db-artist-name" title={artist.name}>
            {artist.name}
          </span>
          <span className="m-db-artist-num">{artist.postCount}</span>
        </div>

        {artist.otherNames && artist.otherNames.length > 0 ? (
          <div className="m-db-artist-others">
            {artist.otherNames.slice(0, 6).map((alias) => (
              <span key={alias} className="m-db-alias-chip" title={alias}>
                {alias}
              </span>
            ))}
            {artist.otherNames.length > 6 ? (
              <span className="m-db-alias-more">
                +{artist.otherNames.length - 6}
              </span>
            ) : null}
          </div>
        ) : (
          <div className="m-db-artist-others empty">无其他别名</div>
        )}

        <div className="m-db-artist-foot">
          <span className="m-db-artist-time">
            {formatRelativeTime(artist.updatedAt)}
          </span>
          <span className="m-db-artist-link">查看画师详情 →</span>
        </div>
      </div>
    </div>
  );
}

export function DanbooruArtistsView({
  artists,
  hasMore,
  loading,
  error,
  singleArtistKeys,
  singleAlbumId,
  onRetry,
}: {
  artists: MediaArtist[];
  hasMore: boolean;
  loading: boolean;
  error: unknown;
  singleArtistKeys: Set<string>;
  singleAlbumId: string;
  onRetry: () => void;
}) {
  const artistQuery = useMediaStore((s) => s.artistQuery);
  const artistUrlQuery = useMediaStore((s) => s.artistUrlQuery);
  const artistOrder = useMediaStore((s) => s.artistOrder);
  const artistHasTag = useMediaStore((s) => s.artistHasTag);
  const artistDeleted = useMediaStore((s) => s.artistDeleted);
  const artistMinPosts = useMediaStore((s) => s.artistMinPosts);
  const artistOnlyHasAlias = useMediaStore((s) => s.artistOnlyHasAlias);
  const artistOnlyHasUrls = useMediaStore((s) => s.artistOnlyHasUrls);
  const artistExcludeInLib = useMediaStore((s) => s.artistExcludeInLib);
  const artistPage = useMediaStore((s) => s.artistPage);
  const submitArtistSearch = useMediaStore((s) => s.submitArtistSearch);
  const resetArtistFilters = useMediaStore((s) => s.resetArtistFilters);
  const setArtistPage = useMediaStore((s) => s.setArtistPage);
  const openArtistDetail = useMediaStore((s) => s.openArtistDetail);

  const [draftName, setDraftName] = useState(artistQuery);
  const [draftUrl, setDraftUrl] = useState(artistUrlQuery);
  const [filterOpen, setFilterOpen] = useState(false);

  useEffect(() => {
    setDraftName(artistQuery);
    setDraftUrl(artistUrlQuery);
  }, [artistQuery, artistUrlQuery]);

  const filterValue: ArtistFilterDraft = useMemo(
    () => ({
      minPosts: artistMinPosts,
      order: artistOrder,
      hasTag: artistHasTag,
      isDeleted: artistDeleted,
      onlyHasAlias: artistOnlyHasAlias,
      onlyHasUrls: artistOnlyHasUrls,
      excludeInLib: artistExcludeInLib,
    }),
    [
      artistMinPosts,
      artistOrder,
      artistHasTag,
      artistDeleted,
      artistOnlyHasAlias,
      artistOnlyHasUrls,
      artistExcludeInLib,
    ],
  );
  const activeFilterCount = countActiveArtistFilters(filterValue);

  const visibleArtists = useMemo(() => {
    return artists.filter((a) => {
      if (artistMinPosts > 0 && a.postCount <= artistMinPosts) return false;
      if (artistOnlyHasAlias && (!a.otherNames || a.otherNames.length === 0)) return false;
      if (artistOnlyHasUrls && (!a.urls || a.urls.length === 0)) return false;
      if (artistExcludeInLib && singleArtistKeys.has(tagKey(a.name))) return false;
      return true;
    });
  }, [
    artists,
    artistMinPosts,
    artistOnlyHasAlias,
    artistOnlyHasUrls,
    artistExcludeInLib,
    singleArtistKeys,
  ]);

  function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    submitArtistSearch({
      name: draftName,
      url: draftUrl,
    });
  }

  return (
    <div className="m-artists-page">
      {/* 顶部 Danbooru Artists 搜索栏 + 筛选弹窗按钮 */}
      <form className="m-artists-filter-bar" onSubmit={onSubmit}>
        <div className="m-af-field">
          <label>画师名 / 别名 (Name)</label>
          <div className="m-af-input-wrap">
            <Search className="m-af-ico" />
            <input
              type="text"
              placeholder="输入画师罗马音、日文或中文名（如 wlop / 双柑）…"
              value={draftName}
              onChange={(e) => setDraftName(e.target.value)}
            />
            {draftName ? (
              <button
                type="button"
                className="m-search-clear"
                onClick={() => {
                  setDraftName("");
                  submitArtistSearch({ name: "" });
                }}
              >
                <X />
              </button>
            ) : null}
          </div>
        </div>

        <div className="m-af-field url">
          <label>关联网址 (URL)</label>
          <div className="m-af-input-wrap">
            <ExternalLink className="m-af-ico" />
            <input
              type="text"
              placeholder="Pixiv / Twitter / 个人主页链接…"
              value={draftUrl}
              onChange={(e) => setDraftUrl(e.target.value)}
            />
            {draftUrl ? (
              <button
                type="button"
                className="m-search-clear"
                onClick={() => {
                  setDraftUrl("");
                  submitArtistSearch({ url: "" });
                }}
              >
                <X />
              </button>
            ) : null}
          </div>
        </div>

        <button
          type="button"
          className={`btn m-af-filter-btn${activeFilterCount > 0 ? " active" : ""}`}
          onClick={() => setFilterOpen(true)}
        >
          <SlidersHorizontal />
          <span>筛选</span>
          {activeFilterCount > 0 ? (
            <span className="m-af-filter-badge">{activeFilterCount}</span>
          ) : null}
        </button>

        <button type="submit" className="btn btn-primary m-af-submit">
          搜索画师
        </button>
      </form>

      {/* 已生效筛选条件快捷摘要条 */}
      {activeFilterCount > 0 ? (
        <div className="m-af-active-chips">
          <span className="m-af-chips-label">当前筛选：</span>
          {artistMinPosts > 0 ? (
            <button
              type="button"
              className="m-af-chip"
              title="点击移除该筛选"
              onClick={() => submitArtistSearch({ minPosts: 0 })}
            >
              <span>画师图 &gt; {artistMinPosts}</span>
              <X />
            </button>
          ) : null}
          {artistOrder !== "created_at" ? (
            <button
              type="button"
              className="m-af-chip"
              title="点击恢复默认排序"
              onClick={() => submitArtistSearch({ order: "created_at" })}
            >
              <span>
                排序：
                {artistOrder === "post_count"
                  ? "作品最多"
                  : artistOrder === "updated_at"
                    ? "最近更新"
                    : "按名称"}
              </span>
              <X />
            </button>
          ) : null}
          {artistHasTag !== "true" ? (
            <button
              type="button"
              className="m-af-chip"
              title="点击恢复只看有作品"
              onClick={() => submitArtistSearch({ hasTag: "true" })}
            >
              <span>{artistHasTag === "false" ? "无作品 (0)" : "包含无作品画师"}</span>
              <X />
            </button>
          ) : null}
          {artistDeleted !== "false" ? (
            <button
              type="button"
              className="m-af-chip"
              title="点击恢复正常画师"
              onClick={() => submitArtistSearch({ isDeleted: "false" })}
            >
              <span>{artistDeleted === "true" ? "仅已删除" : "包含已删除"}</span>
              <X />
            </button>
          ) : null}
          {artistOnlyHasAlias ? (
            <button
              type="button"
              className="m-af-chip"
              onClick={() => submitArtistSearch({ onlyHasAlias: false })}
            >
              <span>有别名/译名</span>
              <X />
            </button>
          ) : null}
          {artistOnlyHasUrls ? (
            <button
              type="button"
              className="m-af-chip"
              onClick={() => submitArtistSearch({ onlyHasUrls: false })}
            >
              <span>有主页外链</span>
              <X />
            </button>
          ) : null}
          {artistExcludeInLib ? (
            <button
              type="button"
              className="m-af-chip"
              onClick={() => submitArtistSearch({ excludeInLib: false })}
            >
              <span>未入单画师库</span>
              <X />
            </button>
          ) : null}
          <button
            type="button"
            className="m-af-chip-reset"
            onClick={() => resetArtistFilters()}
          >
            清空全部
          </button>
        </div>
      ) : null}

      {/* 画师卡片宫格列表（每位画师自动抓取 1 张代表作品图 + 作品数 + 别名） */}
      {loading && artists.length === 0 ? (
        <div className="m-state-card">
          <div className="m-spinner" />
          <h3>正在读取 Danbooru 画师列表…</h3>
          <p>
            {artistMinPosts > 0
              ? `正在筛选作品数 > ${artistMinPosts} 张的画师并同步代表作品图…`
              : "正在同步画师名、作品数、别名与代表作品图"}
          </p>
        </div>
      ) : error ? (
        <div className="m-state-card error">
          <h3>读取画师列表失败</h3>
          <p>{cleanMediaErrorMessage(error)}</p>
          <div className="m-state-actions">
            <button type="button" className="btn btn-primary" onClick={onRetry}>
              重试
            </button>
          </div>
        </div>
      ) : visibleArtists.length === 0 ? (
        <div className="m-state-card">
          <h3>没有找到匹配的画师</h3>
          <p>试试调整筛选条件、降低作品数门槛或清空搜索关键词。</p>
          {activeFilterCount > 0 ? (
            <div className="m-state-actions">
              <button
                type="button"
                className="btn"
                onClick={() => resetArtistFilters()}
              >
                重置筛选条件
              </button>
            </div>
          ) : null}
        </div>
      ) : (
        <>
          <div className="m-db-artists-grid">
            {visibleArtists.map((artist) => (
              <ArtistCard
                key={artist.id}
                artist={artist}
                inSingleLib={singleArtistKeys.has(tagKey(artist.name))}
                singleAlbumId={singleAlbumId}
                onOpenDetail={() => openArtistDetail(artist)}
              />
            ))}
          </div>

          <MediaPager
            page={artistPage}
            hasMore={hasMore}
            loading={loading}
            variant="bottom"
            onPageChange={setArtistPage}
          />
        </>
      )}

      <ArtistFilterDialog
        open={filterOpen}
        value={filterValue}
        onClose={() => setFilterOpen(false)}
        onApply={(next) => {
          submitArtistSearch({
            minPosts: next.minPosts,
            order: next.order,
            hasTag: next.hasTag,
            isDeleted: next.isDeleted,
            onlyHasAlias: next.onlyHasAlias,
            onlyHasUrls: next.onlyHasUrls,
            excludeInLib: next.excludeInLib,
          });
          setFilterOpen(false);
        }}
        onReset={() => {
          resetArtistFilters();
          setFilterOpen(false);
        }}
      />
    </div>
  );
}
