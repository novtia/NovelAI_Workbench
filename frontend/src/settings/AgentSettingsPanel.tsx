import { useEffect, useMemo, useRef, useState } from "react";
import {
  Bot,
  Brain,
  Check,
  Copy,
  Cpu,
  Eye,
  EyeOff,
  FileText,
  Image as ImageIcon,
  KeyRound,
  Layers,
  ListTodo,
  Lock,
  MessageSquareText,
  Palette,
  Plus,
  RefreshCw,
  Search,
  Server,
  SlidersHorizontal,
  Sparkles,
  Trash2,
  Upload,
  Wand2,
  Wrench,
  X,
  type LucideIcon,
} from "lucide-react";
import {
  agentApi,
  type AgentSettings,
  type AgentToolSpecDto,
  type CustomAgent,
  type ModelServiceModel,
  type PublicModelProvider,
  type RemoteModelInfo,
  type ToolCustomConfig,
} from "@/api/agent";
import { useAgentSharedStore } from "@/state/agentStore";
import { confirmDialog } from "@/state/confirm";
import { pushToast } from "@/state/toast";
import { AgentToolDetailView, isToolCustomized, summarizeToolCustomization } from "./AgentToolDetailView";
import { AgentSkillsTab } from "./AgentSkillsTab";
import { Card, Switch } from "./controls";
import { RemoteModelsModal } from "./RemoteModelsModal";
import {
  composeVertexEndpoint,
  endpointWithVertexServiceAccountProject,
  isVertexSdk,
  looksLikeVertexServiceAccountDraft,
  parseVertexEndpoint,
  parseVertexServiceAccount,
  SDK_DEFAULT_ENDPOINTS,
  VERTEX_LOCATIONS,
  VERTEX_PAYGO_MODES,
  VERTEX_SAFETY_LEVELS,
} from "./vertexHelpers";

const SDK_OPTIONS = [
  { value: "openai", label: "OpenAI 兼容 (Chat Completions)", short: "OpenAI" },
  { value: "openai-responses", label: "OpenAI Responses API", short: "Responses" },
  { value: "claude", label: "Anthropic Claude", short: "Claude" },
  { value: "gemini", label: "Google Gemini (AI Studio)", short: "Gemini" },
  { value: "gemini-interactions", label: "Google Gemini Interactions (v1beta)", short: "Gemini 4" },
  { value: "vertex", label: "Google Vertex AI", short: "Vertex AI" },
  { value: "grok", label: "xAI Grok", short: "Grok" },
];

function sdkShortLabel(sdk: string): string {
  return SDK_OPTIONS.find((o) => o.value === sdk)?.short ?? sdk;
}

const TOGGLEABLE_CAPS: Array<{ key: string; label: string; icon: LucideIcon; title: string }> = [
  { key: "vision", label: "视觉", icon: Eye, title: "支持图片输入 / 视觉理解" },
  { key: "reasoning", label: "推理", icon: Brain, title: "支持深度思考 / 推理链" },
  { key: "tools", label: "工具", icon: Wrench, title: "支持函数与工作台工具调用" },
];

const EXTRA_CAP_LABELS: Record<string, string> = {
  web: "联网",
  image: "生图",
};

function formatCtxWindow(n?: number | null): string {
  if (!n || n <= 0) return "";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n % 1_000_000 === 0 ? 0 : 1)}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}K`;
  return String(n);
}

type ToolMeta = {
  title: string;
  summary: string;
  category: "工作台" | "生图" | "漫画" | "交互" | "核心";
  icon: LucideIcon;
};

const TOOL_META: Record<string, ToolMeta> = {
  Agent: {
    title: "子代理派发",
    summary: "将复杂任务拆分并委派给专用子代理独立执行。",
    category: "核心",
    icon: Bot,
  },
  AskUser: {
    title: "向用户提问",
    summary: "在需求不明确或需要决策时，弹出选项卡片向你确认。",
    category: "交互",
    icon: MessageSquareText,
  },
  ArtistBasket: {
    title: "画师串篮子",
    summary: "读取、批量添加、移除或清空工作台左下角的画师串篮子。",
    category: "工作台",
    icon: Palette,
  },
  FixToolCall: {
    title: "工具调用纠错",
    summary: "自动修正模型产生的格式异常或参数错误的工具调用。",
    category: "核心",
    icon: Wrench,
  },
  GallerySearch: {
    title: "图库画师检索",
    summary: "按画师名称、标签或画风检索本地画师图库与样图。",
    category: "工作台",
    icon: Search,
  },
  MediaDanbooru: {
    title: "Danbooru 标签查询",
    summary: "查询 Danbooru 标签补全、词条释义与关联参考图。",
    category: "工作台",
    icon: Layers,
  },
  NovelAI: {
    title: "NovelAI 生图",
    summary: "直接调用本地生图引擎发起绘图任务并返回结果。",
    category: "生图",
    icon: Sparkles,
  },
  NovelAIInpaint: {
    title: "NovelAI 局部重绘",
    summary: "基于归一化坐标区域（矩形/椭圆/多边形）生成蒙版并调用 NovelAI 原生 Inpainting 局部修补画面。",
    category: "生图",
    icon: Wand2,
  },
  WritePromptCard: {
    title: "提示词卡片",
    summary: "生成结构化的正面/负面提示词卡片，支持一键复制或导入生图室。",
    category: "生图",
    icon: Wand2,
  },
  ReadImage: {
    title: "图像视觉读取",
    summary: "读取图库、收藏夹或用户上传的图片内容供多模态模型分析。",
    category: "工作台",
    icon: ImageIcon,
  },
  ComicTypeset: {
    title: "漫画气泡嵌字",
    summary: "本地检测漫画气泡、一键洗白乱码、矢量绘制气泡并自适应中文嵌字。",
    category: "漫画",
    icon: MessageSquareText,
  },
  ImageOverlay: {
    title: "图像遮盖合成",
    summary: "按归一化坐标将高清单图精准遮盖合成到底图或漫画分镜格上。",
    category: "漫画",
    icon: Layers,
  },
  GalleryProject: {
    title: "漫画项目管理",
    summary: "创建与管理图库漫画项目、多级章节目录、脚本/分镜/角色文档与页面归档排序。",
    category: "漫画",
    icon: Layers,
  },
  ReadUserInput: {
    title: "读取长文本附件",
    summary: "读取用户粘贴的超长文本或本地输入附件内容。",
    category: "核心",
    icon: FileText,
  },
  ReadSkill: {
    title: "读取本地技能",
    summary: "按需渐进式加载本地 Skills 目录中的 SKILL.md 主指令与附属参考文档。",
    category: "核心",
    icon: Sparkles,
  },
  StudioWorkspace: {
    title: "生图室联动",
    summary: "读取或回填生图室当前的提示词、分辨率与采样参数。",
    category: "生图",
    icon: SlidersHorizontal,
  },
  TodoList: {
    title: "任务清单规划",
    summary: "在多步骤任务中自动维护执行步骤与完成进度。",
    category: "交互",
    icon: ListTodo,
  },
};

function cleanFallbackDescription(raw: string): string {
  const plain = raw
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/——[\s\S]*$/g, "")
    .replace(/\s+/g, " ")
    .trim();
  if (plain.length <= 72) return plain || "内置智能体工具。";
  return `${plain.slice(0, 70).trim()}…`;
}

type AgentTab = "providers" | "chat" | "tools" | "skills" | "agents";
type VertexAuthMode = "key" | "json";

export function AgentSettingsPanel() {
  const [tab, setTab] = useState<AgentTab>("providers");

  const [providers, setProviders] = useState<PublicModelProvider[]>([]);
  const [selectedId, setSelectedId] = useState<string>("");
  const [creatingNew, setCreatingNew] = useState(false);
  const [settings, setSettings] = useState<AgentSettings | null>(null);
  const [savedSettings, setSavedSettings] = useState<AgentSettings | null>(null);
  const [tools, setTools] = useState<AgentToolSpecDto[]>([]);
  const [selectedToolName, setSelectedToolName] = useState<string | null>(null);
  const [customAgents, setCustomAgents] = useState<CustomAgent[]>([]);

  const [name, setName] = useState("");
  const [sdk, setSdk] = useState("openai");
  const [endpoint, setEndpoint] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [clearSavedKey, setClearSavedKey] = useState(false);
  const [enabled, setEnabled] = useState(true);
  const [safetyThreshold, setSafetyThreshold] = useState("");
  const [paygo, setPaygo] = useState("");
  const [vertexAuthMode, setVertexAuthMode] = useState<VertexAuthMode>("key");
  const [vertexJsonPaste, setVertexJsonPaste] = useState("");
  const [vertexJsonError, setVertexJsonError] = useState("");
  const [vertexImportedEmail, setVertexImportedEmail] = useState("");
  const [models, setModels] = useState<ModelServiceModel[]>([]);
  const [newModelId, setNewModelId] = useState("");
  const [modelQuery, setModelQuery] = useState("");
  const [fetching, setFetching] = useState(false);
  const [savingProv, setSavingProv] = useState(false);
  const [remoteModalOpen, setRemoteModalOpen] = useState(false);
  const [remoteModels, setRemoteModels] = useState<RemoteModelInfo[]>([]);
  const [remoteError, setRemoteError] = useState("");
  const saFileRef = useRef<HTMLInputElement>(null);

  const existingModelIds = useMemo(() => new Set(models.map((m) => m.id)), [models]);

  const [newAgentName, setNewAgentName] = useState("");
  const [newAgentDesc, setNewAgentDesc] = useState("");
  const [newAgentPrompt, setNewAgentPrompt] = useState("");

  const selectProvider = (p: PublicModelProvider) => {
    setCreatingNew(false);
    setSelectedId(p.id);
    setName(p.name);
    setSdk(p.sdk);
    setEndpoint(p.endpoint);
    setApiKey("");
    setShowKey(false);
    setClearSavedKey(false);
    setEnabled(p.enabled);
    setSafetyThreshold(p.safetyThreshold ?? "");
    setPaygo(p.paygo ?? "");
    setVertexAuthMode(p.keyKind === "service_account" ? "json" : "key");
    setVertexJsonPaste("");
    setVertexJsonError("");
    setVertexImportedEmail(p.serviceAccountEmail ?? "");
    setModels(p.models || []);
    setModelQuery("");
  };

  const refreshAll = async () => {
    try {
      const [provs, st, tls, ags] = await Promise.all([
        agentApi.listProviders(),
        agentApi.getSettings(),
        agentApi.listTools(),
        agentApi.listAgents(),
      ]);
      setProviders(provs);
      setSettings(st);
      setSavedSettings(st);
      setTools(tls);
      setCustomAgents(ags.customAgents);
      if (!selectedId && !creatingNew && provs.length > 0) {
        selectProvider(provs[0]);
      } else if (selectedId) {
        const cur = provs.find((p) => p.id === selectedId);
        if (cur) selectProvider(cur);
      }
      await useAgentSharedStore.getState().refreshProviders();
      await useAgentSharedStore.getState().refreshSettings();
    } catch (e) {
      pushToast(`读取智能体配置失败：${(e as Error).message}`, "error");
    }
  };

  useEffect(() => {
    void refreshAll();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const selectedProvider = providers.find((p) => p.id === selectedId) || null;
  const vertexMode = isVertexSdk(sdk);
  const parsedVertex = parseVertexEndpoint(endpoint);

  const stats = useMemo(() => {
    const readyProviders = providers.filter((p) => p.enabled && p.hasApiKey).length;
    const enabledProviders = providers.filter((p) => p.enabled).length;
    const totalModels = providers.reduce((sum, p) => sum + (p.models?.length ?? 0), 0);
    const enabledTools = tools.filter((t) => !t.disabled).length;
    return {
      readyProviders,
      enabledProviders,
      totalProviders: providers.length,
      totalModels,
      enabledTools,
      totalTools: tools.length,
      customAgents: customAgents.length,
    };
  }, [providers, tools, customAgents]);

  const chatDirty = useMemo(() => {
    if (!settings || !savedSettings) return false;
    return (
      settings.historyTurns !== savedSettings.historyTurns ||
      settings.maxRetries !== savedSettings.maxRetries ||
      settings.quickProviderId !== savedSettings.quickProviderId ||
      settings.quickModel !== savedSettings.quickModel ||
      settings.systemPrompt !== savedSettings.systemPrompt ||
      Boolean(settings.defaultParams?.thinkingEnabled) !==
        Boolean(savedSettings.defaultParams?.thinkingEnabled)
    );
  }, [settings, savedSettings]);

  const configuredProviders = useMemo(
    () => providers.filter((p) => p.enabled && p.hasApiKey && p.models.length > 0),
    [providers],
  );

  const handleSdkChange = (nextSdk: string) => {
    const prevDefault = SDK_DEFAULT_ENDPOINTS[sdk];
    const nextDefault = SDK_DEFAULT_ENDPOINTS[nextSdk];
    setSdk(nextSdk);
    const trimmed = endpoint.trim();
    const isKnownDefault =
      !trimmed ||
      trimmed === prevDefault ||
      Object.values(SDK_DEFAULT_ENDPOINTS).includes(trimmed);
    if (nextDefault && (isKnownDefault || (isVertexSdk(nextSdk) && !trimmed.includes("aiplatform")))) {
      setEndpoint(nextDefault);
    }
    setVertexJsonError("");
  };

  const commitVertexServiceAccount = (text: string) => {
    const res = parseVertexServiceAccount(text);
    if (!res.ok) {
      setVertexJsonError(res.error);
      return false;
    }
    setVertexJsonError("");
    setVertexJsonPaste("");
    setVertexAuthMode("json");
    setVertexImportedEmail(res.clientEmail);
    setClearSavedKey(false);
    setApiKey(res.json);
    setEndpoint((prev) => endpointWithVertexServiceAccountProject(prev, res.projectId));
    pushToast(`已解析服务账号 ${res.clientEmail}（点击保存生效）`);
    return true;
  };

  const onPickServiceAccountFile = async (file: File | undefined) => {
    if (!file) return;
    try {
      const text = await file.text();
      commitVertexServiceAccount(text);
    } catch {
      setVertexJsonError("无法读取 JSON 文件。");
    }
  };

  const onVertexPasteChange = (value: string) => {
    setVertexJsonPaste(value);
    const trimmed = value.trim();
    if (!trimmed) {
      setVertexJsonError("");
      return;
    }
    const res = parseVertexServiceAccount(value);
    if (res.ok) {
      commitVertexServiceAccount(value);
      return;
    }
    if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
      setVertexJsonError(res.error);
    }
  };

  const saveProvider = async () => {
    const ep = endpoint.trim();
    if (!ep) {
      pushToast("请填写 API Endpoint", "error");
      return;
    }
    if (vertexMode && (ep.includes("{project}") || ep.includes("{location}"))) {
      pushToast("Vertex 地址仍含 {project} 或 {location}，请先填写 GCP 项目 ID 和区域", "error");
      return;
    }
    if (vertexMode && apiKey.trim() && looksLikeVertexServiceAccountDraft(apiKey)) {
      const parsed = parseVertexServiceAccount(apiKey);
      if (!parsed.ok) {
        setVertexJsonError(parsed.error);
        pushToast(parsed.error, "error");
        return;
      }
    }
    setSavingProv(true);
    try {
      const res = await agentApi.saveProvider(selectedId || null, {
        name: name.trim() || "自定义供应商",
        sdk,
        endpoint: ep,
        ...(clearSavedKey ? { clearApiKey: true } : {}),
        ...(apiKey.trim() ? { apiKey: apiKey.trim() } : {}),
        enabled,
        safetyThreshold: vertexMode || sdk === "gemini" ? safetyThreshold : "",
        paygo: vertexMode ? paygo : "",
        models,
      });
      setProviders(res.providers);
      selectProvider(res.provider);
      await useAgentSharedStore.getState().refreshProviders();
      pushToast(`已保存供应商「${res.provider.name}」`);
    } catch (e) {
      pushToast(`保存失败：${(e as Error).message}`, "error");
    } finally {
      setSavingProv(false);
    }
  };

  const addCustomProvider = () => {
    setCreatingNew(true);
    setSelectedId("");
    setName("自定义 OpenAI 兼容");
    setSdk("openai");
    setEndpoint("https://api.openai.com/v1/chat/completions");
    setApiKey("");
    setShowKey(false);
    setClearSavedKey(false);
    setEnabled(true);
    setSafetyThreshold("");
    setPaygo("");
    setVertexAuthMode("key");
    setVertexJsonPaste("");
    setVertexJsonError("");
    setVertexImportedEmail("");
    setModels([]);
  };

  const deleteProvider = async (id: string, provName: string) => {
    const ok = await confirmDialog(`确认删除供应商「${provName}」及其保存的凭据？`, {
      title: "删除供应商",
      confirmText: "删除",
    });
    if (!ok) return;
    try {
      const list = await agentApi.deleteProvider(id);
      setProviders(list);
      if (list.length > 0) selectProvider(list[0]);
      else addCustomProvider();
      await useAgentSharedStore.getState().refreshProviders();
      pushToast("已删除供应商");
    } catch (e) {
      pushToast(`删除失败：${(e as Error).message}`, "error");
    }
  };

  const fetchRemoteModels = async () => {
    const ep = endpoint.trim();
    if (!ep) {
      pushToast("请先填写 API 地址", "error");
      return;
    }
    if (vertexMode && (ep.includes("{project}") || ep.includes("{location}"))) {
      pushToast("请先填写 Vertex 的 GCP 项目 ID 和区域", "error");
      return;
    }
    setRemoteModalOpen(true);
    setRemoteError("");
    setFetching(true);
    try {
      const remote = await agentApi.fetchModels({
        providerId: selectedId || null,
        sdk,
        endpoint: ep,
        apiKey: apiKey.trim() || null,
      });
      setRemoteModels(remote);
    } catch (e) {
      const msg = (e as Error).message || "拉取失败";
      setRemoteModels([]);
      setRemoteError(`拉取模型列表失败：${msg}`);
      pushToast(`拉取模型列表失败：${msg}`, "error");
    } finally {
      setFetching(false);
    }
  };

  const addSelectedRemoteModels = (picked: RemoteModelInfo[]) => {
    const existing = new Set(models.map((m) => m.id));
    const added: ModelServiceModel[] = picked
      .filter((r) => !existing.has(r.id))
      .map((r) => ({
        id: r.id,
        name: r.name || r.id,
        group: name || sdk,
        capabilities: r.capabilities && r.capabilities.length > 0 ? r.capabilities : ["tools"],
        contextWindow: r.context_window ?? null,
        maxOutputTokens: r.max_output_tokens ?? null,
        inputModalities: r.input_modalities ?? null,
        outputModalities: r.output_modalities ?? null,
      }));
    if (added.length > 0) {
      setModels([...models, ...added]);
      pushToast(`已添加 ${added.length} 个模型（点击保存生效）`);
    }
  };

  const addManualModel = () => {
    const id = newModelId.trim();
    if (!id) return;
    if (models.some((m) => m.id === id)) {
      pushToast("模型已存在");
      return;
    }
    setModels([
      ...models,
      { id, name: id, group: name || sdk, capabilities: ["vision", "tools"] },
    ]);
    setNewModelId("");
  };

  const toggleModelCap = (modelId: string, cap: string) => {
    setModels((prev) =>
      prev.map((m) => {
        if (m.id !== modelId) return m;
        const set = new Set(m.capabilities || []);
        if (set.has(cap)) set.delete(cap);
        else set.add(cap);
        return { ...m, capabilities: Array.from(set) };
      }),
    );
  };

  const copyModelId = (modelId: string) => {
    void navigator.clipboard?.writeText(modelId).then(
      () => pushToast(`已复制模型 ID：${modelId}`),
      () => pushToast("复制失败", "error"),
    );
  };

  const clearAllModels = async () => {
    if (models.length === 0) return;
    const ok = await confirmDialog(`确认清空当前供应商的 ${models.length} 个模型？（需点击保存供应商生效）`, {
      title: "清空模型列表",
      confirmText: "清空",
    });
    if (ok) {
      setModels([]);
      setModelQuery("");
    }
  };

  const filteredModels = useMemo(() => {
    const q = modelQuery.trim().toLowerCase();
    if (!q) return models;
    return models.filter(
      (m) =>
        m.id.toLowerCase().includes(q) ||
        (m.name && m.name.toLowerCase().includes(q)),
    );
  }, [models, modelQuery]);

  const saveSettingsPatch = async (patch: Record<string, unknown>, quiet = false) => {
    try {
      const next = await agentApi.putSettings(patch);
      setSettings(next);
      setSavedSettings(next);
      const tls = await agentApi.listTools();
      setTools(tls);
      await useAgentSharedStore.getState().refreshSettings();
      if (!quiet) pushToast("智能体设置已保存");
    } catch (e) {
      pushToast(`保存失败：${(e as Error).message}`, "error");
    }
  };

  const toggleTool = (toolName: string, currentlyDisabled: boolean) => {
    if (!settings) return;
    const set = new Set(settings.disabledTools);
    if (currentlyDisabled) set.delete(toolName);
    else set.add(toolName);
    void saveSettingsPatch({ disabledTools: Array.from(set) }, true);
  };

  const enableAllTools = () => {
    if (!settings || settings.disabledTools.length === 0) return;
    void saveSettingsPatch({ disabledTools: [] });
  };

  const saveToolConfig = async (toolName: string, nextConfig: ToolCustomConfig) => {
    if (!settings) return;
    const nextMap: Record<string, ToolCustomConfig> = { ...(settings.toolConfigs || {}) };
    if (isToolCustomized(nextConfig)) {
      nextMap[toolName] = nextConfig;
    } else {
      delete nextMap[toolName];
    }
    await saveSettingsPatch({ toolConfigs: nextMap });
  };

  const createCustomAgent = async () => {
    if (!newAgentName.trim()) {
      pushToast("请填写子代理名称", "error");
      return;
    }
    try {
      await agentApi.saveCustomAgent({
        name: newAgentName.trim(),
        whenToUse: newAgentDesc.trim(),
        systemPrompt: newAgentPrompt.trim(),
        tools: ["*"],
      });
      setNewAgentName("");
      setNewAgentDesc("");
      setNewAgentPrompt("");
      await refreshAll();
      pushToast("已创建自定义子代理");
    } catch (e) {
      pushToast(`创建失败：${(e as Error).message}`, "error");
    }
  };

  const deleteCustomAgent = async (agent: CustomAgent) => {
    const ok = await confirmDialog(`确认删除自定义子代理「${agent.name}」？`, {
      title: "删除子代理",
      confirmText: "删除",
    });
    if (!ok) return;
    try {
      await agentApi.deleteCustomAgent(agent.agentType);
      await refreshAll();
      pushToast(`已删除「${agent.name}」`);
    } catch (e) {
      pushToast(`删除失败：${(e as Error).message}`, "error");
    }
  };

  const provStatus = useMemo(() => {
    if (creatingNew) return { cls: "draft", label: "新建草稿" };
    if (!enabled) return { cls: "off", label: "已停用" };
    const hasKey = Boolean(apiKey.trim()) || (!clearSavedKey && Boolean(selectedProvider?.hasApiKey));
    if (hasKey) return { cls: "on", label: "已就绪" };
    return { cls: "warn", label: "待填密钥" };
  }, [creatingNew, enabled, apiKey, clearSavedKey, selectedProvider]);

  return (
    <div className="ag-set-root">
      {/* 顶部概览与安全提示 */}
      <section className="ag-set-overview">
        <div className="ag-set-stats">
          <div className="ag-stat">
            <span className="ag-stat-k">就绪供应商</span>
            <span className="ag-stat-v">
              {stats.readyProviders}
              <em> / {stats.totalProviders}</em>
            </span>
          </div>
          <div className="ag-stat">
            <span className="ag-stat-k">可用模型</span>
            <span className="ag-stat-v">{stats.totalModels}</span>
          </div>
          <div className="ag-stat">
            <span className="ag-stat-k">启用工具</span>
            <span className="ag-stat-v">
              {stats.enabledTools}
              <em> / {stats.totalTools}</em>
            </span>
          </div>
          <div className="ag-stat">
            <span className="ag-stat-k">自定义子代理</span>
            <span className="ag-stat-v">{stats.customAgents}</span>
          </div>
        </div>
        <div className="ag-vault-note" title="所有 API Key 与服务账号 JSON 均仅保存在本机数据目录，不会上传到任何第三方">
          <Lock />
          <span>
            凭据仅存本机 <code>secrets/agent_providers.json</code>
          </span>
        </div>
      </section>

      {/* 分区导航标签栏 */}
      <nav className="ag-set-tabs" role="tablist" aria-label="智能体配置分区">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "providers"}
          className={`ag-set-tab${tab === "providers" ? " active" : ""}`}
          onClick={() => setTab("providers")}
        >
          <Server />
          <span>模型服务</span>
          <span className="ag-tab-badge">{stats.totalProviders}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "chat"}
          className={`ag-set-tab${tab === "chat" ? " active" : ""}`}
          onClick={() => setTab("chat")}
        >
          <SlidersHorizontal />
          <span>对话与提示词</span>
          {chatDirty ? <span className="ag-tab-dot" title="有未保存更改" /> : null}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "tools"}
          className={`ag-set-tab${tab === "tools" ? " active" : ""}`}
          onClick={() => setTab("tools")}
        >
          <Wrench />
          <span>工具池</span>
          <span className="ag-tab-badge">
            {stats.enabledTools}/{stats.totalTools}
          </span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "skills"}
          className={`ag-set-tab${tab === "skills" ? " active" : ""}`}
          onClick={() => setTab("skills")}
        >
          <Sparkles />
          <span>Skills 技能</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "agents"}
          className={`ag-set-tab${tab === "agents" ? " active" : ""}`}
          onClick={() => setTab("agents")}
        >
          <Bot />
          <span>自定义子代理</span>
          {stats.customAgents > 0 ? <span className="ag-tab-badge">{stats.customAgents}</span> : null}
        </button>
      </nav>

      {/* Tab 1: 模型服务（双栏 Master-Detail） */}
      {tab === "providers" ? (
        <section className="ag-prov-shell">
          <aside className="ag-prov-side">
            <div className="ag-prov-side-head">
              <span>供应商</span>
              <button type="button" className="mini" onClick={addCustomProvider}>
                <Plus />
                新建
              </button>
            </div>
            <div className="ag-prov-list">
              {creatingNew ? (
                <button type="button" className="ag-prov-item active draft">
                  <span className="ag-prov-dot draft" />
                  <span className="ag-prov-item-main">
                    <span className="ag-prov-item-name">{name.trim() || "新建供应商"}</span>
                    <span className="ag-prov-item-sub">{sdkShortLabel(sdk)} · 未保存</span>
                  </span>
                  <span className="ag-prov-count">{models.length}</span>
                </button>
              ) : null}
              {providers.map((p) => {
                const dotCls = !p.enabled ? "off" : p.hasApiKey ? "on" : "warn";
                return (
                  <button
                    key={p.id}
                    type="button"
                    className={`ag-prov-item${!creatingNew && p.id === selectedId ? " active" : ""}${!p.enabled ? " muted" : ""}`}
                    onClick={() => selectProvider(p)}
                  >
                    <span className={`ag-prov-dot ${dotCls}`} />
                    <span className="ag-prov-item-main">
                      <span className="ag-prov-item-name">{p.name}</span>
                      <span className="ag-prov-item-sub">
                        {sdkShortLabel(p.sdk)}
                        {p.hasApiKey ? "" : " · 未配密钥"}
                      </span>
                    </span>
                    <span className="ag-prov-count">{p.models.length}</span>
                  </button>
                );
              })}
            </div>
          </aside>

          <div className="ag-prov-editor">
            {/* 编辑器顶栏 */}
            <header className="ag-prov-head">
              <div className="ag-prov-head-title">
                <h3>{creatingNew ? name.trim() || "新建供应商" : name || selectedProvider?.name || "供应商配置"}</h3>
                <span className={`ag-status-badge ${provStatus.cls}`}>
                  <i />
                  {provStatus.label}
                </span>
              </div>
              <div className="ag-prov-head-ops">
                <label className="ag-inline-switch">
                  <span>启用</span>
                  <Switch checked={enabled} onChange={setEnabled} label="启用该供应商" />
                </label>
                <button
                  type="button"
                  className="btn btn-primary ag-save-btn"
                  disabled={savingProv}
                  onClick={() => void saveProvider()}
                >
                  <Check />
                  {savingProv ? "保存中…" : "保存供应商"}
                </button>
                {selectedId && !creatingNew ? (
                  <button
                    type="button"
                    className="s-icon-btn danger"
                    title="删除该供应商"
                    onClick={() => void deleteProvider(selectedId, selectedProvider?.name || name)}
                  >
                    <Trash2 />
                  </button>
                ) : null}
              </div>
            </header>

            <div className="ag-prov-body">
              {/* 区块 1：基础信息与接入点 */}
              <div className="ag-section">
                <div className="ag-section-title">
                  <Server />
                  <span>连接与协议</span>
                </div>
                <div className="ag-form-grid">
                  <div className="ag-field">
                    <label>显示名称</label>
                    <input
                      value={name}
                      placeholder="例如：OpenAI / DeepSeek / 自建中转"
                      onChange={(e) => setName(e.target.value)}
                    />
                  </div>
                  <div className="ag-field">
                    <label>接口协议（SDK）</label>
                    <select value={sdk} onChange={(e) => handleSdkChange(e.target.value)}>
                      {SDK_OPTIONS.map((o) => (
                        <option key={o.value} value={o.value}>
                          {o.label}
                        </option>
                      ))}
                    </select>
                  </div>

                  {vertexMode ? (
                    <>
                      <div className="ag-field">
                        <label>GCP 项目 ID</label>
                        <input
                          className="mono"
                          value={parsedVertex.project}
                          spellCheck={false}
                          placeholder="my-gcp-project"
                          onChange={(e) =>
                            setEndpoint(composeVertexEndpoint(e.target.value, parsedVertex.location))
                          }
                        />
                        <span className="ag-field-hint">
                          Google Cloud 项目 ID，会自动同步至下方 Vertex 地址。
                        </span>
                      </div>
                      <div className="ag-field">
                        <label>区域（Location）</label>
                        <select
                          value={parsedVertex.location}
                          onChange={(e) =>
                            setEndpoint(composeVertexEndpoint(parsedVertex.project, e.target.value))
                          }
                        >
                          {[
                            ...VERTEX_LOCATIONS,
                            ...(VERTEX_LOCATIONS.includes(
                              parsedVertex.location as (typeof VERTEX_LOCATIONS)[number],
                            )
                              ? []
                              : [parsedVertex.location]),
                          ].map((loc) => (
                            <option key={loc} value={loc}>
                              {loc === "global"
                                ? "global（全球推荐）"
                                : loc === "us"
                                  ? "us（美国多区域）"
                                  : loc === "eu"
                                    ? "eu（欧洲多区域）"
                                    : loc}
                            </option>
                          ))}
                        </select>
                        <span className="ag-field-hint">
                          仅 global / us / eu 端点提供最新 Gemini 模型。
                        </span>
                      </div>
                      <div className="ag-field">
                        <label>计费档位（Priority PayGo）</label>
                        <select value={paygo} onChange={(e) => setPaygo(e.target.value)}>
                          {VERTEX_PAYGO_MODES.map((opt) => (
                            <option key={opt.value || "standard"} value={opt.value}>
                              {opt.label}
                            </option>
                          ))}
                        </select>
                      </div>
                      <div className="ag-field">
                        <label>内容审核（Safety Settings）</label>
                        <select
                          value={safetyThreshold}
                          onChange={(e) => setSafetyThreshold(e.target.value)}
                        >
                          {VERTEX_SAFETY_LEVELS.map((opt) => (
                            <option key={opt.value || "default"} value={opt.value}>
                              {opt.label}
                            </option>
                          ))}
                        </select>
                      </div>
                    </>
                  ) : null}

                  <div className="ag-field ag-col-full">
                    <label>
                      API Endpoint
                      {vertexMode ? <span className="ag-label-sub">（由项目 ID 与区域自动生成，可微调）</span> : null}
                    </label>
                    <input
                      className="mono"
                      value={endpoint}
                      spellCheck={false}
                      onChange={(e) => setEndpoint(e.target.value)}
                      placeholder={
                        SDK_DEFAULT_ENDPOINTS[sdk] || "https://api.openai.com/v1/chat/completions"
                      }
                    />
                    {vertexMode && (endpoint.includes("{project}") || endpoint.includes("{location}")) ? (
                      <span className="ag-field-hint err">
                        地址仍包含 {"{project}"} 或 {"{location}"}，请先填写 GCP 项目 ID 或导入服务账号 JSON。
                      </span>
                    ) : null}
                  </div>
                </div>
              </div>

              {/* 区块 2：鉴权凭据 */}
              <div className="ag-section">
                <div className="ag-section-head">
                  <div className="ag-section-title">
                    <KeyRound />
                    <span>{vertexMode ? "Vertex 认证凭据" : "API 密钥"}</span>
                  </div>
                  {vertexMode ? (
                    <div className="ag-seg" role="tablist" aria-label="Vertex 认证方式">
                      <button
                        type="button"
                        className={vertexAuthMode === "key" ? "active" : ""}
                        onClick={() => {
                          setVertexAuthMode("key");
                          setVertexJsonError("");
                        }}
                      >
                        API 密钥 / Token
                      </button>
                      <button
                        type="button"
                        className={vertexAuthMode === "json" ? "active" : ""}
                        onClick={() => {
                          setVertexAuthMode("json");
                          setVertexJsonError("");
                        }}
                      >
                        服务账号 JSON
                      </button>
                    </div>
                  ) : null}
                </div>

                {!clearSavedKey && selectedProvider?.hasApiKey ? (
                  <div className="ag-saved-key-bar" title={`已保存：${selectedProvider.keyHint}`}>
                    <span className="ag-saved-key-tag">已保存</span>
                    <code className="ag-saved-key-val">{selectedProvider.keyHint}</code>
                  </div>
                ) : null}

                {vertexMode && vertexAuthMode === "json" ? (
                  <div className="ag-field">
                    <div className="ag-json-ops">
                      <button
                        type="button"
                        className="mini"
                        onClick={() => saFileRef.current?.click()}
                      >
                        <Upload />
                        {vertexImportedEmail ? "重新导入 JSON 文件" : "导入 JSON 文件"}
                      </button>
                      {vertexImportedEmail || (selectedProvider?.hasApiKey && !clearSavedKey) ? (
                        <button
                          type="button"
                          className="mini"
                          onClick={() => {
                            setClearSavedKey(true);
                            setApiKey("");
                            setVertexJsonPaste("");
                            setVertexJsonError("");
                            setVertexImportedEmail("");
                          }}
                        >
                          清除凭据
                        </button>
                      ) : null}
                      <input
                        ref={saFileRef}
                        type="file"
                        accept=".json,application/json"
                        hidden
                        onChange={(e) => {
                          const file = e.target.files?.[0];
                          e.target.value = "";
                          void onPickServiceAccountFile(file);
                        }}
                      />
                    </div>
                    <textarea
                      className="ag-json-area"
                      rows={vertexImportedEmail ? 3 : 4}
                      value={vertexJsonPaste}
                      spellCheck={false}
                      placeholder='或直接粘贴 Google Cloud 服务账号 JSON（含 "type": "service_account"、"client_email"、"private_key"），解析成功后会自动填充项目 ID'
                      onChange={(e) => onVertexPasteChange(e.target.value)}
                      onBlur={(e) => {
                        if (e.target.value.trim()) {
                          const r = parseVertexServiceAccount(e.target.value);
                          if (!r.ok) setVertexJsonError(r.error);
                        }
                      }}
                    />
                    <span className={`ag-field-hint${vertexJsonError ? " err" : ""}`}>
                      {vertexJsonError
                        ? vertexJsonError
                        : vertexImportedEmail
                          ? `已就绪：${vertexImportedEmail}。对话与拉取模型都会自动签发 OAuth access token。`
                          : "导入或粘贴 Google Cloud 服务账号 JSON，自动签发 JWT 换取访问令牌。"}
                    </span>
                  </div>
                ) : (
                  <div className="ag-form-grid">
                    <div className="ag-field ag-col-full">
                      <div className="ag-secret-row">
                        <div className="ag-secret-wrap">
                          <input
                            className="mono"
                            type={showKey ? "text" : "password"}
                            value={
                              vertexMode && looksLikeVertexServiceAccountDraft(apiKey) ? "" : apiKey
                            }
                            autoComplete="off"
                            spellCheck={false}
                            onChange={(e) => {
                              setClearSavedKey(false);
                              setApiKey(e.target.value);
                            }}
                            placeholder={
                              !clearSavedKey && selectedProvider?.hasApiKey
                                ? "留空保持已保存密钥不变；输入新密钥将覆盖"
                                : vertexMode
                                  ? "输入 Vertex Express API Key 或 OAuth Access Token"
                                  : "输入 API Key（如 sk-…）"
                            }
                          />
                          <button
                            type="button"
                            className="ag-secret-eye"
                            title={showKey ? "隐藏密钥" : "显示密钥"}
                            onClick={() => setShowKey((v) => !v)}
                          >
                            {showKey ? <EyeOff /> : <Eye />}
                          </button>
                        </div>
                        {selectedProvider?.hasApiKey && !clearSavedKey ? (
                          <button
                            type="button"
                            className="mini"
                            onClick={() => {
                              setClearSavedKey(true);
                              setApiKey("");
                              setVertexImportedEmail("");
                            }}
                          >
                            清除
                          </button>
                        ) : null}
                      </div>
                      {vertexMode ? (
                        <span className="ag-field-hint">
                          {selectedProvider?.keyKind === "service_account" &&
                          !clearSavedKey &&
                          !apiKey
                            ? "当前保存的仍是服务账号 JSON。输入新的 API 密钥并保存后才会替换。"
                            : "支持 Vertex Express API Key 或 Google Cloud OAuth Access Token（ya29.…）。"}
                        </span>
                      ) : null}
                    </div>

                    {sdk === "gemini" ? (
                      <div className="ag-field ag-col-full">
                        <label>内容审核（Safety Settings）</label>
                        <select
                          value={safetyThreshold}
                          onChange={(e) => setSafetyThreshold(e.target.value)}
                        >
                          {VERTEX_SAFETY_LEVELS.map((opt) => (
                            <option key={opt.value || "default"} value={opt.value}>
                              {opt.label}
                            </option>
                          ))}
                        </select>
                        <span className="ag-field-hint">
                          写入 Gemini generateContent 的 safetySettings（如遇误拦截可设为 BLOCK_NONE 或 OFF）。
                        </span>
                      </div>
                    ) : null}
                  </div>
                )}
              </div>

              {/* 区块 3：可用模型清单 */}
              <div className="ag-section">
                <div className="ag-section-head">
                  <div className="ag-section-title">
                    <Cpu />
                    <span>可用模型</span>
                    <span className="s-chip dim">{models.length} 项</span>
                  </div>
                  <div className="ag-model-head-ops">
                    {models.length > 1 ? (
                      <button
                        type="button"
                        className="mini"
                        onClick={() => void clearAllModels()}
                      >
                        清空
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="mini"
                      disabled={fetching}
                      onClick={() => void fetchRemoteModels()}
                    >
                      <RefreshCw className={fetching ? "ag-spin" : ""} />
                      {fetching ? "拉取中…" : "拉取远程模型"}
                    </button>
                  </div>
                </div>

                <div className="ag-model-add">
                  <input
                    className="mono"
                    value={newModelId}
                    onChange={(e) => setNewModelId(e.target.value)}
                    placeholder="手动输入模型 ID 并回车，如 gpt-4.1、claude-sonnet-4、gemini-2.5-pro"
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        addManualModel();
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="mini"
                    disabled={!newModelId.trim()}
                    onClick={addManualModel}
                  >
                    <Plus />
                    添加
                  </button>
                </div>

                {models.length >= 6 ? (
                  <div className="ag-model-filter">
                    <Search />
                    <input
                      value={modelQuery}
                      onChange={(e) => setModelQuery(e.target.value)}
                      placeholder={`在 ${models.length} 个模型中筛选…`}
                    />
                    {modelQuery ? (
                      <button
                        type="button"
                        className="ag-model-filter-clear"
                        title="清除筛选"
                        onClick={() => setModelQuery("")}
                      >
                        <X />
                      </button>
                    ) : null}
                  </div>
                ) : null}

                {models.length === 0 ? (
                  <div className="ag-empty-inline">
                    尚未配置模型，可点击右上角「拉取远程模型」或手动输入模型 ID。
                  </div>
                ) : filteredModels.length === 0 ? (
                  <div className="ag-empty-inline">
                    没有匹配「{modelQuery}」的模型。
                  </div>
                ) : (
                  <div className="ag-model-list">
                    {filteredModels.map((m) => {
                      const caps = new Set(m.capabilities || []);
                      const ctx = formatCtxWindow(m.contextWindow);
                      const showAlias = Boolean(m.name && m.name !== m.id);
                      const extraCaps = (m.capabilities || []).filter((c) => c in EXTRA_CAP_LABELS);
                      return (
                        <div key={m.id} className="ag-model-row">
                          <div className="ag-model-row-info">
                            <div className="ag-model-row-id-line">
                              <span className="ag-model-row-id" title={m.id}>
                                {m.id}
                              </span>
                              {ctx ? (
                                <span className="ag-model-ctx" title={`上下文窗口 ${m.contextWindow?.toLocaleString()} tokens`}>
                                  {ctx}
                                </span>
                              ) : null}
                              {extraCaps.map((c) => (
                                <span key={c} className="ag-model-extra-tag">
                                  {EXTRA_CAP_LABELS[c]}
                                </span>
                              ))}
                            </div>
                            {showAlias ? (
                              <span className="ag-model-row-name" title={m.name}>
                                {m.name}
                              </span>
                            ) : null}
                          </div>

                          <div className="ag-model-row-caps" aria-label="模型能力开关">
                            {TOGGLEABLE_CAPS.map((cap) => {
                              const CapIcon = cap.icon;
                              const active = caps.has(cap.key);
                              return (
                                <button
                                  key={cap.key}
                                  type="button"
                                  className={`ag-cap-pill${active ? " on" : ""}`}
                                  title={`${cap.title}（点击切换）`}
                                  aria-pressed={active}
                                  onClick={() => toggleModelCap(m.id, cap.key)}
                                >
                                  <CapIcon />
                                  <span>{cap.label}</span>
                                </button>
                              );
                            })}
                          </div>

                          <div className="ag-model-row-ops">
                            <button
                              type="button"
                              className="s-icon-btn"
                              title="复制模型 ID"
                              onClick={() => copyModelId(m.id)}
                            >
                              <Copy />
                            </button>
                            <button
                              type="button"
                              className="s-icon-btn danger"
                              title={`移除 ${m.id}`}
                              onClick={() => setModels(models.filter((x) => x.id !== m.id))}
                            >
                              <Trash2 />
                            </button>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            </div>
          </div>
        </section>
      ) : null}

      {/* Tab 2: 对话与提示词 */}
      {tab === "chat" ? (
        <div className="ag-tab-scroll">
          {settings ? (
            <div className="ag-stack">
            <Card title="对话行为">
              <div className="s-row">
                <div className="s-row-text">
                  <div className="s-row-label">上下文携带轮数</div>
                  <div className="s-row-hint">
                    每次请求附带的历史对话轮数（1–100）。值越大记忆越长，但消耗的 Token 也越多。
                  </div>
                </div>
                <div className="s-row-ctl">
                  <div className="ag-num-unit">
                    <input
                      className="s-number"
                      type="number"
                      min={1}
                      max={100}
                      value={settings.historyTurns}
                      onChange={(e) =>
                        setSettings({ ...settings, historyTurns: Number(e.target.value) || 12 })
                      }
                    />
                    <span>轮</span>
                  </div>
                </div>
              </div>

              <div className="s-row">
                <div className="s-row-text">
                  <div className="s-row-label">429 限流自动重试次数</div>
                  <div className="s-row-hint">
                    触发上游速率限制（HTTP 429）或临时抖动时的自动退避重试上限（0–20）。
                  </div>
                </div>
                <div className="s-row-ctl">
                  <div className="ag-num-unit">
                    <input
                      className="s-number"
                      type="number"
                      min={0}
                      max={20}
                      value={settings.maxRetries}
                      onChange={(e) =>
                        setSettings({ ...settings, maxRetries: Number(e.target.value) || 0 })
                      }
                    />
                    <span>次</span>
                  </div>
                </div>
              </div>

              <div className="s-row">
                <div className="s-row-text">
                  <div className="s-row-label">快速总结模型（手动压缩换窗）</div>
                  <div className="s-row-hint">
                    点击对话输入框右侧「压缩换窗」按钮时，使用该快速模型总结历史并开启新上下文窗口继续对话；留空则沿用当前对话模型。
                  </div>
                </div>
                <div className="s-row-ctl">
                  <select
                    className="ag-select"
                    style={{ minWidth: 220, maxWidth: 300 }}
                    value={
                      settings.quickProviderId && settings.quickModel
                        ? `${settings.quickProviderId}::${settings.quickModel}`
                        : ""
                    }
                    onChange={(e) => {
                      const v = e.target.value;
                      if (!v) {
                        setSettings({ ...settings, quickProviderId: "", quickModel: "" });
                        return;
                      }
                      const [pid, ...rest] = v.split("::");
                      setSettings({
                        ...settings,
                        quickProviderId: pid || "",
                        quickModel: rest.join("::"),
                      });
                    }}
                  >
                    <option value="">跟随当前对话模型</option>
                    {configuredProviders.map((p) => (
                      <optgroup key={p.id} label={p.name}>
                        {p.models.map((m) => (
                          <option key={`${p.id}::${m.id}`} value={`${p.id}::${m.id}`}>
                            {m.name || m.id}
                          </option>
                        ))}
                      </optgroup>
                    ))}
                  </select>
                </div>
              </div>

              <div className="s-row">
                <div className="s-row-text">
                  <div className="s-row-label">新建会话默认开启深度思考</div>
                  <div className="s-row-hint">
                    开启后，每次新建对话默认启用推理/思考模式；具体强度可在输入框下栏按所选模型随时切换。
                  </div>
                </div>
                <div className="s-row-ctl">
                  <Switch
                    checked={Boolean(settings.defaultParams?.thinkingEnabled)}
                    onChange={(checked) =>
                      setSettings({
                        ...settings,
                        defaultParams: {
                          ...(settings.defaultParams ?? {}),
                          thinkingEnabled: checked,
                        },
                      })
                    }
                    label="新建会话默认开启深度思考"
                  />
                </div>
              </div>
            </Card>

            <Card
              title="附加全局系统提示词"
              right={<span className="ag-char-count">{settings.systemPrompt.length} 字</span>}
            >
              <div className="ag-prompt-wrap">
                <p className="ag-prompt-hint">
                  会追加在内置工作台系统提示词之后，适合写明你的画风偏好、语言风格或常用约束。
                </p>
                <textarea
                  className="ag-prompt-area"
                  rows={5}
                  value={settings.systemPrompt}
                  onChange={(e) => setSettings({ ...settings, systemPrompt: e.target.value })}
                  placeholder="例如：默认偏好赛璐璐厚涂风格，画师串优先推荐日系细腻线条，回答保持简洁中文…"
                />
              </div>
            </Card>

            <div className="ag-save-bar">
              <span className={`ag-save-hint${chatDirty ? " dirty" : ""}`}>
                {chatDirty ? "有尚未保存的更改" : "当前配置已保存"}
              </span>
              <button
                type="button"
                className="btn btn-primary"
                disabled={!chatDirty}
                onClick={() =>
                  void saveSettingsPatch({
                    historyTurns: settings.historyTurns,
                    maxRetries: settings.maxRetries,
                    quickProviderId: settings.quickProviderId,
                    quickModel: settings.quickModel,
                    systemPrompt: settings.systemPrompt,
                    defaultParams: settings.defaultParams,
                  })
                }
              >
                保存对话参数
              </button>
            </div>
          </div>
        ) : (
          <div className="ag-empty-block">正在读取对话配置…</div>
        )}
        </div>
      ) : null}

      {/* Tab 3: 精选工具池 & 工具详细配置页 */}
      {tab === "tools" ? (
        <div className="ag-tab-scroll">
          {(() => {
            const activeTool = selectedToolName
              ? tools.find((t) => t.name === selectedToolName) ?? null
              : null;
            if (activeTool) {
              const meta = TOOL_META[activeTool.name];
              return (
                <AgentToolDetailView
                  key={activeTool.name}
                  tool={activeTool}
                  title={meta?.title ?? activeTool.name}
                  category={meta?.category ?? "扩展"}
                  Icon={meta?.icon ?? Wrench}
                  onBack={() => setSelectedToolName(null)}
                  onToggleEnabled={() => toggleTool(activeTool.name, activeTool.disabled)}
                  onSaveConfig={saveToolConfig}
                />
              );
            }
            return (
              <Card
                title={`工具池与独立定制（已启用 ${stats.enabledTools} / ${stats.totalTools}）`}
                right={
                  <button
                    type="button"
                    className="mini"
                    disabled={!settings || settings.disabledTools.length === 0}
                    onClick={enableAllTools}
                  >
                    全部启用
                  </button>
                }
              >
                <div className="ag-tool-grid">
                  {tools.map((tool) => {
                    const meta = TOOL_META[tool.name];
                    const Icon = meta?.icon ?? Wrench;
                    const title = meta?.title ?? tool.name;
                    const summary = meta?.summary ?? cleanFallbackDescription(tool.description);
                    const category = meta?.category ?? "扩展";
                    const isOn = !tool.disabled;
                    const customSummary = summarizeToolCustomization(tool.config);
                    return (
                      <div
                        key={tool.name}
                        className={`ag-tool-card ag-tool-card-clickable${isOn ? " on" : " off"}`}
                        onClick={() => setSelectedToolName(tool.name)}
                      >
                        <div className="ag-tool-icon" aria-hidden="true">
                          <Icon />
                        </div>
                        <div className="ag-tool-main">
                          <div className="ag-tool-title-row">
                            <strong>{title}</strong>
                            <code className="ag-tool-id">{tool.name}</code>
                            <span className="ag-tool-cat">{category}</span>
                            {customSummary ? (
                              <span className="ag-tool-custom-pill" title={customSummary}>
                                已定制 · {customSummary}
                              </span>
                            ) : null}
                          </div>
                          <p className="ag-tool-desc" title={tool.description}>
                            {summary}
                          </p>
                        </div>
                        <div
                          className="ag-tool-ctl"
                          onClick={(e) => e.stopPropagation()}
                        >
                          <button
                            type="button"
                            className="mini ag-tool-detail-btn"
                            title={`自定义 ${title} 的入参与返回设置`}
                            onClick={() => setSelectedToolName(tool.name)}
                          >
                            详情
                          </button>
                          <Switch
                            checked={isOn}
                            onChange={() => toggleTool(tool.name, tool.disabled)}
                            label={`切换工具 ${title}`}
                          />
                        </div>
                      </div>
                    );
                  })}
                </div>
              </Card>
            );
          })()}
        </div>
      ) : null}

      {/* Tab 4: 自定义子代理 */}
      {tab === "agents" ? (
        <div className="ag-tab-scroll">
          <div className="ag-stack">
          <Card title={`已创建子代理（${customAgents.length}）`}>
            {customAgents.length === 0 ? (
              <div className="ag-empty-inline" style={{ margin: "12px 0 6px" }}>
                暂无自定义子代理。在下方创建后，主智能体可通过 Agent 工具按适用场景自动派发。
              </div>
            ) : (
              <div className="ag-agent-list">
                {customAgents.map((a) => (
                  <div key={a.agentType} className="ag-agent-card">
                    <div className="ag-agent-card-head">
                      <div className="ag-agent-card-title">
                        <Bot />
                        <strong>{a.name}</strong>
                        <code className="ag-tool-id">{a.agentType}</code>
                      </div>
                      <button
                        type="button"
                        className="s-icon-btn danger"
                        title={`删除 ${a.name}`}
                        onClick={() => void deleteCustomAgent(a)}
                      >
                        <Trash2 />
                      </button>
                    </div>
                    {a.whenToUse ? <p className="ag-agent-when">{a.whenToUse}</p> : null}
                    {a.systemPrompt ? (
                      <pre className="ag-agent-prompt-preview">{a.systemPrompt}</pre>
                    ) : null}
                  </div>
                ))}
              </div>
            )}
          </Card>

          <Card title="新建自定义子代理">
            <div className="ag-agent-form">
              <div className="ag-form-grid">
                <div className="ag-field">
                  <label>子代理名称</label>
                  <input
                    value={newAgentName}
                    onChange={(e) => setNewAgentName(e.target.value)}
                    placeholder="例如：画师串配比师"
                  />
                </div>
                <div className="ag-field">
                  <label>适用场景描述</label>
                  <input
                    value={newAgentDesc}
                    onChange={(e) => setNewAgentDesc(e.target.value)}
                    placeholder="例如：擅长分析图库画师并组合权重"
                  />
                </div>
                <div className="ag-field ag-col-full">
                  <label>专属系统提示词</label>
                  <textarea
                    rows={4}
                    value={newAgentPrompt}
                    onChange={(e) => setNewAgentPrompt(e.target.value)}
                    placeholder="定义该子代理的角色定位、输出格式与专长…"
                  />
                </div>
              </div>
              <div className="ag-agent-form-foot">
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={!newAgentName.trim()}
                  onClick={() => void createCustomAgent()}
                >
                  <Plus />
                  创建子代理
                </button>
              </div>
            </div>
          </Card>
        </div>
        </div>
      ) : null}

      {tab === "skills" ? <AgentSkillsTab /> : null}

      <RemoteModelsModal
        open={remoteModalOpen}
        providerName={name || selectedProvider?.name || sdk}
        existingIds={existingModelIds}
        loading={fetching}
        error={remoteError}
        remoteModels={remoteModels}
        onRefresh={() => void fetchRemoteModels()}
        onClose={() => setRemoteModalOpen(false)}
        onConfirm={addSelectedRemoteModels}
      />
    </div>
  );
}
