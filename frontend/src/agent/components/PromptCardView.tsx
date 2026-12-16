import { memo, useState } from "react";
import {
  ArrowRightLeft,
  ChevronDown,
  ChevronRight,
  Copy,
  Play,
  Sparkles,
} from "lucide-react";
import { generationApi } from "@/api";
import {
  defaultChar,
  defaultForm,
  formToPayload,
  groupColorIndex,
  parsePromptGroups,
  stripPromptGroups,
} from "@/data";
import type { Character, GenderId } from "@/data/types";
import { getSelectedStudioForm, handleStudioRpc } from "@/state/agentBridge";
import { useAgentStore } from "@/state/agentStore";
import { setJobTab } from "@/state/jobTabs";
import { activeTab } from "@/state/scoped";
import { pushToast } from "@/state/toast";
import { LayoutCanvasView, parseLayoutXml } from "./LayoutCanvasView";

export type PromptCardCharacter = {
  label?: string;
  gender?: GenderId;
  prompt: string;
  uc?: string;
  x?: number;
  y?: number;
};

export type PromptCardData = {
  kind?: string;
  title?: string;
  mode?: "illustration" | "single_panel_comic" | "multi_panel_comic" | string;
  layoutTechniques?: string[];
  layoutXml?: string;
  asciiLayout?: string;
  notes?: string;
  prompt: string;
  uc?: string;
  characters?: PromptCardCharacter[];
  useCoords?: boolean;
  width?: number;
  height?: number;
};

const MODE_LABELS: Record<string, string> = {
  illustration: "单张插画 / CG",
  single_panel_comic: "单分镜漫画",
  multi_panel_comic: "多格漫画",
};

const GENDER_LABELS: Record<string, string> = {
  f: "Girl",
  m: "Boy",
  o: "Other",
};

export function parsePromptCard(output: unknown, input?: Record<string, unknown>): PromptCardData | null {
  const src =
    output && typeof output === "object"
      ? (output as Record<string, unknown>)
      : input && typeof input === "object"
        ? input
        : null;
  if (!src) return null;
  const prompt = typeof src.prompt === "string" ? src.prompt.trim() : "";
  if (!prompt) return null;

  const rawChars = Array.isArray(src.characters) ? src.characters : [];
  const characters: PromptCardCharacter[] = rawChars
    .filter((c): c is Record<string, unknown> => Boolean(c && typeof c === "object"))
    .map((c, idx): PromptCardCharacter => ({
      label: typeof c.label === "string" && c.label.trim() ? c.label.trim() : `角色 ${idx + 1}`,
      gender: (c.gender === "m" || c.gender === "o" ? c.gender : "f") as GenderId,
      prompt: typeof c.prompt === "string" ? c.prompt : "",
      uc: typeof c.uc === "string" ? c.uc : "",
      x: typeof c.x === "number" ? c.x : 0.5,
      y: typeof c.y === "number" ? c.y : 0.5,
    }))
    .filter((c) => c.prompt.trim().length > 0);

  const techniques = Array.isArray(src.layoutTechniques)
    ? src.layoutTechniques
    : Array.isArray(src.layout_techniques)
      ? src.layout_techniques
      : [];

  return {
    kind: typeof src.kind === "string" ? src.kind : "prompt_card",
    title: typeof src.title === "string" ? src.title : "提示词方案",
    mode: typeof src.mode === "string" ? src.mode : "illustration",
    layoutTechniques: techniques.filter((t): t is string => typeof t === "string" && t.trim().length > 0),
    layoutXml:
      typeof src.layoutXml === "string"
        ? src.layoutXml
        : typeof src.layout_xml === "string"
          ? src.layout_xml
          : "",
    asciiLayout:
      typeof src.asciiLayout === "string"
        ? src.asciiLayout
        : typeof src.ascii_layout === "string"
          ? src.ascii_layout
          : "",
    notes: typeof src.notes === "string" ? src.notes : "",
    prompt,
    uc: typeof src.uc === "string" ? src.uc : "",
    characters,
    useCoords:
      typeof src.useCoords === "boolean"
        ? src.useCoords
        : typeof src.use_coords === "boolean"
          ? src.use_coords
          : characters.length > 0,
    width: typeof src.width === "number" ? src.width : undefined,
    height: typeof src.height === "number" ? src.height : undefined,
  };
}

export const PromptCardView = memo(function PromptCardView({ data }: { data: PromptCardData }) {
  const hasVisualLayout = Boolean(data.layoutXml && parseLayoutXml(data.layoutXml));
  const [showLayout, setShowLayout] = useState(Boolean(hasVisualLayout || data.asciiLayout));
  const [showUc, setShowUc] = useState(false);
  const [expandedChars, setExpandedChars] = useState<Record<number, boolean>>({});
  const [expandedCharUc, setExpandedCharUc] = useState<Record<number, boolean>>({});
  const [busyAction, setBusyAction] = useState<"replace" | "replace_gen" | "direct" | null>(null);

  const chars = data.characters ?? [];
  const allCharsExpanded = chars.length > 0 && chars.every((_, i) => Boolean(expandedChars[i]));
  const toggleAllChars = () => {
    if (allCharsExpanded) {
      setExpandedChars({});
    } else {
      const next: Record<number, boolean> = {};
      chars.forEach((_, i) => {
        next[i] = true;
      });
      setExpandedChars(next);
    }
  };
  const modeLabel = MODE_LABELS[data.mode || "illustration"] || data.mode || "提示词方案";

  const buildStudioPayload = () => {
    const customUc = (data.uc || "").trim();
    return {
      prompt: data.prompt,
      ...(customUc ? { uc: customUc } : {}),
      characters: chars.map((c) => ({
        prompt: c.prompt,
        uc: c.uc || "",
        x: typeof c.x === "number" ? c.x : 0.5,
        y: typeof c.y === "number" ? c.y : 0.5,
        gender: (c.gender || "f") as GenderId,
        enabled: true,
      })),
      useCoords: data.useCoords ?? chars.length > 0,
      ...(typeof data.width === "number" ? { width: data.width } : {}),
      ...(typeof data.height === "number" ? { height: data.height } : {}),
    };
  };

  const onReplaceStudio = async () => {
    if (busyAction) return;
    setBusyAction("replace");
    const tabId = activeTab();
    const sessionId = useAgentStore.getState().activeId ?? undefined;
    try {
      await handleStudioRpc({
        requestId: `pc-update-${Date.now()}`,
        action: "update",
        open_studio: true,
        tab_id: tabId,
        sessionId,
        ...buildStudioPayload(),
      });
    } catch (err) {
      pushToast(`写入生图室失败：${(err as Error).message || "未知错误"}`);
    } finally {
      setBusyAction(null);
    }
  };

  const onReplaceAndGenerate = async () => {
    if (busyAction) return;
    setBusyAction("replace_gen");
    const tabId = activeTab();
    const sessionId = useAgentStore.getState().activeId ?? undefined;
    try {
      await handleStudioRpc({
        requestId: `pc-update-${Date.now()}`,
        action: "update",
        open_studio: true,
        tab_id: tabId,
        sessionId,
        ...buildStudioPayload(),
      });
      await handleStudioRpc({
        requestId: `pc-gen-${Date.now()}`,
        action: "generate",
        open_studio: true,
        tab_id: tabId,
        sessionId,
      });
    } catch (err) {
      pushToast(`替换并生图失败：${(err as Error).message || "未知错误"}`);
    } finally {
      setBusyAction(null);
    }
  };

  const onDirectGenerate = async () => {
    if (busyAction) return;
    setBusyAction("direct");
    try {
      const base = getSelectedStudioForm() ?? defaultForm();
      const customUc = (data.uc || "").trim();
      const mappedChars: Character[] = chars.map((c) => ({
        ...defaultChar({ gender: c.gender || "f" }),
        prompt: c.prompt,
        uc: c.uc || "",
        x: typeof c.x === "number" ? Math.max(0, Math.min(1, c.x)) : 0.5,
        y: typeof c.y === "number" ? Math.max(0, Math.min(1, c.y)) : 0.5,
        gender: c.gender || "f",
        enabled: true,
      }));
      const next = {
        ...base,
        prompt: data.prompt,
        uc: customUc || base.uc,
        characters: mappedChars,
        useCoords: data.useCoords ?? mappedChars.length > 0,
        ...(typeof data.width === "number" ? { width: Math.round(data.width / 64) * 64 } : {}),
        ...(typeof data.height === "number" ? { height: Math.round(data.height / 64) * 64 } : {}),
      };
      const tabId = activeTab();
      const req = {
        ...formToPayload(next),
        client: { tabId },
      };
      const job = await generationApi.submitJob(req);
      if (job?.id) setJobTab(job.id, tabId);
      pushToast("已沿用生图室参数直接提交生图队列");
    } catch (err) {
      pushToast(`直接生图失败：${(err as Error).message || "未知错误"}`);
    } finally {
      setBusyAction(null);
    }
  };

  const copyText = (text: string, label: string) => {
    void navigator.clipboard.writeText(text).then(() => pushToast(`已复制${label}`));
  };

  return (
    <div className="ag-pcard">
      <div className="ag-pcard-head">
        <div className="ag-pcard-title-row">
          <strong className="ag-pcard-title">{data.title || "提示词方案"}</strong>
          <span className="ag-pcard-tag mode">{modeLabel}</span>
          {(data.layoutTechniques ?? []).map((t, idx) => (
            <span key={idx} className="ag-pcard-tag">
              {t}
            </span>
          ))}
          {data.width && data.height ? (
            <span className="ag-pcard-tag mono">
              {data.width}×{data.height}
            </span>
          ) : (
            <span className="ag-pcard-tag">沿用生图室参数</span>
          )}
          {!data.uc?.trim() ? <span className="ag-pcard-tag">沿用生图室 UC</span> : null}
        </div>
        {data.notes ? <p className="ag-pcard-notes">{data.notes}</p> : null}
      </div>

      {hasVisualLayout || data.asciiLayout ? (
        <div className="ag-pcard-sec">
          <button
            type="button"
            className="ag-pcard-sec-toggle"
            onClick={() => setShowLayout((v) => !v)}
          >
            {showLayout ? <ChevronDown /> : <ChevronRight />}
            <span>构图 / 分镜示意</span>
          </button>
          {showLayout ? (
            hasVisualLayout && data.layoutXml ? (
              <LayoutCanvasView
                xml={data.layoutXml}
                characters={chars}
                mode={data.mode}
                width={data.width}
                height={data.height}
              />
            ) : (
              <pre className="ag-pcard-ascii">{data.asciiLayout}</pre>
            )
          ) : null}
        </div>
      ) : null}

      <div className="ag-pcard-sec">
        <div className="ag-pcard-sec-bar">
          <span>主体 Prompt</span>
          <button
            type="button"
            className="ag-pcard-copy"
            onClick={() => copyText(stripPromptGroups(data.prompt), "主体 Prompt")}
          >
            <Copy /> 复制
          </button>
        </div>
        <div className="ag-pcard-code">
          {parsePromptGroups(data.prompt).map((seg, idx) => {
            if (seg.type === "group") {
              return (
                <span
                  key={idx}
                  className="prompt-group"
                  data-group={seg.name}
                  data-gcolor={String(groupColorIndex(seg.name))}
                >
                  <span className="pg-badge">
                    <span className="pg-label">{seg.name}</span>
                  </span>
                  {seg.body}
                </span>
              );
            }
            if (/^[\s,，§]+$/.test(seg.value)) return null;
            return <span key={idx}>{seg.value}</span>;
          })}
        </div>
      </div>

      {chars.length > 0 ? (
        <div className="ag-pcard-sec">
          <div className="ag-pcard-sec-bar">
            <span>角色槽（{chars.length}）</span>
            <button type="button" className="ag-pcard-copy" onClick={toggleAllChars}>
              {allCharsExpanded ? "全部收起" : "全部展开"}
            </button>
          </div>
          <div className="ag-pcard-chars">
            {chars.map((c, idx) => {
              const g = c.gender || "f";
              const x = typeof c.x === "number" ? c.x.toFixed(2) : "0.50";
              const y = typeof c.y === "number" ? c.y.toFixed(2) : "0.50";
              const isOpen = Boolean(expandedChars[idx]);
              const showSlotUc = Boolean(expandedCharUc[idx]);
              const quoteMatch = /that says\s+"([^"]+)"/i.exec(c.prompt);
              const quote = quoteMatch ? quoteMatch[1].trim() : "";
              return (
                <div key={idx} className={`ag-pcard-char${isOpen ? " is-open" : ""}`}>
                  <div
                    className="ag-pcard-char-head"
                    role="button"
                    tabIndex={0}
                    onClick={() =>
                      setExpandedChars((prev) => ({ ...prev, [idx]: !prev[idx] }))
                    }
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        setExpandedChars((prev) => ({ ...prev, [idx]: !prev[idx] }));
                      }
                    }}
                  >
                    <span className="ag-pcard-char-chev">
                      {isOpen ? <ChevronDown /> : <ChevronRight />}
                    </span>
                    <i className={`ag-lcv-dot g-${g}`}>{idx + 1}</i>
                    <span className={`ag-pcard-gender g-${g}`}>{GENDER_LABELS[g] || g}</span>
                    <span className="ag-pcard-char-label" title={c.label || `角色 ${idx + 1}`}>
                      {c.label || `角色 ${idx + 1}`}
                    </span>
                    {quote && !isOpen ? (
                      <span className="ag-pcard-char-quote" title={quote}>
                        “{quote}”
                      </span>
                    ) : null}
                    <span className="ag-pcard-coord">
                      ({x}, {y})
                    </span>
                    <button
                      type="button"
                      className="ag-pcard-copy"
                      title="复制该槽 Prompt"
                      onClick={(e) => {
                        e.stopPropagation();
                        copyText(c.prompt, c.label || `角色 ${idx + 1}`);
                      }}
                    >
                      <Copy />
                    </button>
                  </div>
                  {isOpen ? (
                    <div className="ag-pcard-char-body">
                      <div className="ag-pcard-char-prompt">{c.prompt}</div>
                      {c.uc ? (
                        <div className="ag-pcard-char-uc-wrap">
                          <button
                            type="button"
                            className="ag-pcard-sec-toggle"
                            onClick={() =>
                              setExpandedCharUc((prev) => ({ ...prev, [idx]: !prev[idx] }))
                            }
                          >
                            {showSlotUc ? <ChevronDown /> : <ChevronRight />}
                            <span>角色 UC</span>
                          </button>
                          {showSlotUc ? <div className="ag-pcard-char-uc">{c.uc}</div> : null}
                        </div>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        </div>
      ) : null}

      {data.uc ? (
        <div className="ag-pcard-sec">
          <button
            type="button"
            className="ag-pcard-sec-toggle"
            onClick={() => setShowUc((v) => !v)}
          >
            {showUc ? <ChevronDown /> : <ChevronRight />}
            <span>全局 UC（负向提示词）</span>
          </button>
          {showUc ? <pre className="ag-pcard-code muted">{data.uc}</pre> : null}
        </div>
      ) : null}

      <div className="ag-pcard-actions">
        <button
          type="button"
          className="mini"
          disabled={busyAction !== null}
          onClick={() => void onReplaceStudio()}
        >
          <ArrowRightLeft />
          <span>{busyAction === "replace" ? "写入中…" : "替换到生图室"}</span>
        </button>
        <button
          type="button"
          className="mini primary"
          disabled={busyAction !== null}
          onClick={() => void onReplaceAndGenerate()}
        >
          <Sparkles />
          <span>{busyAction === "replace_gen" ? "提交中…" : "替换并生图"}</span>
        </button>
        <button
          type="button"
          className="mini"
          disabled={busyAction !== null}
          onClick={() => void onDirectGenerate()}
          title="不覆盖当前生图室表单，直接提交到后台生图队列"
        >
          <Play />
          <span>{busyAction === "direct" ? "提交中…" : "直接生图"}</span>
        </button>
      </div>
    </div>
  );
});
