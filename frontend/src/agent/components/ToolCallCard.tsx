import { memo, useState } from "react";
import {
  Bot,
  Brush,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Compass,
  Eye,
  FileText,
  HelpCircle,
  Images,
  LayoutTemplate,
  ListTodo,
  ShoppingBasket,
  Sparkles,
  Wrench,
} from "lucide-react";
import type { AssistantBlock } from "@/api/agent";
import { useAgentStore } from "@/state/agentStore";
import { useTabs } from "@/state/tabs";
import { ImageLightbox } from "./ImageLightbox";
import { parsePromptCard, PromptCardView } from "./PromptCardView";

type ToolBlock = Extract<AssistantBlock, { type: "tool_use" }>;

const TOOL_LABELS: Record<string, string> = {
  StudioWorkspace: "生图室联动",
  NovelAI: "NovelAI 生图",
  ArtistBasket: "画师串篮子",
  GallerySearch: "本地图库检索",
  MediaDanbooru: "Danbooru / 媒体",
  ReadImage: "读取图片",
  ComicTypeset: "漫画气泡嵌字",
  ReadUserInput: "读取用户输入",
  WritePromptCard: "提示词卡片",
  AskUser: "向你确认",
  TodoList: "任务清单",
  Agent: "子代理任务",
  FixToolCall: "修正调用",
};

function toolIcon(tool: string) {
  switch (tool) {
    case "StudioWorkspace":
      return <Brush />;
    case "NovelAI":
      return <Sparkles />;
    case "ArtistBasket":
      return <ShoppingBasket />;
    case "GallerySearch":
      return <Images />;
    case "MediaDanbooru":
      return <Compass />;
    case "ReadImage":
      return <Eye />;
    case "ComicTypeset":
      return <Images />;
    case "ReadUserInput":
      return <FileText />;
    case "WritePromptCard":
      return <LayoutTemplate />;
    case "AskUser":
      return <HelpCircle />;
    case "TodoList":
      return <ListTodo />;
    case "Agent":
      return <Bot />;
    default:
      return <Wrench />;
  }
}

function summarize(block: ToolBlock): string {
  const inp = block.input || {};
  switch (block.tool) {
    case "StudioWorkspace": {
      const act = String(inp.action || "get");
      if (act === "get") return "读取当前生图室表单";
      if (act === "generate") return "提交生图室任务";
      const parts: string[] = [];
      if (typeof inp.prompt === "string") parts.push("主体词");
      if (typeof inp.uc === "string") parts.push("负面词");
      if (Array.isArray(inp.characters)) parts.push(`${inp.characters.length} 角色卡`);
      return parts.length ? `更新 ${parts.join(" · ")}` : "更新生图参数";
    }
    case "NovelAI": {
      const reuse = String(inp.reuse_job_id || "").trim();
      const n = typeof inp.n_samples === "number" && inp.n_samples > 1 ? ` ×${inp.n_samples}` : "";
      const promptPreview = String(inp.prompt || "").slice(0, 48);
      if (reuse && !promptPreview) {
        const tag = reuse.toLowerCase() === "latest" || reuse.toLowerCase() === "last"
          ? "复用上次参数"
          : `复用任务 ${reuse.slice(0, 8)}`;
        return `${tag}${n}`;
      }
      if (reuse && promptPreview) {
        return `复用微调${n} · ${promptPreview}`;
      }
      return promptPreview ? `${promptPreview}${n}` : `生成图片${n}`;
    }
    case "ArtistBasket":
      return `${String(inp.action || "get")}`;
    case "GallerySearch":
      return String(inp.query || inp.action || "查询图库");
    case "MediaDanbooru":
      return `${String(inp.action || "")} · ${String(inp.query || "")}`.trim();
    case "ReadImage": {
      const src = String(inp.source || "auto");
      const detail =
        String(inp.artwork_id || inp.artist || inp.path || inp.url || inp.blob_hash || "").slice(0, 40);
      return detail ? `${src} · ${detail}` : src;
    }
    case "ComicTypeset": {
      const act = String(inp.action || "");
      if (act === "detect") return "检测漫画对话框";
      if (act === "clean") return "洗白气泡乱码";
      if (act === "grid") return "生成坐标定位网格";
      if (act === "draw_bubbles") {
        const count = Array.isArray(inp.bubbles) ? inp.bubbles.length : 0;
        return count ? `绘制 ${count} 个气泡并嵌字` : "绘制气泡并嵌字";
      }
      if (act === "typeset") {
        const count = Array.isArray(inp.items) ? inp.items.length : 0;
        return count ? `洗白并填入 ${count} 处中文台词` : "洗白并嵌字";
      }
      return act;
    }
    case "ReadUserInput":
      return String(inp.file || "input.txt");
    case "WritePromptCard":
      return String(inp.title || "结构化提示词方案");
    case "Agent":
      return String(inp.description || inp.subagent_type || "执行子任务");
    case "TodoList":
      return String(inp.action || "更新清单");
    default:
      return "";
  }
}

export const ToolCallCard = memo(function ToolCallCard({ block }: { block: ToolBlock }) {
  const [open, setOpen] = useState(
    block.tool === "WritePromptCard" ||
    block.tool === "NovelAI" ||
    block.tool === "ReadImage" ||
    block.tool === "ComicTypeset" ||
    block.tool === "TodoList" ||
    block.status === "error",
  );
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const selectSession = useAgentStore((s) => s.selectSession);
  const activeId = useAgentStore((s) => s.activeId);

  const label = TOOL_LABELS[block.tool] || block.tool;
  const statusText =
    block.status === "pending" || block.status === "running"
      ? "执行中…"
      : block.status === "error"
        ? "失败"
        : "完成";

  const outObj =
    block.output && typeof block.output === "object"
      ? (block.output as Record<string, unknown>)
      : null;

  const novelAiImages =
    (block.tool === "NovelAI" || block.tool === "ReadImage" || block.tool === "ComicTypeset") && Array.isArray(outObj?.images)
      ? (outObj!.images as Array<{ url?: string; width?: number; height?: number }>).filter((i) => i.url)
      : [];

  const todoItems =
    block.tool === "TodoList" && Array.isArray(outObj?.items)
      ? (outObj!.items as Array<{ id?: number; title?: string; status?: string }>)
      : [];

  const childSessionId =
    block.tool === "Agent" && typeof outObj?.child_session_id === "string"
      ? outObj.child_session_id
      : null;

  const studioTabId =
    block.tool === "StudioWorkspace" && typeof outObj?.tabId === "string" ? outObj.tabId : null;

  const promptCard =
    block.tool === "WritePromptCard" ? parsePromptCard(block.output, block.input) : null;

  return (
    <div className={`ag-tool ${block.status}`}>
      <button type="button" className="ag-tool-head" onClick={() => setOpen((v) => !v)}>
        {open ? <ChevronDown /> : <ChevronRight />}
        {toolIcon(block.tool)}
        <span className="ag-tool-name">{label}</span>
        <span className="ag-tool-summary">{summarize(block)}</span>
        <span className="ag-tool-badge">{statusText}</span>
      </button>

      {open ? (
        <div className="ag-tool-body">
          {novelAiImages.length > 0 ? (
            <div className="ag-tool-imgs">
              {novelAiImages.map((img, i) => (
                <button
                  key={i}
                  type="button"
                  className="ag-tool-img"
                  title="点击查看大图"
                  onClick={() => img.url && setPreviewUrl(img.url)}
                >
                  <img src={img.url} alt="" loading="lazy" />
                </button>
              ))}
            </div>
          ) : null}
          {previewUrl ? <ImageLightbox src={previewUrl} onClose={() => setPreviewUrl(null)} /> : null}

          {todoItems.length > 0 ? (
            <div className="ag-todo-list">
              {todoItems.map((it, idx) => {
                const done = it.status === "done" || it.status === "completed";
                return (
                  <div key={it.id ?? idx} className={`ag-todo-item${done ? " done" : ""}`}>
                    <CheckSquare style={{ width: 13, height: 13, flex: "none", marginTop: 2 }} />
                    <span>{it.title}</span>
                  </div>
                );
              })}
            </div>
          ) : null}

          {studioTabId ? (
            <div>
              <button
                type="button"
                className="mini"
                onClick={() => useTabs.getState().activateTab(studioTabId)}
              >
                切换到对应生图室标签
              </button>
            </div>
          ) : null}

          {childSessionId ? (
            <div>
              <button
                type="button"
                className="mini"
                onClick={() => void selectSession(childSessionId, activeId)}
              >
                查看子代理执行记录
              </button>
            </div>
          ) : null}

          {promptCard ? <PromptCardView data={promptCard} /> : null}

          {block.output !== undefined &&
          !promptCard &&
          novelAiImages.length === 0 &&
          todoItems.length === 0 ? (
            <pre className="ag-tool-json">
              {typeof block.output === "string"
                ? block.output
                : JSON.stringify(block.output, null, 2)}
            </pre>
          ) : null}
        </div>
      ) : null}
    </div>
  );
});
