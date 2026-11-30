import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowLeft, RefreshCw } from "lucide-react";
import { agentApi, type AgentUsageStats } from "@/api/agent";

type RangeOption = {
  label: string;
  days: number | null;
};

const RANGE_OPTIONS: RangeOption[] = [
  { label: "今日", days: 1 },
  { label: "7天", days: 7 },
  { label: "30天", days: 30 },
  { label: "全部", days: null },
];

function fmtCompact(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 10_000) return `${(n / 1_000).toFixed(1)}K`;
  return n.toLocaleString();
}

function fmtTtft(ms?: number | null): string {
  if (typeof ms !== "number" || ms < 0) return "—";
  return ms < 1000 ? `${Math.round(ms)}ms` : `${(ms / 1000).toFixed(2)}s`;
}

function fmtTimeShort(ts: number): string {
  if (!ts) return "";
  const d = new Date(ts);
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

export function AgentStatsView({
  activeSessionId,
  onBack,
  onOpenSession,
}: {
  activeSessionId: string | null;
  onBack: () => void;
  onOpenSession: (sessionId: string) => void;
}) {
  const [days, setDays] = useState<number | null>(30);
  const [stats, setStats] = useState<AgentUsageStats | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await agentApi.usageStats({
        days,
        sessionId: activeSessionId,
      });
      setStats(data);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [days, activeSessionId]);

  useEffect(() => {
    void load();
  }, [load]);

  const totals = stats?.totals;
  const cachePct = useMemo(() => {
    if (!totals || totals.promptTokens <= 0 || totals.cacheReadTokens <= 0) return 0;
    return Math.min(100, Math.round((totals.cacheReadTokens / totals.promptTokens) * 100));
  }, [totals]);

  const maxDayTokens = useMemo(() => {
    if (!stats?.byDay.length) return 1;
    return Math.max(1, ...stats.byDay.map((d) => d.totalTokens));
  }, [stats]);

  const maxModelTokens = useMemo(() => {
    if (!stats?.byModel.length) return 1;
    return Math.max(1, ...stats.byModel.map((m) => m.totalTokens));
  }, [stats]);

  return (
    <div className="ag-stats">
      <div className="ag-stats-bar">
        <button type="button" className="mini" onClick={onBack}>
          <ArrowLeft style={{ width: 12, height: 12, verticalAlign: "middle", marginRight: 4 }} />
          返回对话
        </button>
        <div className="ag-stats-ranges" role="tablist" aria-label="统计时间范围">
          {RANGE_OPTIONS.map((opt) => (
            <button
              key={opt.label}
              type="button"
              className={`ag-stats-range${days === opt.days ? " active" : ""}`}
              onClick={() => setDays(opt.days)}
            >
              {opt.label}
            </button>
          ))}
        </div>
        <button
          type="button"
          className="icon-btn ag-stats-refresh"
          title="刷新统计"
          disabled={loading}
          onClick={() => void load()}
        >
          <RefreshCw className={loading ? "spin" : ""} />
        </button>
      </div>

      <div className="ag-stats-scroll">
        {error ? (
          <div className="ag-stats-empty">读取统计失败：{error}</div>
        ) : loading && !stats ? (
          <div className="ag-stats-empty">正在汇总 Token 记录…</div>
        ) : !stats || !totals || totals.messages === 0 ? (
          <div className="ag-stats-empty">当前时间范围内暂无已记录的 Token 消耗。</div>
        ) : (
          <>
            {/* 核心指标 2x2 */}
            <section className="ag-stats-grid">
              <div className="ag-stats-card primary">
                <div className="ag-stats-k">总消耗 Token</div>
                <div className="ag-stats-v" title={totals.totalTokens.toLocaleString()}>
                  {fmtCompact(totals.totalTokens)}
                </div>
                <div className="ag-stats-sub">{totals.messages.toLocaleString()} 次回复</div>
              </div>
              <div className="ag-stats-card">
                <div className="ag-stats-k">输入 Token</div>
                <div className="ag-stats-v" title={totals.promptTokens.toLocaleString()}>
                  {fmtCompact(totals.promptTokens)}
                </div>
                <div className="ag-stats-sub">
                  缓存命中 {fmtCompact(totals.cacheReadTokens)}
                  {cachePct > 0 ? ` (${cachePct}%)` : ""}
                </div>
              </div>
              <div className="ag-stats-card">
                <div className="ag-stats-k">输出 Token</div>
                <div className="ag-stats-v" title={totals.completionTokens.toLocaleString()}>
                  {fmtCompact(totals.completionTokens)}
                </div>
                <div className="ag-stats-sub">
                  均速 {typeof totals.avgTps === "number" ? `${totals.avgTps.toFixed(1)} tok/s` : "—"}
                </div>
              </div>
              <div className="ag-stats-card">
                <div className="ag-stats-k">平均首字延迟</div>
                <div className="ag-stats-v">{fmtTtft(totals.avgTtftMs)}</div>
                <div className="ag-stats-sub">
                  {totals.cacheWriteTokens > 0
                    ? `缓存写入 ${fmtCompact(totals.cacheWriteTokens)}`
                    : "已含多轮工具调用"}
                </div>
              </div>
            </section>

            {/* 当前会话小计 */}
            {stats.currentSession ? (
              <section className="ag-stats-current">
                <div className="ag-stats-current-head">
                  <span className="ag-stats-tag">当前对话</span>
                  <span className="ag-stats-current-title">{stats.currentSession.title}</span>
                </div>
                <div className="ag-stats-current-nums">
                  <span>共 {fmtCompact(stats.currentSession.totalTokens)}</span>
                  <span>· 输入 {fmtCompact(stats.currentSession.promptTokens)}</span>
                  <span>· 输出 {fmtCompact(stats.currentSession.completionTokens)}</span>
                  <span>· {stats.currentSession.messages} 轮</span>
                </div>
              </section>
            ) : null}

            {/* 每日趋势 */}
            {stats.byDay.length > 0 ? (
              <section className="ag-stats-sec">
                <div className="ag-stats-sec-head">
                  <h4>每日消耗趋势</h4>
                  <span className="ag-stats-legend">
                    <i>
                      <b className="dot in" /> 输入
                    </i>
                    <i>
                      <b className="dot out" /> 输出
                    </i>
                  </span>
                </div>
                <div className="ag-stats-chart">
                  {stats.byDay.slice(-14).map((d) => {
                    const totalH = Math.max(4, Math.round((d.totalTokens / maxDayTokens) * 100));
                    const outRatio = d.totalTokens > 0 ? d.completionTokens / d.totalTokens : 0;
                    const outH = Math.round(totalH * outRatio);
                    const inH = Math.max(0, totalH - outH);
                    const label = d.date.length >= 10 ? d.date.slice(5) : d.date;
                    return (
                      <div
                        key={d.date}
                        className="ag-stats-bar-col"
                        title={`${d.date}\n总计: ${d.totalTokens.toLocaleString()}\n输入: ${d.promptTokens.toLocaleString()}\n输出: ${d.completionTokens.toLocaleString()}\n缓存: ${d.cacheReadTokens.toLocaleString()}\n回复: ${d.messages} 次`}
                      >
                        <div className="ag-stats-bar-track">
                          <div className="ag-stats-bar-stack" style={{ height: `${totalH}%` }}>
                            {outH > 0 ? (
                              <div className="ag-stats-bar-seg out" style={{ flexGrow: Math.max(1, outH) }} />
                            ) : null}
                            {inH > 0 ? (
                              <div className="ag-stats-bar-seg in" style={{ flexGrow: Math.max(1, inH) }} />
                            ) : null}
                          </div>
                        </div>
                        <span className="ag-stats-bar-date">{label}</span>
                      </div>
                    );
                  })}
                </div>
              </section>
            ) : null}

            {/* 按模型分布 */}
            {stats.byModel.length > 0 ? (
              <section className="ag-stats-sec">
                <div className="ag-stats-sec-head">
                  <h4>按模型统计</h4>
                  <span className="ag-stats-sec-meta">{stats.byModel.length} 个模型</span>
                </div>
                <div className="ag-stats-list">
                  {stats.byModel.map((m) => {
                    const pct = Math.max(3, Math.round((m.totalTokens / maxModelTokens) * 100));
                    const mCachePct =
                      m.promptTokens > 0 && m.cacheReadTokens > 0
                        ? Math.min(100, Math.round((m.cacheReadTokens / m.promptTokens) * 100))
                        : 0;
                    return (
                      <div key={`${m.provider}::${m.model}`} className="ag-stats-row">
                        <div className="ag-stats-row-top">
                          <span className="ag-stats-row-name" title={`${m.model} (${m.provider})`}>
                            {m.model}
                          </span>
                          <span className="ag-stats-row-val" title={m.totalTokens.toLocaleString()}>
                            {fmtCompact(m.totalTokens)}
                          </span>
                        </div>
                        <div className="ag-stats-progress">
                          <div className="ag-stats-progress-fill" style={{ width: `${pct}%` }} />
                        </div>
                        <div className="ag-stats-row-sub">
                          <span>{m.provider}</span>
                          <span>
                            {m.messages}次 · 入{fmtCompact(m.promptTokens)} · 出{fmtCompact(m.completionTokens)}
                            {mCachePct > 0 ? ` · 缓${mCachePct}%` : ""}
                            {typeof m.avgTps === "number" ? ` · ${m.avgTps.toFixed(0)}t/s` : ""}
                          </span>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>
            ) : null}

            {/* 按会话排行 */}
            {stats.bySession.length > 0 ? (
              <section className="ag-stats-sec">
                <div className="ag-stats-sec-head">
                  <h4>会话消耗排行</h4>
                  <span className="ag-stats-sec-meta">点击可跳转</span>
                </div>
                <div className="ag-stats-list">
                  {stats.bySession.map((s) => (
                    <button
                      key={s.sessionId}
                      type="button"
                      className={`ag-stats-sess${s.sessionId === activeSessionId ? " active" : ""}`}
                      onClick={() => onOpenSession(s.sessionId)}
                    >
                      <div className="ag-stats-row-top">
                        <span className="ag-stats-row-name">{s.title}</span>
                        <span className="ag-stats-row-val" title={s.totalTokens.toLocaleString()}>
                          {fmtCompact(s.totalTokens)}
                        </span>
                      </div>
                      <div className="ag-stats-row-sub">
                        <span>
                          {s.messages} 轮 · 入 {fmtCompact(s.promptTokens)} · 出 {fmtCompact(s.completionTokens)}
                        </span>
                        <span>{fmtTimeShort(s.lastActiveAt)}</span>
                      </div>
                    </button>
                  ))}
                </div>
              </section>
            ) : null}
          </>
        )}
      </div>
    </div>
  );
}
