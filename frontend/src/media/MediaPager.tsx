import { useEffect, useState } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";

type Props = {
  page: number;
  hasMore: boolean;
  loading?: boolean;
  totalPages?: number | null;
  variant?: "compact" | "bottom";
  onPageChange: (nextPage: number) => void;
};

/**
 * 媒体翻页器：支持「上一页 / 下一页」以及直接输入目标页码按回车或点击跳转。
 */
export function MediaPager({
  page,
  hasMore,
  loading = false,
  totalPages = null,
  variant = "compact",
  onPageChange,
}: Props) {
  const [draft, setDraft] = useState(String(page));

  useEffect(() => {
    setDraft(String(page));
  }, [page]);

  function commitJump() {
    const raw = draft.trim();
    if (!raw) {
      setDraft(String(page));
      return;
    }
    const parsed = Math.floor(Number(raw));
    if (!Number.isFinite(parsed) || parsed < 1) {
      setDraft(String(page));
      return;
    }
    const clamped =
      totalPages != null && totalPages > 0
        ? Math.min(totalPages, Math.max(1, parsed))
        : Math.max(1, Math.min(9999, parsed));
    setDraft(String(clamped));
    if (clamped !== page) {
      onPageChange(clamped);
    }
  }

  if (variant === "bottom") {
    return (
      <div className="m-bottom-pager">
        <button
          type="button"
          className="btn"
          disabled={page <= 1 || loading}
          onClick={() => onPageChange(Math.max(1, page - 1))}
        >
          <ChevronLeft /> 上一页
        </button>

        <form
          className="m-page-jump bottom"
          onSubmit={(e) => {
            e.preventDefault();
            commitJump();
          }}
        >
          <span className="m-page-jump-label">第</span>
          <input
            type="number"
            min={1}
            max={totalPages ?? 9999}
            aria-label="输入页码跳转"
            title="输入页码后按回车跳转"
            value={draft}
            disabled={loading}
            onFocus={(e) => e.currentTarget.select()}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={commitJump}
          />
          <span className="m-page-jump-label">
            {totalPages != null && totalPages > 0 ? `/ ${totalPages} 页` : "页"}
          </span>
          <button
            type="submit"
            className="btn m-page-jump-btn"
            disabled={loading}
          >
            跳转
          </button>
        </form>

        <button
          type="button"
          className="btn"
          disabled={!hasMore || loading}
          onClick={() => onPageChange(page + 1)}
        >
          下一页 <ChevronRight />
        </button>
      </div>
    );
  }

  return (
    <div className="m-pager">
      <button
        type="button"
        className="btn m-page-btn"
        disabled={page <= 1 || loading}
        title="上一页"
        onClick={() => onPageChange(Math.max(1, page - 1))}
      >
        <ChevronLeft />
      </button>

      <form
        className="m-page-jump"
        onSubmit={(e) => {
          e.preventDefault();
          commitJump();
        }}
      >
        <span className="m-page-jump-prefix">P.</span>
        <input
          type="number"
          min={1}
          max={totalPages ?? 9999}
          aria-label="输入页码跳转"
          title="输入页码后按回车跳转"
          value={draft}
          disabled={loading}
          onFocus={(e) => e.currentTarget.select()}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commitJump}
        />
        {totalPages != null && totalPages > 0 ? (
          <span className="m-page-jump-total">/{totalPages}</span>
        ) : null}
      </form>

      <button
        type="button"
        className="btn m-page-btn"
        disabled={!hasMore || loading}
        title="下一页"
        onClick={() => onPageChange(page + 1)}
      >
        <ChevronRight />
      </button>
    </div>
  );
}
