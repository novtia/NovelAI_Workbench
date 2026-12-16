import { useState } from "react";
import {
  ArrowLeftRight,
  BookOpen,
  ChevronDown,
  ChevronRight,
  Copy,
  Layers,
  ShieldAlert,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";
import { pushToast } from "@/state/toast";

export type SystemUpdateCardProps = {
  reason: string;
  text: string;
  addedTools?: string[];
  removedToolNames?: string[];
  /** True when rendered above a user message (pre-turn mode/setting diff). */
  preTurn?: boolean;
};

const REASON_META: Record<
  string,
  { label: string; tone: "mode" | "setting" | "stage" | "skill" | "guardrail" }
> = {
  mode_switch: { label: "中途切换模式", tone: "mode" },
  setting_change: { label: "中途更新设置", tone: "setting" },
  stage_transition: { label: "阶段指令热插拔", tone: "stage" },
  skill_mount: { label: "挂载系统级 Skill", tone: "skill" },
  guardrail: { label: "自动防遗忘护栏", tone: "guardrail" },
  image_review: { label: "出图后验图提醒", tone: "guardrail" },
};

function renderReasonIcon(tone: string) {
  switch (tone) {
    case "mode":
      return <ArrowLeftRight />;
    case "setting":
      return <SlidersHorizontal />;
    case "stage":
      return <Layers />;
    case "skill":
      return <BookOpen />;
    case "guardrail":
      return <ShieldAlert />;
    default:
      return <Sparkles />;
  }
}

function summarizeSystemUpdate(reason: string, text: string): string {
  const trimmed = text.trim();
  if (reason === "skill_mount") {
    const m = trimmed.match(/name="([^"]+)"/) || trimmed.match(/id="([^"]+)"/);
    if (m?.[1]) return m[1];
  }
  if (reason === "stage_transition") {
    const m = trimmed.match(/name="([^"]+)"/);
    if (m?.[1]) {
      const map: Record<string, string> = {
        discovery: "构思与参考检索",
        prompt_and_generate: "写词编排与出图",
        visual_repair: "视觉审图与局部精修",
        typeset: "后期漫画气泡与中文嵌字",
      };
      return map[m[1]] ?? m[1];
    }
  }
  if (reason === "image_review") {
    return "检查手指、肢体、五官与性器官是否畸形";
  }
  if (reason === "mode_switch") {
    const m = trimmed.match(/from="([^"]+)"\s+to="([^"]+)"/);
    if (m?.[1] && m?.[2]) {
      const modeNames: Record<string, string> = {
        default: "默认模式",
        comic: "漫画模式",
        single_panel_comic: "单分镜漫画",
      };
      return `${modeNames[m[1]] ?? m[1]} → ${modeNames[m[2]] ?? m[2]}`;
    }
  }
  if (reason === "setting_change") {
    if (trimmed.includes('mode="post_draw"')) return "气泡模式 → 后期手绘矢量气泡";
    if (trimmed.includes('mode="nai_bubble"')) return "气泡模式 → NAI 生成气泡";
  }
  const firstLine = trimmed
    .split(/\r?\n/)
    .map((l) => l.trim())
    .find((l) => l && !l.startsWith("<") && !l.startsWith("</"));
  if (!firstLine) return "";
  return firstLine.length > 48 ? `${firstLine.slice(0, 48)}…` : firstLine;
}

export function SystemUpdateCard({
  reason,
  text,
  addedTools = [],
  removedToolNames = [],
  preTurn = false,
}: SystemUpdateCardProps) {
  const [open, setOpen] = useState(false);
  const meta = REASON_META[reason] ?? { label: "中途系统指令", tone: "stage" as const };
  const summary = summarizeSystemUpdate(reason, text);

  const copyContent = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (!text.trim()) return;
    void navigator.clipboard.writeText(text).then(() => pushToast("已复制系统指令内容"));
  };

  return (
    <div
      className={`ag-sys-upd tone-${meta.tone}${preTurn ? " pre-turn" : ""}${open ? " open" : ""}`}
      role="region"
      aria-label={`${meta.label}${summary ? `：${summary}` : ""}`}
    >
      <button
        type="button"
        className="ag-sys-upd-head"
        onClick={() => setOpen((v) => !v)}
        title="点击展开或收起中途注入的 system_input 内容"
      >
        <span className="ag-sys-upd-caret">{open ? <ChevronDown /> : <ChevronRight />}</span>
        <span className="ag-sys-upd-icon">{renderReasonIcon(meta.tone)}</span>
        <span className="ag-sys-upd-badge">{meta.label}</span>
        {summary ? <span className="ag-sys-upd-summary">{summary}</span> : null}
        {(addedTools.length > 0 || removedToolNames.length > 0) && (
          <span className="ag-sys-upd-tools">
            {addedTools.map((t) => (
              <span key={`add-${t}`} className="ag-sys-upd-chip add" title={`解锁工具 ${t}`}>
                +{t}
              </span>
            ))}
            {removedToolNames.map((t) => (
              <span key={`rm-${t}`} className="ag-sys-upd-chip rm" title={`收起工具 ${t}`}>
                -{t}
              </span>
            ))}
          </span>
        )}
        <span className="ag-sys-upd-tag">system_input</span>
      </button>

      {open ? (
        <div className="ag-sys-upd-body">
          <div className="ag-sys-upd-bar">
            <span className="ag-sys-upd-bar-hint">
              通过 Gemini Interactions <code>system_input</code> 注入（保留历史前缀缓存）
            </span>
            <button type="button" className="ag-pcard-copy" onClick={copyContent}>
              <Copy />
              复制
            </button>
          </div>
          <pre className="ag-sys-upd-code">{text}</pre>
        </div>
      ) : null}
    </div>
  );
}
