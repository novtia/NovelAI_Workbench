import { useEffect, useMemo, useRef, useState } from "react";
import { Plus, RefreshCw, Trash2, Upload } from "lucide-react";
import {
  agentApi,
  type AgentSettings,
  type AgentToolSpecDto,
  type CustomAgent,
  type ModelServiceModel,
  type PublicModelProvider,
  type RemoteModelInfo,
} from "@/api/agent";
import { useAgentStore } from "@/state/agentStore";
import { pushToast } from "@/state/toast";
import { Card } from "./controls";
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
  { value: "openai", label: "OpenAI 兼容 (Chat Completions)" },
  { value: "openai-responses", label: "OpenAI Responses API" },
  { value: "claude", label: "Anthropic Claude" },
  { value: "gemini", label: "Google Gemini (AI Studio)" },
  { value: "vertex", label: "Google Vertex AI" },
  { value: "grok", label: "xAI Grok" },
];

type VertexAuthMode = "key" | "json";

export function AgentSettingsPanel() {
  const [providers, setProviders] = useState<PublicModelProvider[]>([]);
  const [selectedId, setSelectedId] = useState<string>("");
  const [settings, setSettings] = useState<AgentSettings | null>(null);
  const [tools, setTools] = useState<AgentToolSpecDto[]>([]);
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
  const [fetching, setFetching] = useState(false);
  const [remoteModalOpen, setRemoteModalOpen] = useState(false);
  const [remoteModels, setRemoteModels] = useState<RemoteModelInfo[]>([]);
  const [remoteError, setRemoteError] = useState("");
  const saFileRef = useRef<HTMLInputElement>(null);

  const existingModelIds = useMemo(() => new Set(models.map((m) => m.id)), [models]);

  const [newAgentName, setNewAgentName] = useState("");
  const [newAgentDesc, setNewAgentDesc] = useState("");
  const [newAgentPrompt, setNewAgentPrompt] = useState("");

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
      setTools(tls);
      setCustomAgents(ags.customAgents);
      if (!selectedId && provs.length > 0) {
        selectProvider(provs[0]);
      } else {
        const cur = provs.find((p) => p.id === selectedId);
        if (cur) selectProvider(cur);
      }
      await useAgentStore.getState().refreshProviders();
      await useAgentStore.getState().refreshSettings();
    } catch (e) {
      pushToast(`读取智能体配置失败：${(e as Error).message}`, "error");
    }
  };

  useEffect(() => {
    void refreshAll();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const selectProvider = (p: PublicModelProvider) => {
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
  };

  const selectedProvider = providers.find((p) => p.id === selectedId) || null;
  const vertexMode = isVertexSdk(sdk);
  const parsedVertex = parseVertexEndpoint(endpoint);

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
      await useAgentStore.getState().refreshProviders();
      pushToast(`已保存供应商「${res.provider.name}」`);
    } catch (e) {
      pushToast(`保存失败：${(e as Error).message}`, "error");
    }
  };

  const addCustomProvider = () => {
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

  const deleteProvider = async (id: string) => {
    try {
      const list = await agentApi.deleteProvider(id);
      setProviders(list);
      if (list.length > 0) selectProvider(list[0]);
      else addCustomProvider();
      await useAgentStore.getState().refreshProviders();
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
      pushToast(`已添加 ${added.length} 个模型（点击保存供应商生效）`);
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

  const saveSettingsPatch = async (patch: Record<string, unknown>) => {
    try {
      const next = await agentApi.putSettings(patch);
      setSettings(next);
      const tls = await agentApi.listTools();
      setTools(tls);
      await useAgentStore.getState().refreshSettings();
      pushToast("智能体设置已保存");
    } catch (e) {
      pushToast(`保存失败：${(e as Error).message}`, "error");
    }
  };

  const toggleTool = (toolName: string, currentlyDisabled: boolean) => {
    if (!settings) return;
    const set = new Set(settings.disabledTools);
    if (currentlyDisabled) set.delete(toolName);
    else set.add(toolName);
    void saveSettingsPatch({ disabledTools: Array.from(set) });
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

  return (
    <>
      <Card title="模型服务（API Key 仅保存在本机 secrets/agent_providers.json）">
        <div className="ag-set-grid">
          <div className="ag-prov-list">
            {providers.map((p) => (
              <div
                key={p.id}
                className={`ag-prov-row${p.id === selectedId ? " active" : ""}`}
                onClick={() => selectProvider(p)}
              >
                <span style={{ display: "inline-flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                  <span className={`ag-prov-dot${p.enabled && p.hasApiKey ? " on" : ""}`} />
                  <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    {p.name}
                  </span>
                </span>
                <span style={{ fontFamily: "var(--mono)", fontSize: 10.5, color: "var(--ink-4)" }}>
                  {p.models.length}
                </span>
              </div>
            ))}
            <button type="button" className="mini" style={{ marginTop: 6 }} onClick={addCustomProvider}>
              <Plus style={{ width: 12, height: 12, verticalAlign: "middle", marginRight: 4 }} />
              添加自定义供应商
            </button>
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="ag-form-grid">
              <div className="ag-field">
                <label>名称</label>
                <input value={name} onChange={(e) => setName(e.target.value)} />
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
                      value={parsedVertex.project}
                      spellCheck={false}
                      placeholder="my-gcp-project"
                      onChange={(e) =>
                        setEndpoint(composeVertexEndpoint(e.target.value, parsedVertex.location))
                      }
                    />
                    <span className="ag-field-hint">
                      Google Cloud 控制台中的项目 ID，会自动写入下方 Vertex 地址。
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
                    <span className="ag-field-hint">
                      写入 Vertex 请求头；标准为默认按量计费。
                    </span>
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
                    <span className="ag-field-hint">
                      写入 Vertex generateContent 的 safetySettings。
                    </span>
                  </div>

                  <div className="ag-field" style={{ gridColumn: "1 / -1" }}>
                    <div className="ag-field-head">
                      <label>
                        Vertex 认证凭据{" "}
                        {!clearSavedKey && selectedProvider?.hasApiKey
                          ? `（已保存：${selectedProvider.keyHint}，留空保持不变）`
                          : ""}
                      </label>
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
                    </div>

                    {vertexAuthMode === "key" ? (
                      <>
                        <div className="ag-input-row">
                          <input
                            type={showKey ? "text" : "password"}
                            value={looksLikeVertexServiceAccountDraft(apiKey) ? "" : apiKey}
                            autoComplete="off"
                            spellCheck={false}
                            onChange={(e) => {
                              setClearSavedKey(false);
                              setApiKey(e.target.value);
                            }}
                            placeholder={
                              !clearSavedKey && selectedProvider?.hasApiKey
                                ? "留空则继续使用已保存凭据；输入新密钥将替换"
                                : "输入 Vertex Express API Key 或 OAuth Access Token"
                            }
                          />
                          <button
                            type="button"
                            className="mini"
                            onClick={() => setShowKey((v) => !v)}
                          >
                            {showKey ? "隐藏" : "显示"}
                          </button>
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
                        <span className="ag-field-hint">
                          {selectedProvider?.keyKind === "service_account" && !clearSavedKey && !apiKey
                            ? "当前保存的仍是服务账号 JSON。输入新的 API 密钥并保存后才会替换。"
                            : "支持 Vertex Express API Key 或 Google Cloud OAuth Access Token（ya29.…）。"}
                        </span>
                      </>
                    ) : (
                      <>
                        <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                          <button
                            type="button"
                            className="mini"
                            onClick={() => saFileRef.current?.click()}
                          >
                            <Upload style={{ width: 12, height: 12, verticalAlign: "middle", marginRight: 4 }} />
                            {vertexImportedEmail ? "重新导入 JSON 文件" : "导入 JSON 文件"}
                          </button>
                          {(vertexImportedEmail || (selectedProvider?.hasApiKey && !clearSavedKey)) ? (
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
                          rows={vertexImportedEmail ? 3 : 5}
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
                              ? `已就绪：${vertexImportedEmail}。对话与拉取模型列表都会自动用该服务账号换取 OAuth access token。`
                              : "导入或粘贴 Google Cloud 服务账号 JSON。对话和拉取模型列表都会自动签发 JWT 换取 access token。"}
                        </span>
                      </>
                    )}
                  </div>

                  <div className="ag-field" style={{ gridColumn: "1 / -1" }}>
                    <label>API Endpoint（由项目 ID 与区域自动生成，可微调）</label>
                    <input
                      value={endpoint}
                      spellCheck={false}
                      onChange={(e) => setEndpoint(e.target.value)}
                      placeholder={SDK_DEFAULT_ENDPOINTS.vertex}
                    />
                    {endpoint.includes("{project}") || endpoint.includes("{location}") ? (
                      <span className="ag-field-hint err">
                        地址仍包含 {"{project}"} 或 {"{location}"}，请先在上方填写 GCP 项目 ID 或导入服务账号 JSON。
                      </span>
                    ) : null}
                  </div>
                </>
              ) : (
                <>
                  <div className="ag-field" style={{ gridColumn: "1 / -1" }}>
                    <label>API Endpoint</label>
                    <input
                      value={endpoint}
                      spellCheck={false}
                      onChange={(e) => setEndpoint(e.target.value)}
                      placeholder={SDK_DEFAULT_ENDPOINTS[sdk] || "https://api.openai.com/v1/chat/completions"}
                    />
                  </div>
                  <div className="ag-field" style={{ gridColumn: "1 / -1" }}>
                    <label>
                      API Key{" "}
                      {!clearSavedKey && selectedProvider?.hasApiKey
                        ? `（已保存：${selectedProvider.keyHint}，留空保持不变）`
                        : ""}
                    </label>
                    <div className="ag-input-row">
                      <input
                        type={showKey ? "text" : "password"}
                        value={apiKey}
                        autoComplete="off"
                        spellCheck={false}
                        onChange={(e) => {
                          setClearSavedKey(false);
                          setApiKey(e.target.value);
                        }}
                        placeholder={
                          !clearSavedKey && selectedProvider?.hasApiKey
                            ? "留空则继续使用已保存的密钥"
                            : "输入 API Key"
                        }
                      />
                      <button
                        type="button"
                        className="mini"
                        onClick={() => setShowKey((v) => !v)}
                      >
                        {showKey ? "隐藏" : "显示"}
                      </button>
                    </div>
                  </div>
                  {sdk === "gemini" ? (
                    <div className="ag-field" style={{ gridColumn: "1 / -1" }}>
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
                        写入 Gemini generateContent 的 safetySettings（如遇安全过滤可设为 BLOCK_NONE 或 OFF）。
                      </span>
                    </div>
                  ) : null}
                </>
              )}
            </div>

            <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
              <label style={{ display: "inline-flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
                启用该供应商
              </label>
              <button
                type="button"
                className="mini"
                disabled={fetching}
                onClick={() => void fetchRemoteModels()}
              >
                <RefreshCw style={{ width: 12, height: 12, verticalAlign: "middle", marginRight: 4 }} />
                {fetching ? "拉取中…" : "拉取远程模型列表"}
              </button>
              <button type="button" className="btn btn-primary" style={{ marginLeft: "auto" }} onClick={() => void saveProvider()}>
                保存供应商
              </button>
              {selectedId ? (
                <button type="button" className="mini mini-danger" onClick={() => void deleteProvider(selectedId)}>
                  <Trash2 style={{ width: 12, height: 12 }} />
                </button>
              ) : null}
            </div>

            <div className="ag-field">
              <label>可用模型（{models.length}）</label>
              <div style={{ display: "flex", gap: 6 }}>
                <input
                  style={{ flex: 1 }}
                  value={newModelId}
                  onChange={(e) => setNewModelId(e.target.value)}
                  placeholder="手动输入模型 ID，如 gpt-4.1 或 claude-sonnet-4"
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      addManualModel();
                    }
                  }}
                />
                <button type="button" className="mini" onClick={addManualModel}>
                  添加模型
                </button>
              </div>
              <div className="ag-model-chips">
                {models.map((m) => (
                  <span key={m.id} className="ag-model-chip">
                    <span>{m.id}</span>
                    <button
                      type="button"
                      title="移除"
                      onClick={() => setModels(models.filter((x) => x.id !== m.id))}
                    >
                      ×
                    </button>
                  </span>
                ))}
              </div>
            </div>
          </div>
        </div>
      </Card>

      {settings ? (
        <Card title="默认对话参数与附加系统提示词">
          <div className="ag-form-grid">
            <div className="ag-field">
              <label>上下文携带轮数</label>
              <input
                type="number"
                min={1}
                max={100}
                value={settings.historyTurns}
                onChange={(e) =>
                  setSettings({ ...settings, historyTurns: Number(e.target.value) || 12 })
                }
              />
            </div>
            <div className="ag-field">
              <label>429 限流自动重试次数</label>
              <input
                type="number"
                min={0}
                max={20}
                value={settings.maxRetries}
                onChange={(e) =>
                  setSettings({ ...settings, maxRetries: Number(e.target.value) || 0 })
                }
              />
            </div>
            <div className="ag-field" style={{ gridColumn: "1 / -1" }}>
              <label style={{ display: "inline-flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                <input
                  type="checkbox"
                  checked={Boolean(settings.defaultParams?.thinkingEnabled)}
                  onChange={(e) =>
                    setSettings({
                      ...settings,
                      defaultParams: {
                        ...(settings.defaultParams ?? {}),
                        thinkingEnabled: e.target.checked,
                      },
                    })
                  }
                />
                新建会话默认开启深度思考（具体强度按所选供应商 SDK 在输入框下栏切换）
              </label>
            </div>
            <div className="ag-field" style={{ gridColumn: "1 / -1" }}>
              <label>附加全局系统提示词（会追加到内置工作台提示词之后）</label>
              <textarea
                rows={3}
                value={settings.systemPrompt}
                onChange={(e) => setSettings({ ...settings, systemPrompt: e.target.value })}
                placeholder="例如：默认偏好赛璐璐厚涂风格，回答用简洁中文…"
              />
            </div>
          </div>
          <div style={{ marginTop: 10, display: "flex", justifyContent: "flex-end" }}>
            <button
              type="button"
              className="btn"
              onClick={() =>
                void saveSettingsPatch({
                  historyTurns: settings.historyTurns,
                  maxRetries: settings.maxRetries,
                  systemPrompt: settings.systemPrompt,
                  defaultParams: settings.defaultParams,
                })
              }
            >
              保存对话参数
            </button>
          </div>
        </Card>
      ) : null}

      <Card title="精选工具池开关（共 9 项）">
        <div className="ag-tool-grid">
          {tools.map((tool) => (
            <div key={tool.name} className="ag-tool-opt">
              <div>
                <strong>{tool.name}</strong>
                <p>{tool.description}</p>
              </div>
              <input
                type="checkbox"
                checked={!tool.disabled}
                onChange={() => toggleTool(tool.name, tool.disabled)}
              />
            </div>
          ))}
        </div>
      </Card>

      <Card title="自定义子代理（供 Agent 工具派发）">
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
              placeholder="擅长分析图库画师并组合权重"
            />
          </div>
          <div className="ag-field" style={{ gridColumn: "1 / -1" }}>
            <label>专属系统提示词</label>
            <textarea
              rows={2}
              value={newAgentPrompt}
              onChange={(e) => setNewAgentPrompt(e.target.value)}
            />
          </div>
        </div>
        <div style={{ marginTop: 8, display: "flex", justifyContent: "flex-end" }}>
          <button type="button" className="mini" onClick={() => void createCustomAgent()}>
            添加子代理
          </button>
        </div>
        {customAgents.length > 0 ? (
          <div className="ag-model-chips" style={{ marginTop: 10 }}>
            {customAgents.map((a) => (
              <span key={a.agentType} className="ag-model-chip">
                <span>{a.name}</span>
                <button
                  type="button"
                  title="删除"
                  onClick={() =>
                    void agentApi.deleteCustomAgent(a.agentType).then(() => refreshAll())
                  }
                >
                  ×
                </button>
              </span>
            ))}
          </div>
        ) : null}
      </Card>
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
    </>
  );
}
