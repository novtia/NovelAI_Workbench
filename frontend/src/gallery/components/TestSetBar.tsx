import { useMemo } from "react";
import { ARTIST_TEST_PRESET_ID, ARTIST_TEST_PRESET_NAME, isSingleArtistAlbum, skinKeyOf } from "@/data";
import { IconPencil, IconTrash } from "@/generation/components/icons";
import {
  pushToast,
  useAgentStore,
  useArtistTaggingStore,
  useCollection,
  useSettings,
  useSettingsStore,
  useTestRun,
} from "@/state";

/** 单画师图库专用：测试集是画师的「皮肤」，切换只换图不改布局；选预设新建测试集并流式生成，可停止、可继续。 */
export function TestSetBar() {
  const { album, baseItems } = useCollection();
  const t = useTestRun();
  const rawAgentTestSetId = useSettings((s) => s.gallery.agentTestSetId);
  const setSetting = useSettingsStore((s) => s.set);
  const tagStatus = useArtistTaggingStore((s) => s.status);
  const tagSubmitting = useArtistTaggingStore((s) => s.submitting);
  const startTagging = useArtistTaggingStore((s) => s.start);
  const cancelTagging = useArtistTaggingStore((s) => s.cancel);
  const activeAgentSessionId = useAgentStore((s) => s.activeId);
  const setAgentPanelOpen = useAgentStore((s) => s.setPanelOpen);

  const artistStats = useMemo(() => {
    const seen = new Set<string>();
    let total = 0;
    let tagged = 0;
    for (const it of baseItems) {
      const k = skinKeyOf(it);
      if (!k || seen.has(k)) continue;
      seen.add(k);
      total += 1;
      if ((it.styleTags && it.styleTags.length > 0) || Boolean(it.styleNote?.trim())) {
        tagged += 1;
      }
    }
    return { total, tagged, missing: Math.max(0, total - tagged) };
  }, [baseItems]);

  if (!isSingleArtistAlbum(album)) return null;

  const { progress, running, submitting } = t;
  const canStart = !running && !submitting && Boolean(t.preset) && baseItems.length > 0;
  // 若已指定的测试集已被删除，自动视作回退到默认原图
  const effectiveAgentTestSetId =
    rawAgentTestSetId && t.testSets.some((s) => s.id === rawAgentTestSetId) ? rawAgentTestSetId : "";
  const isToolTarget = effectiveAgentTestSetId === t.testSetId;
  const currentSetLabel = t.testSet ? t.testSet.name : "默认（导入的原图）";

  function confirmToolTestSet() {
    setSetting("gallery", "agentTestSetId", t.testSetId);
    pushToast(`已设为工具读取：「${currentSetLabel}」`, "ok");
  }

  async function runAiTagging(mode: "missing" | "all") {
    try {
      const st = await startTagging({
        mode,
        concurrency: 10,
        sessionId: activeAgentSessionId || undefined,
      });
      if (st.total === 0) {
        pushToast("所有单画师均已有风格标签", "ok");
      } else {
        pushToast(`已启动后台 10 并发打标（共 ${st.total} 位画师）`, "ok");
      }
    } catch (err) {
      pushToast((err as Error).message || "启动 AI 打标失败", "error");
    }
  }

  async function stopAiTagging() {
    try {
      await cancelTagging();
      pushToast("正在停止 AI 打标任务…", "ok");
    } catch (err) {
      pushToast((err as Error).message || "停止打标失败", "error");
    }
  }

  function openAgentTaggingPanel() {
    setAgentPanelOpen(true);
    window.dispatchEvent(new CustomEvent("wb:agent-focus-composer"));
  }

  return (
    <div className="g-testbar">
      <div className="tb-group">
        <label className="tb-field tb-set">
          <span>测试集</span>
          <select value={t.testSetId} onChange={(e) => void t.selectTestSet(e.target.value)}>
            <option value="">默认（导入的原图）</option>
            {t.testSets.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}（{s.count ?? 0}）
              </option>
            ))}
          </select>
        </label>
        <button
          type="button"
          className={`btn tb-tool-set${isToolTarget ? " is-active" : ""}`}
          title={
            isToolTarget
              ? `当前 AI 工具（ReadImage / 风格打标）读取单画师图片时优先使用「${currentSetLabel}」；未出图的画师会自动回退到默认图`
              : `点击确认：让 AI 工具（ReadImage / 风格打标）读取单画师图片时优先使用「${currentSetLabel}」而不是默认原图`
          }
          onClick={confirmToolTestSet}
        >
          {isToolTarget ? "✓ 工具读取此集" : "设为工具读取"}
        </button>
        {t.testSet && (
          <span className="tb-ops">
            <button type="button" className="icon-btn" title="重命名测试集" aria-label="重命名测试集" onClick={t.renameTestSet}>
              <IconPencil />
            </button>
            <button type="button" className="icon-btn" title="删除测试集" aria-label="删除测试集" onClick={() => void t.deleteTestSet()}>
              <IconTrash />
            </button>
          </span>
        )}
      </div>
      <span className="tb-sep" aria-hidden="true" />
      <div className="tb-group">
        <label className="tb-field tb-preset">
          <span>生图预设</span>
          <select value={t.presetId} disabled={running} onChange={(e) => t.setPresetId(e.target.value)}>
            <option value={ARTIST_TEST_PRESET_ID}>{ARTIST_TEST_PRESET_NAME}（设置 → 画师测试）</option>
            {t.sets.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </label>
        <button
          type="button"
          className="btn btn-primary tb-run"
          disabled={!canStart}
          title="新建以预设命名的测试集，按图库顺序从第一位画师开始逐个生成皮肤图；没轮到的画师继续显示默认图"
          onClick={() => void t.start()}
        >
          生成测试图
        </button>
        {t.canResume && (
          <button
            type="button"
            className="btn tb-resume"
            title="只给这个测试集里还没有图的画师继续生成，不新建测试集"
            onClick={() => void t.resume()}
          >
            继续（剩 {progress?.missing ?? 0}）
          </button>
        )}
      </div>
      {progress && running && (
        <>
          <span className="tb-progress">
            生图 {progress.done}/{progress.total}
          </span>
          <button type="button" className="mini mini-danger" onClick={() => void t.cancel()}>
            停止
          </button>
        </>
      )}
      {progress && !running && progress.missing > 0 && (
        <span className={`tb-progress${progress.failed > 0 ? " is-warn" : ""}`}>
          已生成 {progress.done}/{progress.total}
          {progress.failed > 0 ? `，${progress.failed} 张失败` : ""}，其余显示默认图
        </span>
      )}
      <span className="tb-sep" aria-hidden="true" />
      <div className="tb-group tb-tagger">
        <span
          className="tb-progress"
          title="画师维度的风格标签与自然语言描述覆盖率（跨所有测试集共享）"
        >
          标签 {artistStats.tagged}/{artistStats.total}
        </span>
        {tagStatus.running ? (
          <>
            <span
              className="tb-progress"
              title={
                tagStatus.inFlight.length
                  ? `当前并发中：${tagStatus.inFlight.join("、")}`
                  : undefined
              }
            >
              打标 {tagStatus.done}/{tagStatus.total}（{tagStatus.concurrency}并发）
              {tagStatus.failed > 0 ? ` · ${tagStatus.failed}失败` : ""}
            </span>
            <button
              type="button"
              className="mini mini-danger"
              disabled={tagStatus.status === "cancelling"}
              onClick={() => void stopAiTagging()}
            >
              {tagStatus.status === "cancelling" ? "停止中…" : "停止打标"}
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="btn tb-tag-btn"
              disabled={tagSubmitting || artistStats.total === 0}
              title={
                artistStats.missing > 0
                  ? `用当前 Agent 视觉模型后台 10 并发给剩余 ${artistStats.missing} 位未打标画师生成风格标签与自然语言描述`
                  : "所有画师已有标签，点击全量重新打标"
              }
              onClick={() => void runAiTagging(artistStats.missing > 0 ? "missing" : "all")}
            >
              {artistStats.missing > 0
                ? `AI 打标（剩 ${artistStats.missing}）`
                : "AI 全部重打"}
            </button>
            {artistStats.tagged > 0 && artistStats.missing > 0 && (
              <button
                type="button"
                className="btn tb-tag-reall"
                disabled={tagSubmitting}
                title="忽略已有标签，后台 10 并发重新给全部画师打标"
                onClick={() => void runAiTagging("all")}
              >
                全量重打
              </button>
            )}
            <button
              type="button"
              className="btn tb-tag-agent"
              title="打开 Agent 面板，通过自然语言按画风挑画师或下达自定义打标要求"
              onClick={openAgentTaggingPanel}
            >
              Agent 面板
            </button>
            {tagStatus.status === "done" && tagStatus.failed > 0 && (
              <span
                className="tb-progress is-warn"
                title={tagStatus.errors.map((e) => `${e.artist}: ${e.error}`).join("\n")}
              >
                上次 {tagStatus.failed} 位失败
              </span>
            )}
          </>
        )}
      </div>
    </div>
  );
}
