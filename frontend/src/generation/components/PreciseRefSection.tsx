import { useEffect, useRef, useState, type DragEvent } from "react";
import {
  activeCharRefCount,
  activeRefs,
  defaultPreferSameOutfit,
  fileFromShotRef,
  infillRefWarning,
  isImageFile,
  MAX_PRECISE_REFS,
  PRECISE_REF_LABEL,
  PRECISE_REF_PRICE,
  readStudioShotDrag,
  REF_SLIDER_STEP,
  refStrengthToSlider,
  sliderToRefStrength,
} from "@/data";
import type { PreciseRef, PreciseRefType } from "@/data/types";
import { useStudioActions, useStudioStore, useUiStore } from "@/state";
import { IconCheck, IconImage, IconX } from "./icons";

const REF_TYPES: PreciseRefType[] = ["character&style", "character", "style", "outfit"];

function RefCard({
  item,
  onPatch,
  onRemove,
  onReplace,
}: {
  item: PreciseRef;
  onPatch: (id: string, patch: Partial<PreciseRef>) => void;
  onRemove: (id: string) => void;
  onReplace: (id: string, file: File) => void;
}) {
  const fileRef = useRef<HTMLInputElement>(null);
  const [focused, setFocused] = useState(false);
  const [draft, setDraft] = useState(() => String(item.strength));
  const enabled = item.enabled !== false;
  const showOutfitToggle = item.type === "character" || item.type === "character&style";

  useEffect(() => {
    if (!focused) setDraft(String(item.strength));
  }, [item.strength, focused]);

  function onDraftChange(raw: string) {
    setDraft(raw);
    const trimmed = raw.trim();
    if (!trimmed || trimmed === "-" || trimmed === "." || trimmed === "-.") return;
    const n = Number(trimmed);
    if (Number.isFinite(n)) onPatch(item.id, { strength: n });
  }

  function onDraftBlur() {
    setFocused(false);
    const trimmed = draft.trim();
    const n = Number(trimmed);
    if (trimmed && Number.isFinite(n)) {
      onPatch(item.id, { strength: n });
      setDraft(String(n));
    } else {
      setDraft(String(item.strength));
    }
  }

  return (
    <article className={`ref-card${enabled ? "" : " disabled"}`}>
      <div className="ref-card-head">
        <button className="i2i-thumb ref-thumb" type="button" title="点击替换参考图" onClick={() => fileRef.current?.click()}>
          <img src={item.url} alt="精确参考" />
        </button>
        <span className="ref-meta">
          <b>{PRECISE_REF_LABEL[item.type]}</b>
          <small>{item.width && item.height ? `${item.width} × ${item.height}` : "参考图"}</small>
        </span>
        <span className="ref-card-actions">
          <button
            className={`ico ${enabled ? "ok" : "off"}`}
            type="button"
            title={enabled ? "已启用" : "已禁用"}
            onClick={() => onPatch(item.id, { enabled: !enabled })}
          >
            <IconCheck />
          </button>
          <button className="ico" type="button" title="移除参考图" onClick={() => onRemove(item.id)}>
            <IconX />
          </button>
        </span>
      </div>
      <div className="ref-modes" role="group" aria-label="参考模式">
        {REF_TYPES.map((t) => (
          <button
            key={t}
            type="button"
            className={item.type === t ? "on" : ""}
            onClick={() => onPatch(item.id, { type: t, preferSameOutfit: defaultPreferSameOutfit(t) })}
          >
            {PRECISE_REF_LABEL[t]}
          </button>
        ))}
      </div>
      {showOutfitToggle ? (
        <label className="ref-check">
          <input
            type="checkbox"
            checked={item.preferSameOutfit}
            onChange={(e) => onPatch(item.id, { preferSameOutfit: e.target.checked })}
          />
          保留原服装（Prefer same outfit）
        </label>
      ) : null}
      <label className="ai-field ref-field">
        <span>Strength</span>
        <div className="ai-slide ref-slide">
          <input
            className={`ai-box${item.strength < 0 ? " is-neg" : ""}`}
            type="text"
            inputMode="decimal"
            aria-label="参考强度"
            title="滑块范围 0~5（中点 1.0）；此处可直接输入负值或大于 5 的数值"
            value={draft}
            onFocus={() => setFocused(true)}
            onChange={(e) => onDraftChange(e.target.value)}
            onBlur={onDraftBlur}
          />
          <span className="ref-range-wrap" title="中点为 1.0（左段 0~1，右段 1~5）">
            <input
              type="range"
              min={0}
              max={1}
              step={REF_SLIDER_STEP}
              value={refStrengthToSlider(item.strength)}
              onChange={(e) => {
                const v = sliderToRefStrength(Number(e.target.value));
                onPatch(item.id, { strength: v });
                setDraft(String(v));
              }}
            />
          </span>
        </div>
      </label>
      <input
        ref={fileRef}
        type="file"
        accept="image/png,image/jpeg,image/webp"
        hidden
        onChange={(e) => {
          const file = e.target.files?.[0];
          e.target.value = "";
          if (file) onReplace(item.id, file);
        }}
      />
    </article>
  );
}

export function PreciseRefSection() {
  const references = useStudioStore((s) => s.references);
  const patchRef = useStudioStore((s) => s.patchRef);
  const removeRef = useStudioStore((s) => s.removeRef);
  const clearRefs = useStudioStore((s) => s.clearRefs);
  const model = useStudioStore((s) => s.form.model);
  const effort = useStudioStore((s) => s.form.effort);
  const hasMask = useStudioStore((s) => Boolean(s.i2i?.maskHash));
  const hasShot = useStudioStore((s) => s.session.some((x) => x.id === s.currentId && !x.pending && x.blobHash));
  const { addRefFromFile, addRefFromShot, replaceRefFromFile } = useStudioActions();
  const fileRef = useRef<HTMLInputElement>(null);

  const enabledList = activeRefs(references);
  const enabledCount = enabledList.length;
  const charRefCount = activeCharRefCount(references);
  const full = references.length >= MAX_PRECISE_REFS;

  async function onDrop(e: DragEvent) {
    const shot = readStudioShotDrag(e.dataTransfer);
    const files = [...(e.dataTransfer?.files || [])].filter((f) => isImageFile(f));
    if (!shot && !files.length) return;
    // 阻止冒泡与默认打开，同时收起全局拖拽遮罩，避免遮罩卡死。
    e.preventDefault();
    e.stopPropagation();
    useUiStore.getState().hideOverlay();
    if (files.length) {
      for (const file of files) {
        const ok = await addRefFromFile(file);
        if (!ok) break;
      }
      return;
    }
    if (shot) {
      const stored = useStudioStore
        .getState()
        .session.find((x) => !x.pending && (x.id === shot.id || (shot.blobHash && x.blobHash === shot.blobHash)));
      if (stored?.blobHash) {
        addRefFromShot(stored);
        return;
      }
      const f = await fileFromShotRef(shot);
      if (f) void addRefFromFile(f);
    }
  }

  return (
    <section>
      <div className="sec-label ref-head">
        <span>
          精确参考 <b>{references.length}/{MAX_PRECISE_REFS}</b>
          {enabledCount > 0 ? <em className="ref-cost"> (+{enabledCount * PRECISE_REF_PRICE}/张)</em> : null}
        </span>
        <span className="ref-head-actions">
          <button className="i2i-mini" type="button" disabled={full} onClick={() => fileRef.current?.click()}>
            上传
          </button>
          <button
            className="i2i-mini"
            type="button"
            disabled={!hasShot || full}
            title="把画布里当前这张图加入精确参考"
            onClick={() => addRefFromShot()}
          >
            用当前图
          </button>
          {references.length > 0 ? (
            <button className="i2i-mini" type="button" onClick={clearRefs}>
              清空
            </button>
          ) : null}
        </span>
      </div>

      {hasMask && enabledCount > 0 ? <p className="ref-warn">{infillRefWarning(model)}</p> : null}
      {model === "nai-diffusion-5-full" && effort === "medium" && enabledCount > 0 ? (
        <p className="ref-note">已自动切换为通常力度以支持精确参考（先前隐藏的步数与负面词已生效，请留意步数及费用）。</p>
      ) : null}
      {charRefCount >= 2 ? (
        <p className="ref-note">多张角色参考会融合成同一角色，不会拆分为多个独立角色。</p>
      ) : null}

      {references.length === 0 ? (
        <div className="i2i ref-drop" onDragOver={(e) => e.preventDefault()} onDrop={onDrop}>
          <button className="i2i-main" type="button" onClick={() => fileRef.current?.click()}>
            <span className="i2i-ico">
              <IconImage />
            </span>
            <span className="i2i-copy">
              <b>添加精确参考（V5）</b>
              <small>支持角色、画风、服装参考；可直接拖入本地或历史图。</small>
            </span>
          </button>
        </div>
      ) : (
        <div className="ref-list" onDragOver={(e) => e.preventDefault()} onDrop={onDrop}>
          {references.map((item) => (
            <RefCard
              key={item.id}
              item={item}
              onPatch={patchRef}
              onRemove={removeRef}
              onReplace={(id, file) => void replaceRefFromFile(id, file)}
            />
          ))}
        </div>
      )}

      <input
        ref={fileRef}
        type="file"
        multiple
        accept="image/png,image/jpeg,image/webp"
        hidden
        onChange={async (e) => {
          const files = [...(e.target.files || [])];
          e.target.value = "";
          for (const file of files) {
            const ok = await addRefFromFile(file);
            if (!ok) break;
          }
        }}
      />
    </section>
  );
}
