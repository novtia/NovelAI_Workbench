import { useMemo, useState } from "react";
import {
  ArrowLeft,
  ChevronDown,
  ChevronRight,
  Code2,
  Eye,
  Lock,
  Plus,
  RotateCcw,
  Save,
  Search,
  SlidersHorizontal,
  Trash2,
  type LucideIcon,
} from "lucide-react";
import type { AgentToolSpecDto, ToolCustomConfig, ToolReturnMode } from "@/api/agent";
import { Switch } from "./controls";

type SchemaParam = {
  name: string;
  type: string;
  description: string;
  required: boolean;
  enumValues?: unknown[];
  minimum?: number;
  maximum?: number;
};

function normalizeConfig(raw?: ToolCustomConfig): Required<
  Pick<
    ToolCustomConfig,
    | "disabledParams"
    | "paramDescriptions"
    | "paramDefaults"
    | "lockedParams"
    | "returnMode"
    | "disabledReturnFields"
    | "allowedReturnFields"
  >
> & {
  descriptionOverride: string;
  returnImages: boolean | null;
  extraReturnNote: string;
} {
  return {
    descriptionOverride: raw?.descriptionOverride ?? "",
    disabledParams: Array.isArray(raw?.disabledParams) ? [...raw!.disabledParams] : [],
    paramDescriptions: raw?.paramDescriptions ? { ...raw.paramDescriptions } : {},
    paramDefaults: raw?.paramDefaults ? { ...raw.paramDefaults } : {},
    lockedParams: Array.isArray(raw?.lockedParams) ? [...raw!.lockedParams] : [],
    returnImages: typeof raw?.returnImages === "boolean" ? raw.returnImages : null,
    returnMode: raw?.returnMode === "whitelist" ? "whitelist" : "filter",
    disabledReturnFields: Array.isArray(raw?.disabledReturnFields) ? [...raw!.disabledReturnFields] : [],
    allowedReturnFields: Array.isArray(raw?.allowedReturnFields) ? [...raw!.allowedReturnFields] : [],
    extraReturnNote: raw?.extraReturnNote ?? "",
  };
}

function compactConfig(draft: ReturnType<typeof normalizeConfig>): ToolCustomConfig {
  const out: ToolCustomConfig = {};
  if (draft.descriptionOverride.trim()) out.descriptionOverride = draft.descriptionOverride.trim();
  if (draft.disabledParams.length > 0) out.disabledParams = draft.disabledParams;
  const cleanDescs: Record<string, string> = {};
  for (const [k, v] of Object.entries(draft.paramDescriptions)) {
    if (v.trim()) cleanDescs[k] = v.trim();
  }
  if (Object.keys(cleanDescs).length > 0) out.paramDescriptions = cleanDescs;
  if (Object.keys(draft.paramDefaults).length > 0) out.paramDefaults = draft.paramDefaults;
  const cleanLocked = draft.lockedParams.filter((k) => k in draft.paramDefaults);
  if (cleanLocked.length > 0) out.lockedParams = cleanLocked;
  if (draft.returnImages === false) out.returnImages = false;
  if (draft.returnMode === "whitelist") {
    out.returnMode = "whitelist";
    if (draft.allowedReturnFields.length > 0) out.allowedReturnFields = draft.allowedReturnFields;
  } else if (draft.disabledReturnFields.length > 0) {
    out.disabledReturnFields = draft.disabledReturnFields;
  }
  if (draft.extraReturnNote.trim()) out.extraReturnNote = draft.extraReturnNote.trim();
  return out;
}

export function isToolCustomized(cfg?: ToolCustomConfig): boolean {
  if (!cfg) return false;
  return Boolean(
    (cfg.descriptionOverride && cfg.descriptionOverride.trim()) ||
      (cfg.disabledParams && cfg.disabledParams.length > 0) ||
      (cfg.paramDescriptions && Object.keys(cfg.paramDescriptions).length > 0) ||
      (cfg.paramDefaults && Object.keys(cfg.paramDefaults).length > 0) ||
      (cfg.lockedParams && cfg.lockedParams.length > 0) ||
      cfg.returnImages === false ||
      cfg.returnMode === "whitelist" ||
      (cfg.disabledReturnFields && cfg.disabledReturnFields.length > 0) ||
      (cfg.allowedReturnFields && cfg.allowedReturnFields.length > 0) ||
      (cfg.extraReturnNote && cfg.extraReturnNote.trim()),
  );
}

export function summarizeToolCustomization(cfg?: ToolCustomConfig): string {
  if (!cfg) return "";
  const parts: string[] = [];
  if (cfg.disabledParams?.length) parts.push(`隐藏 ${cfg.disabledParams.length} 入参`);
  if (cfg.lockedParams?.length) parts.push(`锁定 ${cfg.lockedParams.length} 项`);
  else if (cfg.paramDefaults && Object.keys(cfg.paramDefaults).length) {
    parts.push(`${Object.keys(cfg.paramDefaults).length} 默认值`);
  }
  if (cfg.returnImages === false) parts.push("禁回传图片");
  if (cfg.returnMode === "whitelist") {
    parts.push(`仅返回 ${cfg.allowedReturnFields?.length ?? 0} 字段`);
  } else if (cfg.disabledReturnFields?.length) {
    parts.push(`排除 ${cfg.disabledReturnFields.length} 返回项`);
  }
  if (cfg.descriptionOverride?.trim()) parts.push("自定义说明");
  return parts.join(" · ");
}

function extractSchemaParams(schema: Record<string, unknown>): SchemaParam[] {
  const props =
    schema && typeof schema.properties === "object" && schema.properties
      ? (schema.properties as Record<string, Record<string, unknown>>)
      : {};
  const requiredSet = new Set(
    Array.isArray(schema?.required)
      ? schema.required.filter((x): x is string => typeof x === "string")
      : [],
  );
  return Object.entries(props).map(([name, def]) => {
    const rawType = def?.type;
    const type = Array.isArray(rawType)
      ? rawType.join(" | ")
      : typeof rawType === "string"
        ? rawType
        : "any";
    return {
      name,
      type,
      description: typeof def?.description === "string" ? def.description : "",
      required: requiredSet.has(name),
      enumValues: Array.isArray(def?.enum) ? def.enum : undefined,
      minimum: typeof def?.minimum === "number" ? def.minimum : undefined,
      maximum: typeof def?.maximum === "number" ? def.maximum : undefined,
    };
  });
}

function previewEffectiveSchema(
  schema: Record<string, unknown>,
  draft: ReturnType<typeof normalizeConfig>,
): Record<string, unknown> {
  const cloned = JSON.parse(JSON.stringify(schema || {})) as Record<string, unknown>;
  const disabled = new Set(draft.disabledParams);
  if (cloned.properties && typeof cloned.properties === "object") {
    const props = cloned.properties as Record<string, Record<string, unknown>>;
    for (const k of disabled) {
      delete props[k];
    }
    for (const [k, desc] of Object.entries(draft.paramDescriptions)) {
      if (desc.trim() && !disabled.has(k) && props[k] && typeof props[k] === "object") {
        props[k].description = desc.trim();
      }
    }
  }
  if (Array.isArray(cloned.required)) {
    cloned.required = cloned.required.filter(
      (k) => typeof k !== "string" || !disabled.has(k),
    );
  }
  return cloned;
}

export function AgentToolDetailView({
  tool,
  title,
  category,
  Icon,
  onBack,
  onToggleEnabled,
  onSaveConfig,
}: {
  tool: AgentToolSpecDto;
  title: string;
  category: string;
  Icon: LucideIcon;
  onBack: () => void;
  onToggleEnabled: () => void;
  onSaveConfig: (toolName: string, nextConfig: ToolCustomConfig) => Promise<void>;
}) {
  const [draft, setDraft] = useState(() => normalizeConfig(tool.config));
  const [paramQuery, setParamQuery] = useState("");
  const [expandedParams, setExpandedParams] = useState<Record<string, boolean>>({});
  const [jsonInputs, setJsonInputs] = useState<Record<string, string>>({});
  const [jsonErrors, setJsonErrors] = useState<Record<string, string>>({});
  const [customReturnPath, setCustomReturnPath] = useState("");
  const [schemaOpen, setSchemaOpen] = useState(false);
  const [saving, setSaving] = useState(false);

  const allParams = useMemo(() => extractSchemaParams(tool.schema), [tool.schema]);
  const filteredParams = useMemo(() => {
    const q = paramQuery.trim().toLowerCase();
    if (!q) return allParams;
    return allParams.filter(
      (p) => p.name.toLowerCase().includes(q) || p.description.toLowerCase().includes(q),
    );
  }, [allParams, paramQuery]);

  const disabledParamSet = useMemo(() => new Set(draft.disabledParams), [draft.disabledParams]);
  const lockedParamSet = useMemo(() => new Set(draft.lockedParams), [draft.lockedParams]);
  const enabledParamCount = allParams.length - allParams.filter((p) => disabledParamSet.has(p.name)).length;

  const presetFieldKeys = useMemo(() => new Set(tool.outputFields.map((f) => f.key)), [tool.outputFields]);
  const extraCustomReturnKeys = useMemo(() => {
    const set = new Set<string>();
    for (const k of draft.disabledReturnFields) {
      if (!presetFieldKeys.has(k)) set.add(k);
    }
    for (const k of draft.allowedReturnFields) {
      if (!presetFieldKeys.has(k)) set.add(k);
    }
    return Array.from(set);
  }, [draft.disabledReturnFields, draft.allowedReturnFields, presetFieldKeys]);

  const effectiveSchema = useMemo(
    () => previewEffectiveSchema(tool.schema, draft),
    [tool.schema, draft],
  );

  const baselineJson = useMemo(() => JSON.stringify(compactConfig(normalizeConfig(tool.config))), [tool.config]);
  const currentCompact = useMemo(() => compactConfig(draft), [draft]);
  const dirty = JSON.stringify(currentCompact) !== baselineJson;
  const hasJsonError = Object.values(jsonErrors).some(Boolean);

  const toggleParamEnabled = (name: string) => {
    setDraft((d) => {
      const next = new Set(d.disabledParams);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return { ...d, disabledParams: Array.from(next) };
    });
  };

  const enableAllParams = () => {
    setDraft((d) => ({ ...d, disabledParams: [] }));
  };

  const keepOnlyRequiredParams = () => {
    const optionalNames = allParams.filter((p) => !p.required).map((p) => p.name);
    setDraft((d) => ({ ...d, disabledParams: optionalNames }));
  };

  const setParamDesc = (name: string, desc: string) => {
    setDraft((d) => {
      const next = { ...d.paramDescriptions };
      if (!desc) delete next[name];
      else next[name] = desc;
      return { ...d, paramDescriptions: next };
    });
  };

  const setParamDefault = (name: string, value: unknown | undefined) => {
    setDraft((d) => {
      const nextDefaults = { ...d.paramDefaults };
      let nextLocked = d.lockedParams;
      if (value === undefined) {
        delete nextDefaults[name];
        nextLocked = d.lockedParams.filter((k) => k !== name);
      } else {
        nextDefaults[name] = value;
      }
      return { ...d, paramDefaults: nextDefaults, lockedParams: nextLocked };
    });
  };

  const toggleParamLocked = (name: string) => {
    setDraft((d) => {
      if (!(name in d.paramDefaults)) return d;
      const next = new Set(d.lockedParams);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return { ...d, lockedParams: Array.from(next) };
    });
  };

  const setReturnMode = (mode: ToolReturnMode) => {
    setDraft((d) => {
      if (d.returnMode === mode) return d;
      if (mode === "whitelist" && d.allowedReturnFields.length === 0) {
        // 切入白名单模式时默认勾选当前未被排除的预设字段，减少手动重勾负担
        const excluded = new Set(d.disabledReturnFields);
        const initialAllowed = tool.outputFields
          .map((f) => f.key)
          .filter((k) => !excluded.has(k));
        return { ...d, returnMode: mode, allowedReturnFields: initialAllowed };
      }
      return { ...d, returnMode: mode };
    });
  };

  const isReturnFieldEnabled = (key: string): boolean => {
    if (draft.returnMode === "whitelist") {
      return draft.allowedReturnFields.includes(key);
    }
    return !draft.disabledReturnFields.includes(key);
  };

  const toggleReturnField = (key: string) => {
    setDraft((d) => {
      if (d.returnMode === "whitelist") {
        const next = new Set(d.allowedReturnFields);
        if (next.has(key)) next.delete(key);
        else next.add(key);
        return { ...d, allowedReturnFields: Array.from(next) };
      }
      const next = new Set(d.disabledReturnFields);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return { ...d, disabledReturnFields: Array.from(next) };
    });
  };

  const addCustomReturnField = () => {
    const clean = customReturnPath.trim();
    if (!clean) return;
    setDraft((d) => {
      if (d.returnMode === "whitelist") {
        const next = new Set(d.allowedReturnFields);
        next.add(clean);
        return { ...d, allowedReturnFields: Array.from(next) };
      }
      const next = new Set(d.disabledReturnFields);
      next.add(clean);
      return { ...d, disabledReturnFields: Array.from(next) };
    });
    setCustomReturnPath("");
  };

  const removeCustomReturnField = (key: string) => {
    setDraft((d) => ({
      ...d,
      disabledReturnFields: d.disabledReturnFields.filter((k) => k !== key),
      allowedReturnFields: d.allowedReturnFields.filter((k) => k !== key),
    }));
  };

  const handleReset = async () => {
    const empty = normalizeConfig(undefined);
    setDraft(empty);
    setJsonInputs({});
    setJsonErrors({});
    setSaving(true);
    try {
      await onSaveConfig(tool.name, {});
    } finally {
      setSaving(false);
    }
  };

  const handleSave = async () => {
    if (hasJsonError || saving) return;
    setSaving(true);
    try {
      await onSaveConfig(tool.name, currentCompact);
    } finally {
      setSaving(false);
    }
  };

  const renderDefaultEditor = (param: SchemaParam) => {
    const hasVal = param.name in draft.paramDefaults;
    const val = draft.paramDefaults[param.name];

    if (param.enumValues && param.enumValues.length > 0) {
      const strVal = hasVal ? String(val) : "";
      return (
        <select
          className="ag-select"
          value={strVal}
          onChange={(e) => {
            const raw = e.target.value;
            if (!raw) {
              setParamDefault(param.name, undefined);
              return;
            }
            const matched = param.enumValues!.find((ev) => String(ev) === raw);
            setParamDefault(param.name, matched ?? raw);
          }}
        >
          <option value="">（不设默认值）</option>
          {param.enumValues.map((ev) => (
            <option key={String(ev)} value={String(ev)}>
              {String(ev)}
            </option>
          ))}
        </select>
      );
    }

    if (param.type === "boolean") {
      const strVal = !hasVal ? "" : val ? "true" : "false";
      return (
        <select
          className="ag-select"
          value={strVal}
          onChange={(e) => {
            if (!e.target.value) setParamDefault(param.name, undefined);
            else setParamDefault(param.name, e.target.value === "true");
          }}
        >
          <option value="">（不设默认值）</option>
          <option value="true">true（开启）</option>
          <option value="false">false（关闭）</option>
        </select>
      );
    }

    if (param.type === "integer" || param.type === "number") {
      return (
        <input
          type="number"
          className="ag-input"
          placeholder={
            param.minimum !== undefined || param.maximum !== undefined
              ? `留空不设默认（范围 ${param.minimum ?? "-∞"} ~ ${param.maximum ?? "+∞"}）`
              : "留空不设默认"
          }
          value={hasVal ? String(val) : ""}
          step={param.type === "integer" ? 1 : "any"}
          min={param.minimum}
          max={param.maximum}
          onChange={(e) => {
            const raw = e.target.value.trim();
            if (!raw) {
              setParamDefault(param.name, undefined);
              return;
            }
            const num = param.type === "integer" ? parseInt(raw, 10) : parseFloat(raw);
            if (!Number.isNaN(num)) setParamDefault(param.name, num);
          }}
        />
      );
    }

    if (param.type === "array" || param.type === "object") {
      const rawText =
        param.name in jsonInputs
          ? jsonInputs[param.name]
          : hasVal
            ? JSON.stringify(val, null, 2)
            : "";
      return (
        <div className="ag-td-json-wrap">
          <textarea
            className="ag-textarea-s ag-td-mono"
            rows={2}
            placeholder={`留空不设默认；可填合法 JSON ${param.type === "array" ? "[...]" : "{...}"}`}
            value={rawText}
            onChange={(e) => {
              const txt = e.target.value;
              setJsonInputs((m) => ({ ...m, [param.name]: txt }));
              if (!txt.trim()) {
                setJsonErrors((m) => ({ ...m, [param.name]: "" }));
                setParamDefault(param.name, undefined);
                return;
              }
              try {
                const parsed = JSON.parse(txt);
                setJsonErrors((m) => ({ ...m, [param.name]: "" }));
                setParamDefault(param.name, parsed);
              } catch (err) {
                setJsonErrors((m) => ({
                  ...m,
                  [param.name]: `JSON 语法错误：${(err as Error).message}`,
                }));
              }
            }}
          />
          {jsonErrors[param.name] ? (
            <div className="ag-td-err">{jsonErrors[param.name]}</div>
          ) : null}
        </div>
      );
    }

    return (
      <input
        type="text"
        className="ag-input"
        placeholder="留空不设默认"
        value={hasVal ? String(val) : ""}
        onChange={(e) => {
          const raw = e.target.value;
          if (!raw) setParamDefault(param.name, undefined);
          else setParamDefault(param.name, raw);
        }}
      />
    );
  };

  return (
    <div className="ag-td-root">
      {/* 顶部返回与操作栏 */}
      <div className="ag-td-bar">
        <button type="button" className="mini" onClick={onBack}>
          <ArrowLeft style={{ width: 13, height: 13, verticalAlign: "-2px", marginRight: 4 }} />
          返回工具列表
        </button>

        <div className="ag-td-identity">
          <span className="ag-td-ico" aria-hidden="true">
            <Icon />
          </span>
          <strong>{title}</strong>
          <code className="ag-tool-id">{tool.name}</code>
          <span className="ag-tool-cat">{category}</span>
          {tool.readOnly ? <span className="ag-tool-cat">只读</span> : null}
        </div>

        <div className="ag-td-ops">
          <div className="ag-td-enable">
            <span>{tool.disabled ? "已禁用" : "已启用"}</span>
            <Switch
              checked={!tool.disabled}
              onChange={onToggleEnabled}
              label={`切换工具 ${title}`}
            />
          </div>
          <button
            type="button"
            className="mini"
            disabled={saving || (!isToolCustomized(currentCompact) && !isToolCustomized(tool.config))}
            onClick={() => void handleReset()}
            title="清空全部自定义入参与返回规则，恢复内置默认"
          >
            <RotateCcw style={{ width: 12, height: 12, verticalAlign: "-2px", marginRight: 4 }} />
            恢复默认
          </button>
          <button
            type="button"
            className="btn btn-primary mini"
            disabled={!dirty || saving || hasJsonError}
            onClick={() => void handleSave()}
          >
            <Save style={{ width: 12, height: 12, verticalAlign: "-2px", marginRight: 4 }} />
            {saving ? "保存中…" : dirty ? "保存配置" : "已保存"}
          </button>
        </div>
      </div>

      {/* 1. 工具说明覆盖 */}
      <section className="ag-td-sec">
        <div className="ag-td-sec-head">
          <div>
            <h4>工具说明（暴露给大模型）</h4>
            <p className="ag-td-hint">
              留空则使用内置说明；自定义说明可直接影响大模型何时及如何调用该工具。
            </p>
          </div>
          <div className="ag-td-sec-ops">
            <button
              type="button"
              className="mini"
              onClick={() =>
                setDraft((d) => ({ ...d, descriptionOverride: tool.builtinDescription }))
              }
            >
              填入内置说明
            </button>
            {draft.descriptionOverride ? (
              <button
                type="button"
                className="mini"
                onClick={() => setDraft((d) => ({ ...d, descriptionOverride: "" }))}
              >
                恢复内置
              </button>
            ) : null}
          </div>
        </div>
        <textarea
          className="ag-textarea-s"
          rows={3}
          placeholder={tool.builtinDescription}
          value={draft.descriptionOverride}
          onChange={(e) =>
            setDraft((d) => ({ ...d, descriptionOverride: e.target.value }))
          }
        />
      </section>

      {/* 2. 入参字段自由控制 */}
      <section className="ag-td-sec">
        <div className="ag-td-sec-head">
          <div>
            <h4>
              <SlidersHorizontal style={{ width: 13, height: 13, verticalAlign: "-2px", marginRight: 6 }} />
              入参字段控制（已开启 {enabledParamCount} / {allParams.length}）
            </h4>
            <p className="ag-td-hint">
              关闭字段后会从大模型 Schema 中隐藏并在执行前剥离；展开字段可覆盖说明、设置默认值或强制锁定。
            </p>
          </div>
          <div className="ag-td-sec-ops">
            <div className="ag-td-search">
              <Search />
              <input
                type="text"
                placeholder="筛选入参…"
                value={paramQuery}
                onChange={(e) => setParamQuery(e.target.value)}
              />
            </div>
            <button
              type="button"
              className="mini"
              disabled={draft.disabledParams.length === 0}
              onClick={enableAllParams}
            >
              全部开启
            </button>
            {allParams.some((p) => !p.required) ? (
              <button type="button" className="mini" onClick={keepOnlyRequiredParams}>
                仅留必填
              </button>
            ) : null}
          </div>
        </div>

        {allParams.length === 0 ? (
          <div className="ag-td-empty">该工具无需传入参数。</div>
        ) : (
          <div className="ag-td-param-list">
            {filteredParams.map((param) => {
              const enabled = !disabledParamSet.has(param.name);
              const expanded = Boolean(expandedParams[param.name]);
              const hasDefault = param.name in draft.paramDefaults;
              const isLocked = lockedParamSet.has(param.name) && hasDefault;
              const hasCustomDesc = Boolean(draft.paramDescriptions[param.name]?.trim());

              return (
                <div
                  key={param.name}
                  className={`ag-td-param${enabled ? "" : " is-off"}${expanded ? " is-open" : ""}`}
                >
                  <div className="ag-td-param-head">
                    <button
                      type="button"
                      className="ag-td-param-toggle"
                      onClick={() =>
                        setExpandedParams((m) => ({ ...m, [param.name]: !m[param.name] }))
                      }
                    >
                      {expanded ? <ChevronDown /> : <ChevronRight />}
                      <code className="ag-td-param-name">{param.name}</code>
                      <span className="ag-td-badge">{param.type}</span>
                      {param.required ? <span className="ag-td-badge is-req">必填</span> : null}
                      {hasCustomDesc ? <span className="ag-td-badge is-custom">改写说明</span> : null}
                      {isLocked ? (
                        <span className="ag-td-badge is-lock">
                          <Lock style={{ width: 10, height: 10 }} />
                          锁定
                        </span>
                      ) : hasDefault ? (
                        <span className="ag-td-badge is-custom">有默认</span>
                      ) : null}
                      <span className="ag-td-param-brief">
                        {draft.paramDescriptions[param.name]?.trim() || param.description || "无说明"}
                      </span>
                    </button>
                    <Switch
                      checked={enabled}
                      onChange={() => toggleParamEnabled(param.name)}
                      label={`开关入参 ${param.name}`}
                    />
                  </div>

                  {expanded ? (
                    <div className="ag-td-param-body">
                      <div className="ag-td-field-row">
                        <label>字段说明覆盖（留空用内置）</label>
                        <textarea
                          className="ag-textarea-s"
                          rows={2}
                          placeholder={param.description || "输入给大模型看的字段说明"}
                          value={draft.paramDescriptions[param.name] ?? ""}
                          onChange={(e) => setParamDesc(param.name, e.target.value)}
                        />
                      </div>
                      <div className="ag-td-field-row">
                        <div className="ag-td-field-label-bar">
                          <label>默认值 / 强制锁定值</label>
                          <label className="ag-td-lock-check">
                            <input
                              type="checkbox"
                              disabled={!hasDefault}
                              checked={isLocked}
                              onChange={() => toggleParamLocked(param.name)}
                            />
                            <span>强制锁定（无论模型传什么都覆盖为此值）</span>
                          </label>
                        </div>
                        {renderDefaultEditor(param)}
                      </div>
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* 3. 返回内容自由控制 */}
      <section className="ag-td-sec">
        <div className="ag-td-sec-head">
          <div>
            <h4>
              <Eye style={{ width: 13, height: 13, verticalAlign: "-2px", marginRight: 6 }} />
              返回内容控制（回传给大模型）
            </h4>
            <p className="ag-td-hint">
              精细控制该工具执行完成后回传给大模型的视觉附件与 JSON 字段；仅影响模型上下文，前端聊天气泡展示不受影响。
            </p>
          </div>
          <div className="ag-td-mode-seg">
            <button
              type="button"
              className={`mini${draft.returnMode === "filter" ? " active" : ""}`}
              onClick={() => setReturnMode("filter")}
            >
              黑名单排除
            </button>
            <button
              type="button"
              className={`mini${draft.returnMode === "whitelist" ? " active" : ""}`}
              onClick={() => setReturnMode("whitelist")}
            >
              白名单仅留
            </button>
          </div>
        </div>

        {tool.supportsImageReturn ? (
          <div className="ag-td-img-row">
            <div>
              <strong>向模型返回视觉图片附件</strong>
              <p className="ag-td-hint">
                关闭后模型不再看到该工具生成的图片像素（可大幅节省视觉 Token 或适配纯文本模型），前端聊天窗口仍正常展示图片。
              </p>
            </div>
            <Switch
              checked={draft.returnImages !== false}
              onChange={() =>
                setDraft((d) => ({
                  ...d,
                  returnImages: d.returnImages === false ? null : false,
                }))
              }
              label="向模型返回视觉图片附件"
            />
          </div>
        ) : null}

        <div className="ag-td-ret-list">
          {tool.outputFields.map((f) => {
            const on = isReturnFieldEnabled(f.key);
            return (
              <div key={f.key} className={`ag-td-ret-item${on ? "" : " is-off"}`}>
                <div className="ag-td-ret-info">
                  <div className="ag-td-ret-top">
                    <strong>{f.label}</strong>
                    <code className="ag-td-param-name">{f.key}</code>
                  </div>
                  <span className="ag-td-ret-desc">{f.description}</span>
                </div>
                <Switch
                  checked={on}
                  onChange={() => toggleReturnField(f.key)}
                  label={`切换返回字段 ${f.key}`}
                />
              </div>
            );
          })}

          {extraCustomReturnKeys.map((key) => {
            const on = isReturnFieldEnabled(key);
            return (
              <div key={key} className={`ag-td-ret-item${on ? "" : " is-off"}`}>
                <div className="ag-td-ret-info">
                  <div className="ag-td-ret-top">
                    <strong>自定义路径</strong>
                    <code className="ag-td-param-name">{key}</code>
                  </div>
                  <span className="ag-td-ret-desc">
                    {draft.returnMode === "whitelist" ? "白名单保留路径" : "黑名单排除路径"}
                  </span>
                </div>
                <div className="ag-td-ret-ops">
                  <Switch
                    checked={on}
                    onChange={() => toggleReturnField(key)}
                    label={`切换自定义返回路径 ${key}`}
                  />
                  <button
                    type="button"
                    className="icon-btn"
                    title="移除该自定义路径"
                    onClick={() => removeCustomReturnField(key)}
                  >
                    <Trash2 style={{ width: 12, height: 12 }} />
                  </button>
                </div>
              </div>
            );
          })}
        </div>

        <div className="ag-td-add-path">
          <input
            type="text"
            className="ag-input"
            placeholder="添加自定义字段路径（支持点分与数组通配，如 form.uc、images[].url）"
            value={customReturnPath}
            onChange={(e) => setCustomReturnPath(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                addCustomReturnField();
              }
            }}
          />
          <button
            type="button"
            className="mini"
            disabled={!customReturnPath.trim()}
            onClick={addCustomReturnField}
          >
            <Plus style={{ width: 12, height: 12, verticalAlign: "-2px", marginRight: 3 }} />
            {draft.returnMode === "whitelist" ? "加入白名单" : "加入排除项"}
          </button>
        </div>

        <div className="ag-td-field-row" style={{ marginTop: 10 }}>
          <label>附加返回提示语（可选，成功返回给模型时自动附带在 customNote 中）</label>
          <textarea
            className="ag-textarea-s"
            rows={2}
            placeholder="留空不附加；例如：生成完成后直接总结要点，无需重复贴出整段提示词。"
            value={draft.extraReturnNote}
            onChange={(e) => setDraft((d) => ({ ...d, extraReturnNote: e.target.value }))}
          />
        </div>
      </section>

      {/* 4. 实时 Schema 预览 */}
      <section className="ag-td-sec">
        <button
          type="button"
          className="ag-td-schema-toggle"
          onClick={() => setSchemaOpen((v) => !v)}
        >
          {schemaOpen ? <ChevronDown /> : <ChevronRight />}
          <Code2 />
          <span>实时 Schema 预览（发给大模型的最终入参定义）</span>
        </button>
        {schemaOpen ? (
          <pre className="ag-td-schema-pre">{JSON.stringify(effectiveSchema, null, 2)}</pre>
        ) : null}
      </section>
    </div>
  );
}
