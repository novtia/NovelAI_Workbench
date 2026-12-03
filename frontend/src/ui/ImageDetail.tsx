import { useEffect, useMemo, useState, type CSSProperties, type ReactNode } from "react";
import { parseComicBubblesProject } from "@/api/comic";
import { artistText, asMeta, charCaptions, copyText, negativeText, promptText, sourceLabel, writeStudioShotDrag } from "@/data";
import type { Artwork } from "@/data/types";
import { IconCopy, IconDownload, IconX } from "@/generation/components/icons";
import { pushToast } from "@/state";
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
  const p = asMeta(item?.params);
  const download = useDownloadPop();
  const [loadedRatio, setLoadedRatio] = useState<{ id: string; ratio: number } | null>(null);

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
