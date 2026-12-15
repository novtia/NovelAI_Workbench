import { useEffect, useMemo, useState, type CSSProperties, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { galleryApi } from "@/api";
import { parseComicBubblesProject } from "@/api/comic";
import {
  SINGLE_ARTIST_ALBUM_ID,
  TEST_SET_ID_PREFIX,
  artistText,
  asMeta,
  charCaptions,
  copyText,
  isSingleArtistAlbum,
  isTestSetAlbum,
  negativeText,
  promptText,
  queryKeys,
  sourceLabel,
  uniqueArtistKeys,
  writeStudioShotDrag,
} from "@/data";
import type { Album, Artwork } from "@/data/types";
import { IconCopy, IconDownload, IconX } from "@/generation/components/icons";
import { pushToast, useAgentStore, useArtistTaggingStore } from "@/state";
import { openBubbleEditorInGallery } from "@/state/bubbleEditorStore";
import { ArtistHoverTrigger } from "./ArtistHover";
import { BasketAddButton } from "./BasketAddButton";
import { DownloadMenu, downloadArtwork, useDownloadPop } from "./DownloadMenu";

export interface ImageDetailProps {
  item: Artwork | null;
  onClose: () => void;
  onGenerate: () => void;
  onDelete: () => void;
  /** 收藏夹下拉框的 id，给标签用。 */
  albumId?: string;
  /** 标签右边的控件。图库是移动用的下拉框，历史是下拉框加「存入」。 */
  album?: ReactNode;
  id?: string;
}

function MetaItem({ label, value, full = false }: { label: string; value: string; full?: boolean }) {
  return (
    <div className={`insp-meta-item${full ? " full" : ""}`}>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </div>
  );
}

function PromptBlock({ title, text, onCopy }: { title: string; text: string; onCopy?: () => void }) {
  return (
    <section className="insp-block">
      <div className="insp-block-head">
        <span>{title}</span>
        {onCopy && (
          <button className="insp-copy-btn" type="button" onClick={onCopy} title={`复制 ${title}`}>
            <IconCopy />
            复制
          </button>
        )}
      </div>
      <pre className="prompt">{text || "—"}</pre>
    </section>
  );
}

export function ImageDetail({ item, onClose, onGenerate, onDelete, albumId, album, id }: ImageDetailProps) {
  const qc = useQueryClient();
  const p = asMeta(item?.params);
  const download = useDownloadPop();
  const [loadedRatio, setLoadedRatio] = useState<{ id: string; ratio: number } | null>(null);
  const cachedAlbums = qc.getQueryData<Album[]>(queryKeys.albums);
  const itemAlbum = item?.albumId ? cachedAlbums?.find((a) => a.id === item.albumId) : undefined;
  const isSingleArtistScope = Boolean(
    item?.albumId &&
      (item.albumId === SINGLE_ARTIST_ALBUM_ID ||
        item.albumId.startsWith(TEST_SET_ID_PREFIX) ||
        isSingleArtistAlbum(itemAlbum) ||
        isTestSetAlbum(itemAlbum)),
  );
  const primaryArtist =
    isSingleArtistScope && uniqueArtistKeys(item?.artists).length === 1
      ? (item?.artists || [])[0] || ""
      : "";
  const [tagsDraft, setTagsDraft] = useState<string[]>([]);
  const [noteDraft, setNoteDraft] = useState("");
  const [tagInput, setTagInput] = useState("");
  const [savingProfile, setSavingProfile] = useState(false);
  const tagStatus = useArtistTaggingStore((s) => s.status);
  const startTagging = useArtistTaggingStore((s) => s.start);
  const activeAgentSessionId = useAgentStore((s) => s.activeId);

  const itemTagsKey = (item?.styleTags || []).join("\u0001");
  const itemStyleNote = item?.styleNote || "";

  useEffect(() => {
    setTagsDraft(item?.styleTags ? [...item.styleTags] : []);
    setNoteDraft(itemStyleNote);
    setTagInput("");
  }, [item?.id, itemTagsKey, itemStyleNote]);

  async function saveArtistProfile(nextTags: string[], nextNote: string) {
    if (!primaryArtist || savingProfile) return;
    setSavingProfile(true);
    try {
      const saved = await galleryApi.setArtistProfile(
        primaryArtist,
        nextTags,
        nextNote,
        item?.id,
      );
      setTagsDraft(saved.tags || []);
      setNoteDraft(saved.note || "");
      void qc.invalidateQueries({ queryKey: queryKeys.itemsRoot });
      void qc.invalidateQueries({ queryKey: queryKeys.artistBasket });
      pushToast(`已保存画师「${primaryArtist}」的风格标注`, "ok");
    } catch (err) {
      pushToast((err as Error).message || "保存画师风格标注失败", "error");
    } finally {
      setSavingProfile(false);
    }
  }

  function addDraftTag() {
    const parts = tagInput
      .split(/[,，、;\n]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (!parts.length) return;
    const seen = new Set(tagsDraft.map((t) => t.toLowerCase()));
    const next = [...tagsDraft];
    for (const part of parts) {
      if (!seen.has(part.toLowerCase())) {
        seen.add(part.toLowerCase());
        next.push(part);
      }
    }
    setTagsDraft(next);
    setTagInput("");
    void saveArtistProfile(next, noteDraft);
  }

  function removeDraftTag(tag: string) {
    const next = tagsDraft.filter((t) => t !== tag);
    setTagsDraft(next);
    void saveArtistProfile(next, noteDraft);
  }

  async function retagThisArtist() {
    if (!primaryArtist) return;
    try {
      await startTagging({
        mode: "selected",
        artists: [primaryArtist],
        concurrency: 1,
        sessionId: activeAgentSessionId || undefined,
      });
      pushToast(`已提交 AI 风格打标：「${primaryArtist}」`, "ok");
    } catch (err) {
      pushToast((err as Error).message || "启动单画师打标失败", "error");
    }
  }

  const comicBubbles = useMemo(() => {
    const rawParams = item?.params as Record<string, unknown> | undefined;
    return parseComicBubblesProject(rawParams?.comicBubbles);
  }, [item?.params]);

  useEffect(() => {
    download.close();
  }, [item?.id, download.close]);

  useEffect(() => {
    if (!item) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !download.open) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [item, download.open, onClose]);

  const size =
    p.width && p.height ? `${p.width} × ${p.height}` : item?.width && item?.height ? `${item.width} × ${item.height}` : "—";
  const metaRatio =
    item?.width && item?.height
      ? item.width / item.height
      : p.width && p.height
        ? p.width / p.height
        : 1;
  const ratio = item && loadedRatio?.id === item.id ? loadedRatio.ratio : metaRatio;
  const prompt = item ? promptText(item) : "";
  const negative = item ? negativeText(item) : "";
  const chars = item ? charCaptions(item) : [];

  async function copyArtists() {
    const text = item ? artistText(item) : "";
    pushToast((await copyText(text)) ? "已复制画师串" : "没有可复制的画师", text ? "ok" : "warn");
  }

  async function copyPrompt() {
    pushToast((await copyText(prompt)) ? "已复制 Prompt" : "没有 Prompt", prompt ? "ok" : "warn");
  }

  async function copyNegative() {
    pushToast((await copyText(negative)) ? "已复制 Negative" : "没有 Negative", negative ? "ok" : "warn");
  }

  return (
    <aside
      className={`inspector${item ? " open" : ""}`}
      id={id}
      aria-hidden={!item}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className="insp-stage"
        onMouseDown={(e) => {
          if (e.target === e.currentTarget) onClose();
        }}
      >
        <div
          className="insp-shell"
          role="dialog"
          aria-modal={Boolean(item)}
          aria-label="图片详情"
          style={{ "--r": ratio } as CSSProperties}
        >
          <div className="insp-media">
            {item && (
              <img
                src={item.imageUrl}
                alt={item.name || ""}
                width={item.width || undefined}
                height={item.height || undefined}
                draggable={Boolean(item.imageUrl)}
                onDragStart={(e) => {
                  if (!e.dataTransfer) return;
                  writeStudioShotDrag(e.dataTransfer, {
                    id: item.id,
                    blobHash: !item.albumId && item.hash ? item.hash : undefined,
                    url: item.imageUrl || item.thumbUrl,
                    name: item.name,
                  });
                }}
                onLoad={(e) => {
                  const { naturalWidth, naturalHeight } = e.currentTarget;
                  if (naturalWidth > 0 && naturalHeight > 0) {
                    setLoadedRatio({ id: item.id, ratio: naturalWidth / naturalHeight });
                  }
                }}
              />
            )}
          </div>

          <div className="insp-panel">
          <header className="insp-head">
            <span className="pane-title">图片详情</span>
            <button
              className="icon-btn"
              type="button"
              title="复制画师串"
              aria-label="复制画师串"
              disabled={!item}
              onClick={() => void copyArtists()}
            >
              <IconCopy />
            </button>
            <button className="icon-btn" type="button" title="关闭" aria-label="关闭" onClick={onClose}>
              <IconX />
            </button>
          </header>

          <div className="insp-body">
            {item && (
              <>
                <div className="artist-row insp-artists">
                  {item.artists.length ? (
                    item.artists.map((n) => (
                      <ArtistHoverTrigger className="chip" name={n} key={n}>
                        artist:{n}
                        <BasketAddButton names={[n]} />
                      </ArtistHoverTrigger>
                    ))
                  ) : (
                    <span className="chip">未识别画师</span>
                  )}
                </div>

                {primaryArtist && (
                  <section className="insp-block insp-style-profile">
                    <div className="insp-block-head">
                      <span>画师风格标签与描述</span>
                      <button
                        className="insp-copy-btn"
                        type="button"
                        disabled={tagStatus.running || savingProfile}
                        title="用当前 Agent 视觉模型重新分析该画师风格"
                        onClick={() => void retagThisArtist()}
                      >
                        {tagStatus.running && tagStatus.inFlight.includes(primaryArtist)
                          ? "打标中…"
                          : "AI 打标"}
                      </button>
                    </div>
                    <div className="insp-style-tags">
                      {tagsDraft.length ? (
                        tagsDraft.map((tag) => (
                          <span key={tag} className="style-tag editable">
                            {tag}
                            <button
                              type="button"
                              aria-label={`移除标签 ${tag}`}
                              disabled={savingProfile}
                              onClick={() => removeDraftTag(tag)}
                            >
                              ×
                            </button>
                          </span>
                        ))
                      ) : (
                        <span className="insp-style-empty">暂无风格标签</span>
                      )}
                    </div>
                    <div className="insp-style-add">
                      <input
                        type="text"
                        value={tagInput}
                        placeholder="输入新标签后回车（支持逗号分隔，如 厚涂, 人物脸部国风）"
                        disabled={savingProfile}
                        onChange={(e) => setTagInput(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            addDraftTag();
                          }
                        }}
                      />
                      <button
                        type="button"
                        className="mini"
                        disabled={savingProfile || !tagInput.trim()}
                        onClick={addDraftTag}
                      >
                        添加
                      </button>
                    </div>
                    <textarea
                      className="insp-style-note"
                      rows={3}
                      value={noteDraft}
                      placeholder="自然语言画风描述（如：半厚涂质感，人物脸部偏国风精致，柔光氛围…）"
                      disabled={savingProfile}
                      onChange={(e) => setNoteDraft(e.target.value)}
                      onBlur={() => {
                        if (noteDraft.trim() !== itemStyleNote.trim()) {
                          void saveArtistProfile(tagsDraft, noteDraft);
                        }
                      }}
                    />
                  </section>
                )}

                <dl className="insp-meta">
                  <MetaItem label="文件" value={item.name || "—"} full />
                  <MetaItem label="模型" value={p.model || "—"} full />
                  <MetaItem label="分辨率" value={size} />
                  <MetaItem label="来源" value={p.software || "—"} />
                  <MetaItem label="步数" value={p.steps != null ? String(p.steps) : "—"} />
                  <MetaItem label="CFG" value={p.scale != null ? String(p.scale) : "—"} />
                  <MetaItem label="Sampler" value={p.sampler || "—"} />
                  <MetaItem label="解析" value={sourceLabel(p.source)} />
                  <MetaItem label="Seed" value={p.seed != null ? String(p.seed) : "—"} full />
                </dl>

                {album != null && (
                  <div className="move-row insp-album">
                    <label htmlFor={albumId}>收藏夹</label>
                    {album}
                  </div>
                )}

                <PromptBlock title="Prompt" text={prompt} onCopy={prompt ? () => void copyPrompt() : undefined} />
                <PromptBlock title="Negative" text={negative} onCopy={negative ? () => void copyNegative() : undefined} />
                {chars.map((c, i) => {
                  const center = c.centers?.[0];
                  const pos = center ? ` · (${Number(center.x).toFixed(2)}, ${Number(center.y).toFixed(2)})` : "";
                  return <PromptBlock key={i} title={`角色 ${i + 1}${pos}`} text={c.char_caption || ""} />;
                })}
              </>
            )}
          </div>

          <footer className="insp-foot">
            <button
              className="btn insp-download"
              type="button"
              disabled={!item?.imageUrl}
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => item && download.toggle(e.currentTarget)}
            >
              <IconDownload />
              下载
            </button>
            <button className="btn" type="button" disabled={!item} onClick={() => void copyPrompt()}>
              复制 Prompt
            </button>
            {item && (
              <button
                className="btn"
                type="button"
                onClick={() => {
                  onClose();
                  openBubbleEditorInGallery({
                    project: comicBubbles,
                    previewUrl: item.imageUrl,
                    albumId: item.albumId || undefined,
                    artworkId: item.albumId ? item.id : undefined,
                  });
                }}
              >
                编辑气泡
              </button>
            )}
            <button className="btn btn-primary" type="button" disabled={!item} onClick={onGenerate}>
              用此参数生图
            </button>
            <button className="btn btn-danger" type="button" disabled={!item} onClick={onDelete}>
              删除
            </button>
            <DownloadMenu
              open={download.open}
              left={download.pos.left}
              top={download.pos.top}
              onClose={download.close}
              onPick={(kind) => item && void downloadArtwork(item, kind)}
            />
          </footer>
        </div>
      </div>
      </div>
    </aside>
  );
}
