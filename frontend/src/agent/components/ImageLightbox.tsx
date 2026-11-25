import { useEffect } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";

export function ImageLightbox({
  src,
  alt,
  onClose,
}: {
  src: string;
  alt?: string;
  onClose: () => void;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return createPortal(
    <div className="ag-lightbox" onClick={onClose} role="dialog" aria-modal="true">
      <button
        type="button"
        className="ag-lightbox-close"
        aria-label="关闭预览"
        onClick={onClose}
      >
        <X />
      </button>
      <img
        src={src}
        alt={alt || ""}
        className="ag-lightbox-img"
        onClick={(e) => e.stopPropagation()}
      />
    </div>,
    document.body,
  );
}
