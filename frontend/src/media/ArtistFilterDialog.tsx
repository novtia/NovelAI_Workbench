import { useEffect, useRef, useState } from "react";
import { RotateCcw, SlidersHorizontal, X } from "lucide-react";
import type { MediaArtistOrder } from "@/state";

export type ArtistFilterDraft = {
  minPosts: number;
  order: MediaArtistOrder;
  hasTag: "" | "true" | "false";
  isDeleted: "" | "true" | "false";
  onlyHasAlias: boolean;
  onlyHasUrls: boolean;
  excludeInLib: boolean;
};

type Props = {
  open: boolean;
  value: ArtistFilterDraft;
  onClose: () => void;
  onApply: (next: ArtistFilterDraft) => void;
  onReset: () => void;
};

const MIN_POST_PRESETS = [
  { value: 0, label: "不限" },
  { value: 10, label: "> 10 张图" },
  { value: 50, label: "> 50 张图" },
  { value: 100, label: "> 100 张图" },
  { value: 300, label: "> 300 张图" },
  { value: 500, label: "> 500 张图" },
];

const ORDER_OPTIONS: { value: MediaArtistOrder; label: string }[] = [
  { value: "created_at", label: "最新收录" },
  { value: "updated_at", label: "最近更新" },
  { value: "post_count", label: "作品最多" },
  { value: "name", label: "按名称 (A-Z)" },
];

const HAS_TAG_OPTIONS: { value: "" | "true" | "false"; label: string }[] = [
  { value: "true", label: "有作品 (>0)" },
  { value: "", label: "全部" },
  { value: "false", label: "无作品 (0)" },
];

const DELETED_OPTIONS: { value: "" | "true" | "false"; label: string }[] = [
  { value: "false", label: "正常" },
  { value: "", label: "全部" },
  { value: "true", label: "已删除" },
];

export function countActiveArtistFilters(f: ArtistFilterDraft): number {
  let n = 0;
  if (f.minPosts > 0) n += 1;
  if (f.order !== "created_at") n += 1;
  if (f.hasTag !== "true") n += 1;
  if (f.isDeleted !== "false") n += 1;
  if (f.onlyHasAlias) n += 1;
  if (f.onlyHasUrls) n += 1;
  if (f.excludeInLib) n += 1;
  return n;
}

export function ArtistFilterDialog({
  open,
  value,
  onClose,
  onApply,
  onReset,
}: Props) {
  const ref = useRef<HTMLDialogElement>(null);
  const [draft, setDraft] = useState<ArtistFilterDraft>(value);
  const [customMin, setCustomMin] = useState("");

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    if (open) {
      setDraft(value);
      const isPreset = MIN_POST_PRESETS.some((p) => p.value === value.minPosts);
      setCustomMin(value.minPosts > 0 && !isPreset ? String(value.minPosts) : "");
      if (!el.open) el.showModal();
    } else if (el.open) {
      el.close();
    }
  }, [open, value]);

  const activeCount = countActiveArtistFilters(draft);

  return (
    <dialog
      className="modal m-artist-filter-dialog"
      ref={ref}
      aria-labelledby="maf-title"
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onClick={(e) => {
        if (e.target === ref.current) onClose();
      }}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onApply(draft);
        }}
      >
        <div className="maf-head">
          <div className="maf-title-wrap">
            <SlidersHorizontal className="maf-title-ico" />
            <h3 id="maf-title">筛选 Danbooru 画师</h3>
          </div>
          <button
            className="icon-btn"
            type="button"
            title="关闭"
            aria-label="关闭"
            onClick={onClose}
          >
            <X />
          </button>
        </div>

        <div className="maf-body">
          {/* 作品数门槛（核心需求：>10 / >50 / >100 等） */}
          <div className="maf-sec">
            <div className="maf-sec-head">
              <span className="maf-label">画师作品数 (Post Count)</span>
              <span className="maf-hint">过滤掉作品过少的画师</span>
            </div>
            <div className="maf-pills">
              {MIN_POST_PRESETS.map((p) => (
                <button
                  key={p.value}
                  type="button"
                  className={draft.minPosts === p.value && !customMin ? "on" : ""}
                  onClick={() => {
                    setCustomMin("");
                    setDraft((d) => ({
                      ...d,
                      minPosts: p.value,
                      hasTag: p.value > 0 ? "true" : d.hasTag,
                    }));
                  }}
                >
                  {p.label}
                </button>
              ))}
            </div>
            <div className="maf-custom-min">
              <label htmlFor="maf-custom-min-input">自定义门槛：画师图 &gt;</label>
              <input
                id="maf-custom-min-input"
                type="number"
                min={0}
                max={999999}
                placeholder="例如 20"
                value={customMin}
                onChange={(e) => {
                  const raw = e.target.value;
                  setCustomMin(raw);
                  const num = Math.max(0, Math.floor(Number(raw) || 0));
                  setDraft((d) => ({
                    ...d,
                    minPosts: num,
                    hasTag: num > 0 ? "true" : d.hasTag,
                  }));
                }}
              />
              <span>张</span>
            </div>
          </div>

          {/* 排序方式 */}
          <div className="maf-sec">
            <span className="maf-label">排序方式 (Order)</span>
            <div className="maf-pills">
              {ORDER_OPTIONS.map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  className={draft.order === opt.value ? "on" : ""}
                  onClick={() => setDraft((d) => ({ ...d, order: opt.value }))}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          {/* 是否有作品 & 账号状态 */}
          <div className="maf-grid-2">
            <div className="maf-sec">
              <span className="maf-label">是否有作品 (Has tag?)</span>
              <div className="maf-pills">
                {HAS_TAG_OPTIONS.map((opt) => (
                  <button
                    key={opt.value || "all"}
                    type="button"
                    disabled={draft.minPosts > 0 && opt.value !== "true"}
                    className={draft.hasTag === opt.value ? "on" : ""}
                    onClick={() => setDraft((d) => ({ ...d, hasTag: opt.value }))}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="maf-sec">
              <span className="maf-label">画师状态 (Deleted?)</span>
              <div className="maf-pills">
                {DELETED_OPTIONS.map((opt) => (
                  <button
                    key={opt.value || "all"}
                    type="button"
                    className={draft.isDeleted === opt.value ? "on" : ""}
                    onClick={() => setDraft((d) => ({ ...d, isDeleted: opt.value }))}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
            </div>
          </div>

          {/* 额外实用过滤开关 */}
          <div className="maf-sec">
            <span className="maf-label">更多条件</span>
            <div className="maf-checks">
              <label className="maf-check">
                <input
                  type="checkbox"
                  checked={draft.onlyHasAlias}
                  onChange={(e) =>
                    setDraft((d) => ({ ...d, onlyHasAlias: e.target.checked }))
                  }
                />
                <span>仅看有别名 / 译名的画师（方便中文/日文检索）</span>
              </label>
              <label className="maf-check">
                <input
                  type="checkbox"
                  checked={draft.onlyHasUrls}
                  onChange={(e) =>
                    setDraft((d) => ({ ...d, onlyHasUrls: e.target.checked }))
                  }
                />
                <span>仅看关联了主页外链的画师（Pixiv / Twitter 等）</span>
              </label>
              <label className="maf-check">
                <input
                  type="checkbox"
                  checked={draft.excludeInLib}
                  onChange={(e) =>
                    setDraft((d) => ({ ...d, excludeInLib: e.target.checked }))
                  }
                />
                <span>隐藏已存入「单画师库」的画师（发现新画师）</span>
              </label>
            </div>
          </div>
        </div>

        <div className="maf-foot">
          <button
            type="button"
            className="btn"
            disabled={activeCount === 0}
            onClick={() => {
              setCustomMin("");
              onReset();
            }}
          >
            <RotateCcw /> 重置默认
          </button>
          <div className="maf-actions">
            <button type="button" className="btn" onClick={onClose}>
              取消
            </button>
            <button type="submit" className="btn btn-primary">
              应用筛选{activeCount > 0 ? ` (${activeCount})` : ""}
            </button>
          </div>
        </div>
      </form>
    </dialog>
  );
}
