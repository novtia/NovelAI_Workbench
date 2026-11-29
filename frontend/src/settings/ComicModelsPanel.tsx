import { useCallback, useEffect, useState } from "react";
import { Check, Download, FolderOpen, RefreshCw, Trash2 } from "lucide-react";
import {
  deleteComicModel,
  downloadComicModel,
  getComicModelsStatus,
  openComicDir,
  type ComicModelsPayload,
} from "@/api/comic";
import { formatBytes } from "@/data/settings";
import { confirmDialog } from "@/state/confirm";
import { useSettingsStore } from "@/state/settingsStore";
import { pushToast } from "@/state/toast";
import { Card } from "./controls";

function errText(err: unknown) {
  return err instanceof Error ? err.message : String(err || "操作失败");
}

export function ComicModelsPanel() {
  const settings = useSettingsStore((s) => s.settings.comic);
  const update = useSettingsStore((s) => s.update);
  const [data, setData] = useState<ComicModelsPayload | null>(null);
  const [loading, setLoading] = useState(true);
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [deletingId, setDeletingId] = useState<string | null>(null);

  const refresh = useCallback(async (silent = false) => {
    setLoading(true);
    try {
      const next = await getComicModelsStatus();
      setData(next);
    } catch (err) {
      if (!silent) pushToast(errText(err), "warn");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh(true);
  }, [refresh]);

  const handleDownload = async (modelId: string, name: string) => {
    if (downloadingId) return;
    setDownloadingId(modelId);
    pushToast(`开始下载「${name}」…`);
    try {
      const next = await downloadComicModel(modelId);
      setData(next);
      pushToast(`「${name}」下载完成`, "ok");
    } catch (err) {
      pushToast(errText(err), "warn");
    } finally {
      setDownloadingId(null);
    }
  };

  const handleDelete = async (modelId: string, name: string) => {
    if (deletingId) return;
    const ok = await confirmDialog(`确认删除本地模型「${name}」？删除后如需使用可随时重新下载。`, {
      title: "删除本地模型",
      confirmText: "删除",
    });
    if (!ok) return;
    setDeletingId(modelId);
    try {
      const next = await deleteComicModel(modelId);
      setData(next);
      pushToast(`已删除「${name}」`);
    } catch (err) {
      pushToast(errText(err), "warn");
    } finally {
      setDeletingId(null);
    }
  };

  const handleOpenDir = async (kind: "models" | "fonts") => {
    try {
      await openComicDir(kind);
    } catch (err) {
      pushToast(errText(err), "warn");
    }
  };

  const models = data?.models || [];
  const fonts = data?.fonts || [];

  return (
    <>
      <Card title="本地气泡检测模型（ONNX Runtime）">
        <div className="s-row">
          <div className="s-row-text">
            <div className="s-row-label">模型存储目录</div>
            <div className="s-row-hint" style={{ wordBreak: "break-all" }}>
              {data?.modelsDir || "加载中…"}
            </div>
          </div>
          <div className="s-row-ctrl" style={{ display: "flex", gap: 8 }}>
            <button type="button" className="btn" onClick={() => void handleOpenDir("models")}>
              <FolderOpen style={{ width: 14, height: 14, marginRight: 4 }} />
              打开目录
            </button>
            <button type="button" className="btn" onClick={() => void refresh(false)} disabled={loading}>
              <RefreshCw style={{ width: 14, height: 14, marginRight: 4 }} />
              刷新
            </button>
          </div>
        </div>

        {models.map((m) => {
          const active = settings.model === m.id;
          const busyDl = downloadingId === m.id;
          const busyDel = deletingId === m.id;
          return (
            <div key={m.id} className="s-row">
              <div className="s-row-text">
                <div className="s-row-label" style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                  <span>{m.name}</span>
                  {active ? <span className="s-chip strong">当前使用</span> : null}
                  {m.installed ? (
                    <span className="s-chip">已下载 · {formatBytes(m.sizeBytes)}</span>
                  ) : (
                    <span className="s-chip dim">未下载 · 约 {formatBytes(m.approxBytes)}</span>
                  )}
                </div>
                <div className="s-row-hint">{m.desc}</div>
              </div>
              <div className="s-row-ctrl" style={{ display: "flex", gap: 8, flexWrap: "wrap", justifyContent: "flex-end" }}>
                {!active ? (
                  <button
                    type="button"
                    className="btn"
                    onClick={() => update({ comic: { model: m.id as "int8" | "v4s_int8" } })}
                  >
                    <Check style={{ width: 14, height: 14, marginRight: 4 }} />
                    设为默认
                  </button>
                ) : null}
                {!m.installed ? (
                  <button
                    type="button"
                    className="btn primary"
                    disabled={Boolean(downloadingId)}
                    onClick={() => void handleDownload(m.id, m.name)}
                  >
                    <Download style={{ width: 14, height: 14, marginRight: 4 }} />
                    {busyDl ? "下载中…" : "下载模型"}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn"
                    disabled={busyDel || Boolean(downloadingId)}
                    onClick={() => void handleDelete(m.id, m.name)}
                  >
                    <Trash2 style={{ width: 14, height: 14, marginRight: 4 }} />
                    {busyDel ? "删除中…" : "删除"}
                  </button>
                )}
              </div>
            </div>
          );
        })}
      </Card>

      <Card title="嵌字字体">
        <div className="s-row">
          <div className="s-row-text">
            <div className="s-row-label">默认嵌字字体</div>
            <div className="s-row-hint">
              可把喜欢的漫画字体（.ttf / .otf / .ttc，如方正卡通、思源黑体、霞鹜文楷）放入自定义字体目录，点击刷新即可选用。
            </div>
          </div>
          <div className="s-row-ctrl" style={{ display: "flex", gap: 8, alignItems: "center" }}>
            <select
              className="s-select"
              value={settings.font}
              onChange={(e) => update({ comic: { font: e.target.value } })}
            >
              <option value="">自动选择（优先自定义目录，其次系统黑体）</option>
              {fonts.map((f) => (
                <option key={f.id} value={f.id}>
                  {f.label}
                </option>
              ))}
            </select>
            <button type="button" className="btn" onClick={() => void handleOpenDir("fonts")} title="打开自定义字体目录">
              <FolderOpen style={{ width: 14, height: 14, marginRight: 4 }} />
              字体目录
            </button>
          </div>
        </div>
      </Card>
    </>
  );
}
