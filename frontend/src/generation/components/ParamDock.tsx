import { hasActiveRefs, infillRefWarning, isMediumEffort, SAMPLER_LABEL } from "@/data/studio";
import { accountLabel, costLabel, extraUsagePercent, extraUsageText, genLabel, formatTokenStatus } from "@/data";
import { useShallow } from "zustand/react/shallow";
import { openStudioPop, openTokenPop, useNaiStatusQuery, useStudioActions, useStudioEstimate, useStudioStore } from "@/state";
import { TagFormulaPanel } from "./TagFormulaPanel";
import { IconBolt, IconCollapse, IconExpand, IconReset, IconSeed, IconX } from "./icons";

export function ParamDock() {
  const form = useStudioStore(
    useShallow((s) => ({
      model: s.form.model,
      effort: s.form.effort,
      seed: s.form.seed,
      steps: s.form.steps,
      scale: s.form.scale,
      sampler: s.form.sampler,
      cfgRescale: s.form.cfgRescale,
      noiseSchedule: s.form.noiseSchedule,
      nSamples: s.form.nSamples,
    })),
  );
  const busy = useStudioStore((s) => s.busy);
  const genProgress = useStudioStore((s) => s.genProgress);
  const aiOpen = useStudioStore((s) => s.aiOpen);
  const aiSettled = useStudioStore((s) => s.aiSettled);
  const { patch, generate, enhanceCurrent, resetParams, setAiOpen } = useStudioActions();
  const status = useNaiStatusQuery().data || null;
  // 增强面板开着时，生图按钮就是“增强图片”，点数跟着面板参数变。
  const enhancing = useStudioStore((s) => s.pop === "enhance");
  const hasRefs = useStudioStore((s) => hasActiveRefs(s.references));
  const hasMask = useStudioStore((s) => Boolean(s.i2i?.maskHash));
  const estimate = useStudioEstimate();
  const cost = estimate ? (enhancing ? estimate.enhance : estimate.generate) : null;
  const medium = isMediumEffort(form, hasRefs);
  const infillBlocked = hasRefs && hasMask && !enhancing;
  const steps = medium ? 14 : form.steps;
  const sampler = medium ? "k_euler_ancestral" : form.sampler;
  const cfgRescale = medium ? 0 : form.cfgRescale;
  const noiseSchedule = medium ? "karras" : form.noiseSchedule;
  const random = form.seed < 0;
  const opus = Boolean(status?.subscription?.opus);
  const pct = status?.subscription?.usagePercent;
  const showQuota = Boolean(status?.subscription);
  const extra = extraUsageText(status?.subscription);
  const opusW = opus && pct != null && !status?.subscription?.usageNegative ? Math.max(0, Math.min(100, Number(pct))) : 0;
  const extraW = Math.min(extraUsagePercent(status?.subscription), Math.max(0, 100 - opusW));
  const quotaText =
    opus && pct != null
      ? (status?.subscription?.usageNegative
          ? `Opus 额度已超额（${Math.max(0, Math.min(100, Number(pct)))}%）`
          : `剩余 ${Math.round(Math.max(0, Math.min(100, Number(pct))))}% Opus 额度`) + (extra ? `，${extra}` : "")
      : status?.subscription && !opus
        ? `Anlas ${status.subscription.anlas}（非 Opus）`
        : "";

  function rollSeed() {
    patch({ seed: Math.floor(Math.random() * 4294967295) });
  }

  return (
    <div className="left-foot">
      <section className={`card ai-set${aiOpen ? " open" : ""}${aiSettled ? " is-settled" : ""}`} id="ai-set">
        <div className="ai-compact-slot">
          <div className="ai-compact" id="ai-compact" inert={aiOpen || undefined}>
            <div className="ai-compact-main">
              <div className="param-grid">
                <span className="lab">步数</span>
                <span className="lab">引导</span>
                <span className="lab">种子</span>
                <span className="lab">采样器</span>
                <input className="val" type="number" min={1} max={50} value={steps} disabled={medium} title={medium ? "节约模式固定 14 步" : undefined} onChange={(e) => patch({ steps: Number(e.target.value) })} />
                <input className="val" type="number" min={0} max={30} step={0.1} value={form.scale} onChange={(e) => patch({ scale: Number(e.target.value) })} />
                <div className={`val seed-box${random ? " is-random" : ""}`} id="seed-box">
                  <button className="seed-toggle" type="button" title={random ? "生成并锁定种子" : "恢复随机种子"} onClick={() => (random ? rollSeed() : patch({ seed: -1 }))}>
                    <IconSeed />
                    <span className="seed-num">{random ? "" : String(Math.trunc(form.seed))}</span>
                  </button>
                  <input id="gen-seed" type="number" min={-1} step={1} value={form.seed} tabIndex={-1} onChange={(e) => patch({ seed: Number(e.target.value) })} title="种子，-1 为随机" />
                </div>
                <div className="val" id="sampler-trigger">
                  <button
                    type="button"
                    id="sampler-label"
                    disabled={medium}
                    title={medium ? "节约模式固定 Euler Ancestral" : undefined}
                    onClick={(e) => {
                      e.stopPropagation();
                      if (medium) return;
                      openStudioPop("sampler", e.currentTarget, true);
                    }}
                  >
                    {SAMPLER_LABEL[sampler] || sampler}
                  </button>
                </div>
              </div>
              <div className="cfg">
                <span>CFG 重缩放</span>
                <input type="number" min={0} max={1} step={0.05} value={cfgRescale} disabled={medium} title={medium ? "节约模式不支持 CFG 重缩放" : undefined} onChange={(e) => patch({ cfgRescale: Number(e.target.value) })} />
              </div>
            </div>
            <button className={`play${aiOpen ? " on" : ""}`} type="button" title="展开参数设置" onClick={() => setAiOpen(true)}>
              <IconExpand />
            </button>
          </div>
        </div>
        <div className="ai-panel-slot">
          <div className="ai-panel" id="ai-panel" inert={!aiOpen || undefined}>
            <div className="ai-panel-head">
              <span>参数设置</span>
              <button className="ico" type="button" title="重置参数" onClick={resetParams}>
                <IconReset />
              </button>
              <button className="play" type="button" title="收起" onClick={() => setAiOpen(false)}>
                <IconCollapse />
              </button>
            </div>
            <label className="ai-field">
              步数
              <div className="ai-slide">
                <input className="ai-box" type="number" min={1} max={50} step={1} value={steps} disabled={medium} onChange={(e) => patch({ steps: Number(e.target.value) })} />
                <input type="range" min={1} max={50} step={1} value={steps} disabled={medium} onChange={(e) => patch({ steps: Number(e.target.value) })} />
              </div>
            </label>
            <label className="ai-field">
              引导
              <div className="ai-slide">
                <input className="ai-box" type="number" min={0} max={30} step={0.1} value={form.scale} onChange={(e) => patch({ scale: Number(e.target.value) })} />
                <input type="range" min={0} max={30} step={0.1} value={form.scale} onChange={(e) => patch({ scale: Number(e.target.value) })} />
              </div>
            </label>
            <div className="ai-seed-row">
              <label className="ai-field">
                种子
                <div className={`ai-seed-box${random ? " is-random" : ""}`}>
                  <input
                    className="ai-box grow"
                    type="number"
                    min={0}
                    step={1}
                    value={random ? "" : form.seed}
                    placeholder="随机"
                    onChange={(e) => {
                      if (e.target.value === "") return;
                      const n = Number(e.target.value);
                      if (!Number.isFinite(n) || n < 0) return;
                      patch({ seed: Math.trunc(n) });
                    }}
                    onBlur={(e) => {
                      const n = Number(e.target.value);
                      if (e.target.value === "" || !Number.isFinite(n) || n < 0) patch({ seed: -1 });
                    }}
                  />
                  <button className="seed-face" type="button" title="生成并锁定种子" onClick={rollSeed}>
                    <IconSeed />
                  </button>
                  <button className="seed-clear" type="button" title="恢复随机种子" onClick={() => patch({ seed: -1 })}>
                    <IconX />
                  </button>
                </div>
              </label>
              <label className="ai-field">
                采样器
                <button
                  className="ai-sampler"
                  type="button"
                  disabled={medium}
                  title={medium ? "节约模式固定 Euler Ancestral" : undefined}
                  onClick={(e) => {
                    e.stopPropagation();
                    if (medium) return;
                    openStudioPop("sampler", e.currentTarget, true);
                  }}
                >
                  {SAMPLER_LABEL[sampler] || sampler}
                </button>
              </label>
            </div>
            <TagFormulaPanel />
            <details className="ai-adv">
              <summary>高级设置</summary>
              <div className="extra show">
                <label>
                  调度
                  <select value={noiseSchedule} disabled={medium} onChange={(e) => patch({ noiseSchedule: e.target.value })}>
                    <option value="karras">karras</option>
                    <option value="exponential">exponential</option>
                    <option value="polyexponential">polyexponential</option>
                  </select>
                </label>
                <label>
                  SMEA
                  <select disabled title="V5 文生图暂不发送">
                    <option>关闭</option>
                  </select>
                </label>
              </div>
            </details>
            <label className="ai-field">
              CFG 重缩放
              <div className="ai-slide">
                <input className="ai-box" type="number" min={0} max={1} step={0.05} value={cfgRescale} disabled={medium} onChange={(e) => patch({ cfgRescale: Number(e.target.value) })} />
                <input type="range" min={0} max={1} step={0.05} value={cfgRescale} disabled={medium} onChange={(e) => patch({ cfgRescale: Number(e.target.value) })} />
              </div>
            </label>
          </div>
        </div>
      </section>
      <div className="quota" hidden={!showQuota}>
        <div className="row">
          <span>{quotaText || formatTokenStatus(status) || accountLabel(status)}</span>
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              openTokenPop();
            }}
          >
            详情
          </button>
        </div>
        <span className="bar">
          <i style={{ width: `${opusW}%` }} />
          {extraW > 0 && <i className="boost" style={{ width: `${extraW}%` }} />}
        </span>
      </div>
      <p className="gen-bg-hint">后台执行 · 切换页面不会中断</p>
      <button
        className={`gen${busy ? " busy" : ""}${enhancing ? " enhancing" : ""}`}
        type="button"
        onClick={() => void (enhancing ? enhanceCurrent() : generate())}
        disabled={busy || infillBlocked}
        title={infillBlocked ? infillRefWarning(form.model) : estimate ? "Anlas 为按官方公式的估算值" : undefined}
      >
        <span>{enhancing && !busy ? "增强图片" : genLabel(form.nSamples, busy, genProgress || (busy ? "排队中" : ""))}</span>
        <span className="cost">
          {cost ?? costLabel(status)}
          <IconBolt />
        </span>
      </button>
    </div>
  );
}
