import { memo, useEffect, useMemo, useState } from "react";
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
  Layers,
  LayoutTemplate,
  ListTodo,
  MessageSquareText,
  ShoppingBasket,
  Sparkles,
  Wrench,
} from "lucide-react";
import type { AssistantBlock } from "@/api/agent";
import { parseComicBubblesProject, type ComicBubblesProject } from "@/api/comic";
import { useAgentStore } from "@/state/agentStore";
import { openBubbleEditorInGallery } from "@/state/bubbleEditorStore";
import { useTabs } from "@/state/tabs";
import { ImageLightbox } from "./ImageLightbox";
import { parsePromptCard, PromptCardView } from "./PromptCardView";

type ToolBlock = Extract<AssistantBlock, { type: "tool_use" }>;

const TOOL_LABELS: Record<string, string> = {
  StudioWorkspace: "生图室联动",
  NovelAI: "NovelAI 生图",
  NovelAIInpaint: "NovelAI 局部重绘",
  ArtistBasket: "画师串篮子",
  GallerySearch: "本地图库检索",
  MediaDanbooru: "Danbooru / 媒体",
  ReadImage: "读取图片",
  ComicTypeset: "漫画气泡嵌字",
  ImageOverlay: "图像遮盖合成",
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
    case "NovelAIInpaint":
      return <Brush />;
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
    case "ImageOverlay":
      return <Layers />;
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

const AUTO_OPEN_TOOLS = new Set([
  "WritePromptCard",
  "NovelAI",
  "NovelAIInpaint",
  "ReadImage",
  "ComicTypeset",
  "ImageOverlay",
  "TodoList",
]);

function summarize(
  tool: string,
  inp: Record<string, unknown>,
  outObj: Record<string, unknown> | null,
): string {
  switch (tool) {
    case "StudioWorkspace": {
      const act = String(inp.action || outObj?.action || "get");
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
    case "NovelAIInpaint": {
      const act = String(inp.action || outObj?.action || "inpaint");
      if (act === "grid") return "生成坐标定位网格";
      const regionCount = Array.isArray(inp.regions)
        ? inp.regions.length
        : typeof outObj?.regionCount === "number"
          ? outObj.regionCount
          : 0;
      const strength =
        typeof inp.inpaint_strength === "number"
          ? inp.inpaint_strength
          : typeof outObj?.inpaintStrength === "number"
            ? outObj.inpaintStrength
            : null;
      const parts: string[] = [];
      if (regionCount > 0) parts.push(`${regionCount} 处遮罩区域`);
      if (strength !== null) parts.push(`幅度 ${strength}`);
      return parts.length ? parts.join(" · ") : "局部重绘";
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
      const act = String(inp.action || outObj?.action || "");
      if (act === "detect") return "检测漫画对话框";
      if (act === "clean") return "洗白气泡乱码";
      if (act === "grid") return "生成坐标定位网格";
      if (act === "draw_bubbles") {
        const count = Array.isArray(inp.bubbles)
          ? inp.bubbles.length
          : typeof outObj?.drawn_count === "number"
            ? outObj.drawn_count
            : 0;
        return count ? `绘制 ${count} 个气泡并嵌字` : "绘制气泡并嵌字";
      }
      if (act === "typeset") {
        const count = Array.isArray(inp.items) ? inp.items.length : 0;
        return count ? `洗白并填入 ${count} 处中文台词` : "洗白并嵌字";
      }
      return act;
    }
    case "ImageOverlay": {
      const act = String(inp.action || outObj?.action || "composite");
      if (act === "grid") return "生成坐标定位网格";
      const count = Array.isArray(inp.patches)
        ? inp.patches.length
        : typeof outObj?.patchCount === "number"
          ? outObj.patchCount
          : 0;
      const rawScale =
        typeof inp.canvas_scale === "number"
          ? inp.canvas_scale
          : typeof outObj?.canvasScale === "number"
            ? outObj.canvasScale
            : 1;
      const scale = rawScale > 1 ? ` · ${rawScale}x` : "";
      return count ? `遮盖合成 ${count} 张贴图${scale}` : `图像遮盖合成${scale}`;
    }
    case "ReadUserInput":
      return String(inp.file || "input.txt");
    case "WritePromptCard":
      return String(inp.title || outObj?.title || "结构化提示词方案");
    case "Agent":
      return String(inp.description || inp.subagent_type || "执行子任务");
    case "TodoList":
      return String(inp.action || "更新清单");
    default:
      return "";
  }
}

export const ToolCallCard = memo(function ToolCallCard({ block }: { block: ToolBlock }) {
  const outObj =
    block.output && typeof block.output === "object"
      ? (block.output as Record<string, unknown>)
      : null;

  const amendedTool =
    block.tool === "FixToolCall" && typeof outObj?.amended_tool === "string" && outObj.amended_tool
      ? outObj.amended_tool
      : null;
  const effectiveTool = amendedTool ?? block.tool;
  const effectiveInput =
    amendedTool && block.input?.set && typeof block.input.set === "object" && !Array.isArray(block.input.set)
      ? (block.input.set as Record<string, unknown>)
      : block.input || {};

  const [open, setOpen] = useState(
    AUTO_OPEN_TOOLS.has(effectiveTool) || block.status === "error",
  );
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [editedBubbles, setEditedBubbles] = useState<ComicBubblesProject | null>(null);
  const [editedImageUrl, setEditedImageUrl] = useState<string | null>(null);
  const selectSession = useAgentStore((s) => s.selectSession);
  const activeId = useAgentStore((s) => s.activeId);

  const comicBubblesProject = useMemo<ComicBubblesProject | null>(() => {
    if (effectiveTool !== "ComicTypeset" || block.status === "error") return null;
    const act = String(effectiveInput.action || outObj?.action || "");
    if (act !== "draw_bubbles") return null;
    const fromOut = parseComicBubblesProject(outObj?.comicBubbles);
    if (fromOut) return fromOut;
    return parseComicBubblesProject({
      sourceBlobHash: outObj?.sourceBlobHash ?? effectiveInput.blob_hash,
      font: effectiveInput.font,
      bubbles: effectiveInput.bubbles,
    });
  }, [effectiveTool, block.status, effectiveInput, outObj]);

  const savedAlbumId =
    typeof outObj?.savedAlbumId === "string" && outObj.savedAlbumId
      ? outObj.savedAlbumId
      : typeof effectiveInput.save_to_album_id === "string" && effectiveInput.save_to_album_id
        ? effectiveInput.save_to_album_id
        : undefined;
  const savedArtworkId =
    typeof outObj?.savedArtworkId === "string" && outObj.savedArtworkId
      ? outObj.savedArtworkId
      : undefined;

  useEffect(() => {
    if (amendedTool && AUTO_OPEN_TOOLS.has(amendedTool)) {
      setOpen(true);
    }
  }, [amendedTool]);

  const label = TOOL_LABELS[effectiveTool] || effectiveTool;
  const statusText =
    block.status === "pending" || block.status === "running"
      ? "执行中…"
      : block.status === "error"
        ? "失败"
        : "完成";

  const novelAiImages =
    (effectiveTool === "NovelAI" ||
      effectiveTool === "NovelAIInpaint" ||
      effectiveTool === "ReadImage" ||
      effectiveTool === "ComicTypeset" ||
      effectiveTool === "ImageOverlay") &&
    Array.isArray(outObj?.images)
      ? (
          outObj!.images as Array<{
            url?: string;
            width?: number;
            height?: number;
            label?: string;
          }>
        ).filter((i) => i.url)
      : [];

  const todoItems =
    effectiveTool === "TodoList" && Array.isArray(outObj?.items)
      ? (outObj!.items as Array<{ id?: number; title?: string; status?: string }>)
      : [];

  const childSessionId =
    effectiveTool === "Agent" && typeof outObj?.child_session_id === "string"
      ? outObj.child_session_id
      : null;

  const studioTabId =
    effectiveTool === "StudioWorkspace" && typeof outObj?.tabId === "string" ? outObj.tabId : null;

  const promptCard =
    effectiveTool === "WritePromptCard" ? parsePromptCard(block.output, effectiveInput) : null;

  return (
    <div className={`ag-tool ${block.status}`}>
      <button type="button" className="ag-tool-head" onClick={() => setOpen((v) => !v)}>
        {open ? <ChevronDown /> : <ChevronRight />}
        {toolIcon(effectiveTool)}
        <span className="ag-tool-name">{label}</span>
        <span className="ag-tool-summary">{summarize(effectiveTool, effectiveInput, outObj)}</span>
        <span className="ag-tool-badge">{statusText}</span>
      </button>

      {open ? (
        <div className="ag-tool-body">
          {novelAiImages.length > 0 ? (
            <div className="ag-tool-imgs">
              {novelAiImages.map((img, i) => {
                const displayUrl = i === 0 && editedImageUrl ? editedImageUrl : img.url;
                return (
                  <button
                    key={i}
                    type="button"
                    className="ag-tool-img"
                    style={{ position: "relative" }}
                    title={img.label ? `${img.label} · 点击查看大图` : "点击查看大图"}
                    onClick={() => displayUrl && setPreviewUrl(displayUrl)}
                  >
                    <img src={displayUrl} alt={img.label || ""} loading="lazy" />
                    {img.label ? (
                      <span
                        style={{
                          position: "absolute",
                          left: 4,
                          bottom: 4,
                          padding: "1px 5px",
                          borderRadius: 2,
                          fontSize: 10,
                          lineHeight: 1.4,
                          background: "rgba(18, 16, 14, 0.78)",
                          color: "#f5efe6",
                          pointerEvents: "none",
                        }}
                      >
                        {img.label}
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>
          ) : null}
          {previewUrl ? <ImageLightbox src={previewUrl} onClose={() => setPreviewUrl(null)} /> : null}

          {comicBubblesProject ? (
            <div style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 6 }}>
              <button
                type="button"
                className="mini"
                style={{ display: "inline-flex", alignItems: "center", gap: 5 }}
                onClick={() =>
                  openBubbleEditorInGallery({
                    project: editedBubbles ?? comicBubblesProject,
                    previewUrl: editedImageUrl ?? novelAiImages[0]?.url,
                    albumId: savedAlbumId,
                    artworkId: savedArtworkId,
                    onSaved: (res) => {
                      setEditedBubbles(res.comicBubbles);
                      if (res.url) setEditedImageUrl(res.url);
                    },
                  })
                }
              >
                <MessageSquareText style={{ width: 13, height: 13 }} />
                在图库中二次编辑气泡
              </button>
            </div>
          ) : null}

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
