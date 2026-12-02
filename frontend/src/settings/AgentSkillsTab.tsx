import { useCallback, useEffect, useState } from "react";
import {
  BookOpen,
  FilePlus,
  FileText,
  FolderOpen,
  Plus,
  RefreshCw,
  Save,
  Sparkles,
  Trash2,
} from "lucide-react";
import { agentApi, type SkillDetail, type SkillSummary } from "@/api/agent";
import { confirmDialog } from "@/state/confirm";
import { pushToast } from "@/state/toast";
import { Switch } from "./controls";

type SkillDraft = {
  id: string;
  isNew: boolean;
  name: string;
  description: string;
  enabled: boolean;
  alwaysOn: boolean;
  tagsText: string;
  body: string;
};

const EMPTY_DRAFT: SkillDraft = {
  id: "",
  isNew: true,
  name: "",
  description: "",
  enabled: true,
  alwaysOn: false,
  tagsText: "",
  body: "# 技能指南\n\n## 适用场景\n- 说明什么时候应当遵循此技能\n\n## 执行步骤\n1. 第一步\n2. 第二步\n",
};

function detailToDraft(d: SkillDetail): SkillDraft {
  return {
    id: d.summary.id,
    isNew: false,
    name: d.summary.name,
    description: d.summary.description,
    enabled: d.summary.enabled,
    alwaysOn: d.summary.alwaysOn,
    tagsText: d.summary.tags.join(", "),
    body: d.body,
  };
}

export function AgentSkillsTab({
  onCountChange,
}: {
  onCountChange?: (enabledCount: number, totalCount: number) => void;
}) {
  const [rootDir, setRootDir] = useState("");
  const [skills, setSkills] = useState<SkillSummary[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<SkillDetail | null>(null);
  const [draft, setDraft] = useState<SkillDraft | null>(null);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);

  // Level 3 附属资源编辑状态
  const [activeResPath, setActiveResPath] = useState<string | null>(null);
  const [newResPath, setNewResPath] = useState("");
  const [resContent, setResContent] = useState("");
  const [resSaving, setResSaving] = useState(false);

  const loadList = useCallback(
    async (preferId?: string | null) => {
      setLoading(true);
      try {
        const res = await agentApi.listSkills();
        setRootDir(res.rootDir);
        setSkills(res.skills);
        onCountChange?.(
          res.skills.filter((s) => s.enabled).length,
          res.skills.length,
        );
        const target =
          preferId !== undefined
            ? preferId
            : selectedId && res.skills.some((s) => s.id === selectedId)
              ? selectedId
              : res.skills[0]?.id ?? null;
        if (target) {
          setSelectedId(target);
          const d = await agentApi.getSkill(target);
          setDetail(d);
          setDraft(detailToDraft(d));
          setActiveResPath(null);
          setResContent("");
        } else {
          setSelectedId(null);
          setDetail(null);
          setDraft(null);
          setActiveResPath(null);
          setResContent("");
        }
      } catch (e) {
        pushToast(`加载本地 Skills 失败：${(e as Error).message}`, "error");
      } finally {
        setLoading(false);
      }
    },
    [onCountChange, selectedId],
  );

  useEffect(() => {
    void loadList(undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const selectSkill = async (id: string) => {
    setSelectedId(id);
    setActiveResPath(null);
    setResContent("");
    try {
      const d = await agentApi.getSkill(id);
      setDetail(d);
      setDraft(detailToDraft(d));
    } catch (e) {
      pushToast(`读取 Skill 失败：${(e as Error).message}`, "error");
    }
  };

  const startCreate = () => {
    setSelectedId(null);
    setDetail(null);
    setActiveResPath(null);
    setResContent("");
    setDraft({ ...EMPTY_DRAFT });
  };

  const handleSave = async () => {
    if (!draft) return;
    const cleanId = draft.id.trim();
    if (!cleanId) {
      pushToast("请先填写 Skill ID（仅限字母、数字、-、_）", "error");
      return;
    }
    setSaving(true);
    try {
      const tags = draft.tagsText
        .split(/[,，]/)
        .map((t) => t.trim())
        .filter(Boolean);
      const saved = await agentApi.saveSkill({
        id: cleanId,
        name: draft.name.trim() || cleanId,
        description: draft.description.trim(),
        enabled: draft.enabled,
        alwaysOn: draft.alwaysOn,
        tags,
        body: draft.body,
      });
      pushToast(`已保存技能「${saved.summary.name}」`, "ok");
      await loadList(saved.summary.id);
    } catch (e) {
      pushToast(`保存 Skill 失败：${(e as Error).message}`, "error");
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async (skill: SkillSummary) => {
    const ok = await confirmDialog(
      `将永久删除本地目录 ${skill.dirPath} 及其全部附属文件。`,
      {
        title: `删除技能「${skill.name}」？`,
        confirmText: "删除",
      },
    );
    if (!ok) return;
    try {
      await agentApi.deleteSkill(skill.id);
      pushToast(`已删除技能「${skill.name}」`, "ok");
      await loadList(null);
    } catch (e) {
      pushToast(`删除 Skill 失败：${(e as Error).message}`, "error");
    }
  };

  const openResource = async (path: string) => {
    if (!detail) return;
    setActiveResPath(path);
    try {
      const text = await agentApi.readSkillResource(detail.summary.id, path);
      setResContent(text);
    } catch (e) {
      pushToast(`读取附属文件失败：${(e as Error).message}`, "error");
    }
  };

  const handleAddResource = async () => {
    if (!detail) return;
    const rel = newResPath.trim();
    if (!rel) return;
    setResSaving(true);
    try {
      const updated = await agentApi.saveSkillResource(
        detail.summary.id,
        rel,
        `# ${rel}\n\n在此编写按需读取的参考资料…\n`,
      );
      setDetail(updated);
      setNewResPath("");
      setActiveResPath(rel);
      setResContent(`# ${rel}\n\n在此编写按需读取的参考资料…\n`);
      pushToast(`已创建附属文件 ${rel}`, "ok");
    } catch (e) {
      pushToast(`创建附属文件失败：${(e as Error).message}`, "error");
    } finally {
      setResSaving(false);
    }
  };

  const handleSaveResource = async () => {
    if (!detail || !activeResPath) return;
    setResSaving(true);
    try {
      const updated = await agentApi.saveSkillResource(
        detail.summary.id,
        activeResPath,
        resContent,
      );
      setDetail(updated);
      pushToast(`已保存附属文件 ${activeResPath}`, "ok");
    } catch (e) {
      pushToast(`保存附属文件失败：${(e as Error).message}`, "error");
    } finally {
      setResSaving(false);
    }
  };

  const handleDeleteResource = async (rel: string) => {
    if (!detail) return;
    const ok = await confirmDialog(
      "删除后模型将无法再通过 ReadSkill 读取该文件。",
      {
        title: `删除附属文件 ${rel}？`,
        confirmText: "删除",
      },
    );
    if (!ok) return;
    try {
      const updated = await agentApi.deleteSkillResource(detail.summary.id, rel);
      setDetail(updated);
      if (activeResPath === rel) {
        setActiveResPath(null);
        setResContent("");
      }
      pushToast(`已删除附属文件 ${rel}`, "ok");
    } catch (e) {
      pushToast(`删除附属文件失败：${(e as Error).message}`, "error");
    }
  };

  const handleOpenDir = async () => {
    try {
      await agentApi.openSkillsDir();
    } catch (e) {
      pushToast(`打开目录失败：${(e as Error).message}`, "error");
    }
  };

  return (
    <section className="ag-prov-shell">
      <aside className="ag-prov-side">
        <div className="ag-prov-side-head">
          <span>本地 Skills ({skills.length})</span>
          <div style={{ display: "inline-flex", gap: 4 }}>
            <button
              type="button"
              className="mini"
              title="重新扫描本地 skills 目录"
              disabled={loading}
              onClick={() => void loadList(undefined)}
            >
              <RefreshCw />
            </button>
            <button
              type="button"
              className="mini"
              title={rootDir ? `打开本地目录：${rootDir}` : "打开本地 skills 目录"}
              onClick={() => void handleOpenDir()}
            >
              <FolderOpen />
            </button>
            <button type="button" className="mini" onClick={startCreate}>
              <Plus />
              新建
            </button>
          </div>
        </div>

        <div className="ag-prov-list">
          {skills.length === 0 ? (
            <div className="ag-empty-inline" style={{ padding: "12px 10px" }}>
              暂无本地技能。点击右上角「新建」，或点击文件夹图标直接放入 <code>&lt;id&gt;/SKILL.md</code>。
            </div>
          ) : (
            skills.map((s) => (
              <div
                key={s.id}
                role="button"
                tabIndex={0}
                className={`ag-prov-item${selectedId === s.id && !draft?.isNew ? " active" : ""}`}
                onClick={() => void selectSkill(s.id)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    void selectSkill(s.id);
                  }
                }}
              >
                <div className="ag-prov-item-top">
                  <span className="ag-prov-item-name">
                    {s.alwaysOn ? <Sparkles size={12} style={{ marginRight: 4 }} /> : <BookOpen size={12} style={{ marginRight: 4 }} />}
                    {s.name}
                  </span>
                  <span className={`ag-pill${s.enabled ? " ok" : ""}`}>
                    {!s.enabled ? "已停用" : s.alwaysOn ? "始终" : "按需"}
                  </span>
                </div>
                <div className="ag-prov-item-sub">
                  <code>{s.id}</code>
                  {s.resourceFiles.length > 0 ? ` · ${s.resourceFiles.length} 附属` : ""}
                </div>
              </div>
            ))
          )}
        </div>
      </aside>

      <div className="ag-prov-main">
        {!draft ? (
          <div className="ag-empty-inline" style={{ padding: 24 }}>
            选择左侧技能进行编辑，或点击「新建」创建一个本地渐进式披露 Skill。
            <br />
            <span style={{ opacity: 0.75, fontSize: 12 }}>
              本地目录：<code>{rootDir || "<data_dir>/skills"}</code> · 对话中可用 <code>/skill:&lt;id&gt;</code> 主动触发。
            </span>
          </div>
        ) : (
          <div className="ag-stack" style={{ padding: "12px 16px" }}>
            <div className="ag-prov-main-head">
              <div>
                <h4 style={{ margin: 0 }}>
                  {draft.isNew ? "新建本地 Skill" : draft.name || draft.id}
                </h4>
                <div className="s-row-hint" style={{ marginTop: 2 }}>
                  渐进式披露：系统提示词仅注入名称与简介，模型通过 <code>ReadSkill</code> 按需读取正文与附属文档。
                </div>
              </div>
              <div style={{ display: "inline-flex", gap: 6 }}>
                {!draft.isNew && detail ? (
                  <button
                    type="button"
                    className="btn"
                    onClick={() => void handleDelete(detail.summary)}
                  >
                    <Trash2 size={13} /> 删除
                  </button>
                ) : null}
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={saving}
                  onClick={() => void handleSave()}
                >
                  <Save size={13} /> {saving ? "保存中…" : "保存 SKILL.md"}
                </button>
              </div>
            </div>

            <div className="ag-form-grid">
              <label className="ag-field">
                <span>技能 ID（文件夹名，字母/数字/-/_）</span>
                <input
                  type="text"
                  value={draft.id}
                  disabled={!draft.isNew}
                  placeholder="例如：manga-pacing"
                  onChange={(e) => setDraft({ ...draft, id: e.target.value })}
                />
              </label>
              <label className="ag-field">
                <span>显示名称</span>
                <input
                  type="text"
                  value={draft.name}
                  placeholder="例如：漫画节奏与特写编排"
                  onChange={(e) => setDraft({ ...draft, name: e.target.value })}
                />
              </label>
            </div>

            <label className="ag-field">
              <span>触发说明 / 简介（注入系统提示词清单，帮助模型判断何时加载）</span>
              <input
                type="text"
                value={draft.description}
                placeholder="例如：当需要编排4-6格成人漫画节奏、景别变化与局部特写时调用"
                onChange={(e) => setDraft({ ...draft, description: e.target.value })}
              />
            </label>

            <div className="ag-form-grid">
              <label className="ag-field">
                <span>标签（逗号分隔，可选）</span>
                <input
                  type="text"
                  value={draft.tagsText}
                  placeholder="comic, storyboard"
                  onChange={(e) => setDraft({ ...draft, tagsText: e.target.value })}
                />
              </label>
              <div style={{ display: "flex", gap: 18, alignItems: "center", paddingTop: 18 }}>
                <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                  <Switch
                    checked={draft.enabled}
                    label="启用技能"
                    onChange={(v) => setDraft({ ...draft, enabled: v })}
                  />
                  <span>启用</span>
                </label>
                <label
                  style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}
                  title="开启后将直接内联到系统提示词，无需模型调用 ReadSkill（适合极短高频规则）"
                >
                  <Switch
                    checked={draft.alwaysOn}
                    label="始终加载技能"
                    onChange={(v) => setDraft({ ...draft, alwaysOn: v })}
                  />
                  <span>始终加载</span>
                </label>
              </div>
            </div>

            <label className="ag-field">
              <span>SKILL.md 正文指令（Markdown）</span>
              <textarea
                rows={10}
                style={{ fontFamily: "var(--mono)", fontSize: 12, lineHeight: 1.5 }}
                value={draft.body}
                onChange={(e) => setDraft({ ...draft, body: e.target.value })}
              />
            </label>

            {!draft.isNew && detail ? (
              <div className="ag-skill-res-box">
                <div className="ag-skill-res-head">
                  <span style={{ fontWeight: 600, fontSize: 12.5 }}>
                    <FileText size={13} style={{ verticalAlign: "-2px", marginRight: 4 }} />
                    附属参考文件（Level 3 按需披露）
                  </span>
                  <div style={{ display: "inline-flex", gap: 6 }}>
                    <input
                      type="text"
                      className="ag-skill-res-input"
                      placeholder="references/guide.md"
                      value={newResPath}
                      onChange={(e) => setNewResPath(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          void handleAddResource();
                        }
                      }}
                    />
                    <button
                      type="button"
                      className="mini"
                      disabled={resSaving || !newResPath.trim()}
                      onClick={() => void handleAddResource()}
                    >
                      <FilePlus size={12} /> 添加文件
                    </button>
                  </div>
                </div>

                {detail.summary.resourceFiles.length === 0 ? (
                  <div className="s-row-hint" style={{ marginTop: 6 }}>
                    暂无附属文件。可将长参考表、示例词库拆分到 <code>references/xxx.md</code> 中，模型仅在需要时通过 <code>ReadSkill(skill_id, resource_path)</code> 读取。
                  </div>
                ) : (
                  <div className="ag-skill-res-list">
                    {detail.summary.resourceFiles.map((rel) => (
                      <div
                        key={rel}
                        className={`ag-skill-res-chip${activeResPath === rel ? " active" : ""}`}
                      >
                        <button
                          type="button"
                          className="ag-skill-res-chip-btn"
                          onClick={() => void openResource(rel)}
                        >
                          {rel}
                        </button>
                        <button
                          type="button"
                          className="ag-skill-res-chip-del"
                          title="删除附属文件"
                          onClick={() => void handleDeleteResource(rel)}
                        >
                          ×
                        </button>
                      </div>
                    ))}
                  </div>
                )}

                {activeResPath ? (
                  <div style={{ marginTop: 8 }}>
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        marginBottom: 4,
                      }}
                    >
                      <code style={{ fontSize: 12 }}>{activeResPath}</code>
                      <button
                        type="button"
                        className="mini"
                        disabled={resSaving}
                        onClick={() => void handleSaveResource()}
                      >
                        <Save size={12} /> {resSaving ? "保存中…" : "保存附属文件"}
                      </button>
                    </div>
                    <textarea
                      rows={7}
                      style={{ width: "100%", fontFamily: "var(--mono)", fontSize: 12, lineHeight: 1.5 }}
                      value={resContent}
                      onChange={(e) => setResContent(e.target.value)}
                    />
                  </div>
                ) : null}
              </div>
            ) : null}
          </div>
        )}
      </div>
    </section>
  );
}
