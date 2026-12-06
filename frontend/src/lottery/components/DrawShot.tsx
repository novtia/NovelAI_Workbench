import { useState } from "react";
import { previewUrl } from "@/data";
import type { LotShot } from "@/data/types";
import { useLotteryActions, useLotteryStore } from "@/state";
import { IconCheck, IconCopyPlus } from "@/generation/components/icons";
import { ImageLightbox } from "@/ui/ImageLightbox";

export function DrawShot({
  batchId,
  drawId,
  shotIndex,
  item,
}: {
  batchId: string;
  drawId: string;
  shotIndex: number;
  item: LotShot;
}) {
  const [lightboxOpen, setLightboxOpen] = useState(false);
  const savedShots = useLotteryStore((s) => s.savedShots);
  const openSave = useLotteryActions().openSave;
  const url = previewUrl(item);
  const thumb = item.thumbUrl || url;
  const fullUrl = url || thumb;
  const hash = item.blobHash || item.id || "";
  const saved = Boolean(item.savedId || item.albumId || (hash && savedShots[hash]));

  return (
    <div className="draw-shot">
      <button
        type="button"
        className="draw-shot-btn"
        title={saved ? "点击查看大图" : "点击查看大图（未入库）"}
        onClick={() => {
          if (fullUrl) setLightboxOpen(true);
        }}
      >
        <img src={thumb} alt="" decoding="async" loading="lazy" />
      </button>
      <button
        type="button"
        className={`draw-save${saved ? " is-saved" : ""}`}
        title={saved ? "已在图库" : "保存到图库"}
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (saved) return;
          openSave(e.currentTarget, { batchId, drawId, shotIndex, item });
        }}
      >
        {saved ? <IconCheck /> : <IconCopyPlus />}
      </button>
      {lightboxOpen && fullUrl && (
        <ImageLightbox src={fullUrl} onClose={() => setLightboxOpen(false)} />
      )}
    </div>
  );
}
