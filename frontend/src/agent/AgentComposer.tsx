import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ClipboardEvent, type DragEvent } from "react";
import { Brain, FileText, FolderKanban, ImagePlus, Loader2, Scissors, Send, Square } from "lucide-react";
import { clearStudioShotDrag, fileFromShotRef, hasStudioShotPayload, readStudioShotDrag } from "@/data";
import { useAgentSharedStore, useAgentStore } from "@/state/agentStore";
import { useAlbumsQuery } from "@/state/queries";
import { useUiStore } from "@/state/uiStore";
import { getThinkingControlSpec, resolveEffortForSpec } from "./thinkingCapabilities";

const AGENT_MODES = [
  { id: "default", label: "默认模式" },
  { id: "comic", label: "漫画模式" },
  { id: "single_panel_comic", label: "单分镜漫画" },
];

function normalizeCreativeMode(raw: string | null | undefined): string {
  const trimmed = (raw || "").trim();
  if (trimmed === "comic" || trimmed === "single_panel_comic") return trimmed;
  return "default";
}

type DraftNsfwCmd =
  | { kind: "none" }
  | { kind: "enable" }
  | { kind: "enable_with_content"; content: string }
  | { kind: "disable" };

function parseDraftNsfwCommand(raw: string): DraftNsfwCmd {
  const trimmed = raw.trim();
  if (!trimmed) return { kind: "none" };
  const lower = trimmed.toLowerCase();
  if (lower === "/normal") return { kind: "disable" };
  if (lower === "/nsfw") return { kind: "enable" };
  if (lower.startsWith("/nsfw") && /\s/.test(trimmed.charAt(5))) {
    const arg = trimmed.slice(5).trim();
    const argLower = arg.toLowerCase();
    if (!arg || argLower === "on" || arg === "开" || arg === "开启") {
      return { kind: "enable" };
    }
    if (argLower === "off" || arg === "关" || arg === "关闭") {
      return { kind: "disable" };
    }
    return { kind: "enable_with_content", content: arg };
  }
  return { kind: "none" };
}

export function AgentComposer() {
  const providers = useAgentSharedStore((s) => s.providers);
  const settings = useAgentSharedStore((s) => s.settings);
  const activeSession = useAgentStore((s) => s.activeSession);
  const activeId = useAgentStore((s) => s.activeId);
  const messages = useAgentStore((s) => s.messages);
  const busy = useAgentSharedStore((s) => (activeId ? Boolean(s.busyBySession[activeId]) : false));
  const compacting = useAgentSharedStore((s) => (activeId ? Boolean(s.compactingBySession[activeId]) : false));
  const draftText = useAgentStore((s) => s.draftText);
  const draftAttachments = useAgentStore((s) => s.draftAttachments);
  const setDraftText = useAgentStore((s) => s.setDraftText);
  const addFileAttachment = useAgentStore((s) => s.addFileAttachment);
  const addBlobAttachment = useAgentStore((s) => s.addBlobAttachment);
  const removeDraftAttachment = useAgentStore((s) => s.removeDraftAttachment);
  const updateModel = useAgentStore((s) => s.updateModel);
  const send = useAgentStore((s) => s.send);
  const cancel = useAgentStore((s) => s.cancel);
  const compactSession = useAgentStore((s) => s.compactSession);

  const canCompact = useMemo(() => {
    if (!activeId || busy || compacting || messages.length === 0) return false;
    let lastCompactIdx = -1;
    for (let i = messages.length - 1; i >= 0; i--) {
      if (messages[i].params?.compaction) {
        lastCompactIdx = i;
        break;
      }
    }
    for (let i = lastCompactIdx + 1; i < messages.length; i++) {
      const m = messages[i];
      if (!m.params?.compaction && (m.role === "user" || m.role === "assistant")) {
        return true;
      }
    }
    return false;
  }, [activeId, busy, compacting, messages]);

  const [dragOver, setDragOver] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    const onFocusReq = () => {
      requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        const end = el.value.length;
        el.setSelectionRange(end, end);
      });
    };
    window.addEventListener("wb:agent-focus-composer", onFocusReq);
    return () => window.removeEventListener("wb:agent-focus-composer", onFocusReq);
  }, []);

  // 自适应高度：随输入内容（含粘贴、清空、撤回）平滑伸缩，无固定高度
  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [draftText]);

  const configuredProviders = providers.filter((p) => p.enabled && p.hasApiKey && p.models.length > 0);
  const currentProviderId =
    activeSession?.providerId || settings?.defaultProviderId || configuredProviders[0]?.id || "";
  const currentProvider = configuredProviders.find((p) => p.id === currentProviderId);
  const currentModel =
    activeSession?.model ||
    settings?.defaultModel ||
    currentProvider?.models[0]?.id ||
    "";
  const currentValue = currentProviderId && currentModel ? `${currentProviderId}::${currentModel}` : "";
  const agentType = normalizeCreativeMode(activeSession?.agentType);

  const { data: allAlbums = [] } = useAlbumsQuery();
  const comicProjects = useMemo(
    () => allAlbums.filter((a) => !a.deleted && a.kind === "comicProject"),
    [allAlbums],
  );
  const rawProjectId = activeSession?.llmParams?.projectId?.trim() || "";
  const currentProject = useMemo(
    () => comicProjects.find((p) => p.id === rawProjectId) || null,
    [comicProjects, rawProjectId],
  );
  const currentProjectId = currentProject ? currentProject.id : "";

  const onProjectChange = (nextProjectId: string) => {
    const cur = activeSession?.llmParams ?? {};
    void updateModel({
      llmParams: {
        ...cur,
        projectId: nextProjectId.trim() ? nextProjectId.trim() : null,
      },
    });
  };

  const thinkingSpec = getThinkingControlSpec(currentProvider, currentModel);
  const thinkingOn = Boolean(activeSession?.llmParams?.thinkingEnabled);
  const currentEffort = resolveEffortForSpec(thinkingSpec, activeSession?.llmParams?.thinkingEffort);

  const onModelChange = (val: string) => {
    const [pid, ...rest] = val.split("::");
    const mid = rest.join("::");
    if (!pid || !mid) return;
    const nextProv = configuredProviders.find((p) => p.id === pid);
    const nextSpec = getThinkingControlSpec(nextProv, mid);
    const cur = activeSession?.llmParams ?? {};
    const nextEffort = resolveEffortForSpec(nextSpec, cur.thinkingEffort);
    const effortChanged = (cur.thinkingEffort || "default") !== nextEffort;
    void updateModel({
      providerId: pid,
      model: mid,
      ...(effortChanged ? { llmParams: { ...cur, thinkingEffort: nextEffort } } : {}),
    });
  };

  const toggleThinking = () => {
    const cur = activeSession?.llmParams ?? {};
    const nextOn = !thinkingOn;
    const nextEffort =
      thinkingSpec.mode === "effort"
        ? resolveEffortForSpec(thinkingSpec, cur.thinkingEffort)
        : cur.thinkingEffort || "default";
    void updateModel({
      llmParams: {
        ...cur,
        thinkingEnabled: nextOn,
        thinkingEffort: nextEffort,
      },
    });
  };

  const onEffortChange = (nextEffort: string) => {
    const cur = activeSession?.llmParams ?? {};
    void updateModel({
      llmParams: {
        ...cur,
        thinkingEnabled: true,
        thinkingEffort: nextEffort,
      },
    });
  };

  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const items = Array.from(e.clipboardData?.items || []);
    for (const item of items) {
      if (item.type.startsWith("image/")) {
        const f = item.getAsFile();
        if (f) void addFileAttachment(f);
      }
    }
  };

  const extractBlobHash = (raw: string | null | undefined): string | null => {
    const text = String(raw || "");
    const m = text.match(/\/blobs\/([a-f0-9]{64})/i);
    return m ? m[1].toLowerCase() : null;
  };

  const extractBlobHashFromDataTransfer = (dt: DataTransfer): string | null => {
    for (const mime of ["text/uri-list", "text/html", "text/plain"]) {
      const hit = extractBlobHash(dt.getData(mime));
      if (hit) return hit;
    }
    return null;
  };

  const canAcceptDrop = (dt: DataTransfer | null) => {
    if (!dt) return false;
    const types = [...dt.types];
    return (
      hasStudioShotPayload(dt) ||
      types.includes("application/x-wb-artworks-blobs") ||
      types.includes("application/x-wb-doc-ref") ||
      types.includes("application/x-wb-album-ref") ||
      types.includes("Files") ||
      types.includes("text/uri-list") ||
      types.includes("text/html")
    );
  };

  const onDragEnter = (e: DragEvent<HTMLDivElement>) => {
    if (!canAcceptDrop(e.dataTransfer)) return;
    e.preventDefault();
    e.stopPropagation();
    useUiStore.getState().hideOverlay();
    setDragOver(true);
  };

  const onDragOver = (e: DragEvent<HTMLDivElement>) => {
    if (!canAcceptDrop(e.dataTransfer)) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = "copy";
    if (!dragOver) setDragOver(true);
  };

  const onDragLeave = (e: DragEvent<HTMLDivElement>) => {
    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
      setDragOver(false);
    }
  };

  const appendDraftRef = (refText: string) => {
    const cur = useAgentStore.getState().draftText || "";
    const sep = cur.trim().length > 0 && !cur.endsWith("\n") && !cur.endsWith(" ") ? "\n" : "";
    setDraftText(`${cur}${sep}${refText} `);
    requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (!el) return;
      el.focus();
      const end = el.value.length;
      el.setSelectionRange(end, end);
    });
  };

  const onDrop = async (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    setDragOver(false);
    useUiStore.getState().hideOverlay();

    // 1) 工作台多选图片批量拖入
    const rawBatchBlobs = e.dataTransfer.getData("application/x-wb-artworks-blobs");
    if (rawBatchBlobs) {
      try {
        const list = JSON.parse(rawBatchBlobs) as Array<{
          id?: string;
          blobHash?: string;
          url?: string;
          name?: string;
        }>;
        if (Array.isArray(list) && list.length > 0) {
          clearStudioShotDrag();
          for (const item of list) {
            const hash = item.blobHash || extractBlobHash(item.url);
            if (hash) {
              void addBlobAttachment(hash);
            } else if (item.url) {
              const file = await fileFromShotRef({
                id: item.id || "",
                blobHash: item.blobHash,
                url: item.url,
                name: item.name,
              });
              if (file) void addFileAttachment(file);
            }
          }
          textareaRef.current?.focus();
          return;
        }
      } catch {
        // fallback below
      }
    }

    // 2) 工作台项目文档拖入
    const rawDocRef = e.dataTransfer.getData("application/x-wb-doc-ref");
    if (rawDocRef) {
      try {
        const doc = JSON.parse(rawDocRef) as {
          id?: string;
          albumId?: string;
          name?: string;
          path?: string;
        };
        if (doc?.id) {
          const loc = doc.path ? `${doc.path}/${doc.name || "文档"}` : doc.name || "文档";
          appendDraftRef(`[项目文档: ${loc} (doc_id: ${doc.id}, album_id: ${doc.albumId || ""})]`);
          return;
        }
      } catch {
        // fallback below
      }
    }

    // 3) 工作台目录 / 漫画项目拖入
    const rawAlbumRef = e.dataTransfer.getData("application/x-wb-album-ref");
    if (rawAlbumRef) {
      try {
        const folder = JSON.parse(rawAlbumRef) as {
          id?: string;
          name?: string;
          path?: string;
          kind?: string;
        };
        if (folder?.id) {
          const label = folder.kind === "comicProject" ? "漫画项目" : "图库目录";
          appendDraftRef(`[${label}: ${folder.path || folder.name || "目录"} (album_id: ${folder.id})]`);
          return;
        }
      } catch {
        // fallback below
      }
    }

    const shot = readStudioShotDrag(e.dataTransfer);
    clearStudioShotDrag();
    if (shot) {
      const hash = shot.blobHash || extractBlobHash(shot.url);
      if (hash) {
        void addBlobAttachment(hash);
      } else if (shot.url) {
        const file = await fileFromShotRef(shot);
        if (file) void addFileAttachment(file);
      }
      textareaRef.current?.focus();
      return;
    }
    const blobFromDrag = extractBlobHashFromDataTransfer(e.dataTransfer);
    if (blobFromDrag) {
      void addBlobAttachment(blobFromDrag);
      textareaRef.current?.focus();
      return;
    }
    const files = Array.from(e.dataTransfer.files || []).filter((f) => f.type.startsWith("image/"));
    for (const f of files) void addFileAttachment(f);
    if (files.length) textareaRef.current?.focus();
  };

  const draftNsfwCmd = useMemo(() => parseDraftNsfwCommand(draftText), [draftText]);
  const sessionNsfwOn = Boolean(activeSession?.llmParams?.nsfwInputMode);
  const effectiveNsfwOn =
    draftNsfwCmd.kind === "enable" ||
    draftNsfwCmd.kind === "enable_with_content" ||
    (sessionNsfwOn && draftNsfwCmd.kind !== "disable");
  const isDraftEnablingNsfw =
    !sessionNsfwOn &&
    (draftNsfwCmd.kind === "enable" || draftNsfwCmd.kind === "enable_with_content");
  const isDraftDisablingNsfw = draftNsfwCmd.kind === "disable";

  const lockNsfwModeNow = () => {
    if (!activeSession) return;
    const nextText = draftNsfwCmd.kind === "enable_with_content" ? draftNsfwCmd.content : "";
    setDraftText(nextText);
    void updateModel({
      llmParams: { ...(activeSession.llmParams || {}), nsfwInputMode: true },
    });
    textareaRef.current?.focus();
  };

  const exitNsfwMode = () => {
    if (sessionNsfwOn && activeSession) {
      void updateModel({
        llmParams: { ...(activeSession.llmParams || {}), nsfwInputMode: false },
      });
    }
    if (draftNsfwCmd.kind === "enable_with_content") {
      setDraftText(draftNsfwCmd.content);
    } else if (draftNsfwCmd.kind === "enable") {
      setDraftText("");
    }
    textareaRef.current?.focus();
  };

  return (
    <div
      className={`ag-composer${dragOver ? " drag-over" : ""}`}
      onDragEnter={onDragEnter}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={(e) => void onDrop(e)}
    >
      <input
        ref={fileRef}
        type="file"
        hidden
        multiple
        accept="image/png,image/jpeg,image/webp,image/gif"
        onChange={(e) => {
          for (const f of Array.from(e.target.files || [])) void addFileAttachment(f);
          e.target.value = "";
        }}
      />

      {draftAttachments.length > 0 ? (
        <div className="ag-att-row">
          {draftAttachments.map((att) => (
            <div key={att.id} className="ag-att-thumb">
              <img src={att.url} alt="" />
              <button
                type="button"
                className="ag-att-rm"
                title="移除附件"
                onClick={() => removeDraftAttachment(att.id)}
              >
                ×
              </button>
            </div>
          ))}
        </div>
      ) : null}

      <div className={`ag-input-box${effectiveNsfwOn ? " is-nsfw" : ""}`}>
        {effectiveNsfwOn ? (
          <div className="ag-nsfw-banner" role="status" aria-live="polite">
            <span className="ag-nsfw-dot" aria-hidden="true" />
            <FileText className="ag-nsfw-ico" />
            <span className="ag-nsfw-pill">/NSFW</span>
            <span className="ag-nsfw-desc">
              {isDraftEnablingNsfw
                ? draftNsfwCmd.kind === "enable_with_content"
                  ? "文件阅读模式已识别 · 发送即启用并通过 input.txt 读取"
                  : "文件阅读模式已识别 · 发送后开启 input.txt 读取"
                : "文件阅读模式已开启 · 输入将通过 input.txt 传给模型"}
            </span>
            <div className="ag-nsfw-ops">
              {isDraftEnablingNsfw && activeSession ? (
                <button
                  type="button"
                  className="ag-nsfw-act"
                  title="立即开启会话 /NSFW 模式并去掉前缀"
                  onClick={lockNsfwModeNow}
                >
                  锁定
                </button>
              ) : null}
              <button
                type="button"
                className="ag-nsfw-act"
                title={sessionNsfwOn ? "退出 /NSFW 文件阅读模式" : "取消 /NSFW 前缀"}
                onClick={exitNsfwMode}
              >
                {sessionNsfwOn ? "退出" : "取消"}
              </button>
            </div>
          </div>
        ) : isDraftDisablingNsfw ? (
          <div className="ag-nsfw-banner is-exit" role="status" aria-live="polite">
            <span className="ag-nsfw-pill">/normal</span>
            <span className="ag-nsfw-desc">发送后将退出 /NSFW 模式，恢复普通直接对话</span>
          </div>
        ) : null}

        <textarea
          ref={textareaRef}
          rows={1}
          className="ag-textarea"
          placeholder={
            activeId && busy
              ? "智能体正在执行中…"
              : effectiveNsfwOn
                ? "当前为 /NSFW 文件阅读模式，输入将通过 input.txt 传给模型… (Enter 发送)"
                : "输入创作想法、改词指令或拖入参考图… (Enter 发送，Shift+Enter 换行)"
          }
          value={draftText}
          onChange={(e) => setDraftText(e.target.value)}
          onPaste={onPaste}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              if (!busy) void send();
            }
          }}
        />

        <div className="ag-composer-bar">
          <select
            className="ag-select ag-model-select"
            value={currentValue}
            onChange={(e) => onModelChange(e.target.value)}
            title="选择对话模型"
          >
            {configuredProviders.length === 0 ? (
              <option value="">请先在设置配置模型</option>
            ) : (
              configuredProviders.map((p) => (
                <optgroup key={p.id} label={p.name}>
                  {p.models.map((m) => (
                    <option key={`${p.id}::${m.id}`} value={`${p.id}::${m.id}`}>
                      {m.name || m.id}
                    </option>
                  ))}
                </optgroup>
              ))
            )}
          </select>

          <select
            className="ag-select ag-mode-select"
            value={agentType}
            onChange={(e) => void updateModel({ agentType: e.target.value })}
            title="切换创作模式"
          >
            {AGENT_MODES.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </select>

          <div
            className={`ag-project-group${currentProject ? " active" : ""}`}
            title={
              currentProject
                ? `当前已锁定漫画项目「${currentProject.name}」：项目管理与归档写入工具仅限该项目内操作`
                : "选择要锁定的漫画项目（选「无项目」则不限制工具操作范围）"
            }
          >
            <FolderKanban className="ag-project-ico" aria-hidden="true" />
            <select
              className="ag-project-select"
              value={currentProjectId}
              onChange={(e) => onProjectChange(e.target.value)}
              aria-label="选择漫画项目"
            >
              <option value="">无项目</option>
              {comicProjects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
          </div>

          {effectiveNsfwOn ? (
            <button
              type="button"
              className="mini ag-nsfw-chip"
              title={
                sessionNsfwOn
                  ? "已开启 /NSFW 文件阅读模式（点击退出）"
                  : "已识别 /NSFW 指令（点击取消）"
              }
              onClick={exitNsfwMode}
            >
              /NSFW ×
            </button>
          ) : null}

          {thinkingSpec.mode !== "none" ? (
            <div className={`ag-think-group${thinkingOn ? " active" : ""}`}>
              <button
                type="button"
                className="ag-think-btn"
                title={
                  thinkingOn
                    ? `关闭深度思考（${thinkingSpec.fieldHint}）`
                    : `开启深度思考（${thinkingSpec.fieldHint}）`
                }
                onClick={toggleThinking}
              >
                <Brain />
                {thinkingSpec.mode === "toggle" || !thinkingOn ? <span>思考</span> : null}
              </button>
              {thinkingSpec.mode === "effort" && thinkingOn ? (
                <select
                  className="ag-effort-select"
                  value={currentEffort}
                  onChange={(e) => onEffortChange(e.target.value)}
                  title={`思考强度（${thinkingSpec.fieldHint}）`}
                >
                  {thinkingSpec.options.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              ) : null}
            </div>
          ) : null}

          <div className="ag-composer-right">
            <button
              type="button"
              className={`ag-icon-btn${compacting ? " is-busy" : ""}`}
              title={compacting ? "正在压缩上下文并开启新窗口…" : "压缩上下文并开启新窗口"}
              disabled={!canCompact}
              onClick={() => void compactSession()}
            >
              {compacting ? <Loader2 className="ag-spin" /> : <Scissors />}
            </button>

            <button
              type="button"
              className="ag-icon-btn"
              title="添加参考图（也支持粘贴或从生图历史、图库、媒体等界面拖入）"
              onClick={() => fileRef.current?.click()}
            >
              <ImagePlus />
            </button>

            {busy ? (
              <button
                type="button"
                className="ag-send-btn"
                title="停止生成"
                onClick={() => void cancel()}
              >
                <Square />
              </button>
            ) : (
              <button
                type="button"
                className="ag-send-btn"
                title="发送"
                disabled={!draftText.trim() && draftAttachments.length === 0}
                onClick={() => void send()}
              >
                <Send />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
