import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { generationApi } from "@/api";
import { isSingleArtistAlbum, jobIsActive, jobProgressText, queryKeys } from "@/data";
import { closeStudioMenus, confirmDialog, pushToast, useJobsQuery, useSession, useSettings, useStudioStore } from "@/state";
import { createLogger } from "@/lib/logger";
import { useQueryClient } from "@tanstack/react-query";
import type { Album, Job } from "@/data/types";

const log = createLogger("jobsDock");

function jobTitle(job: Job) {
  if (job.source === "lottery") {
    const n = job.client?.batchN;
    const i = Number(job.client?.drawIndex);
    if (n && Number.isFinite(i) && i >= 0) return `抽奖 第${n}批 · ${i + 1}`;
    return "抽奖生图";
  }
  if (job.source === "gallery") {
    const artist = String(job.client?.artist || "").trim();
    return artist ? `图库测试生图 · ${artist}` : "图库测试生图";
  }
  return "生图室";
}

export function JobsDock() {
  const qc = useQueryClient();
  const jobsQ = useJobsQuery();
  const setView = useSession((s) => s.setView);
  const jobsOpen = useStudioStore((s) => s.jobsOpen);
  const setJobsOpen = useStudioStore((s) => s.setJobsOpen);
  const [clearing, setClearing] = useState(false);
  const jobs = jobsQ.data || [];
  const active = jobs.filter((j) => jobIsActive(j));
  const rows = active.length ? active : jobs.slice(-6).reverse();
  const btnRef = useRef<HTMLButtonElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const autoOpen = useSettings((s) => s.generation.autoOpenJobs);
  const hadActive = useRef(false);

  // 「有新任务时自动展开后台面板」：从没有进行中的任务变成有时展开一次
  useEffect(() => {
    const has = active.length > 0;
    if (has && !hadActive.current && autoOpen) setJobsOpen(true);
    hadActive.current = has;
  }, [active.length, autoOpen, setJobsOpen]);

  const activeSig = active.map((j) => `${j.id}:${j.status}:${j.progress?.text || ""}`).join("|");
  useEffect(() => {
    log.debug("active_changed", {
      count: active.length,
      jobsOpen,
      active: active.map((j) => ({ id: j.id, status: j.status, text: j.progress?.text })),
    });
  }, [activeSig, jobsOpen]);

  useLayoutEffect(() => {
    if (!jobsOpen || !btnRef.current || !popRef.current) return;
    const r = btnRef.current.getBoundingClientRect();
    popRef.current.style.left = `${Math.round(r.right + 8)}px`;
    popRef.current.style.bottom = `${Math.round(window.innerHeight - r.bottom)}px`;
    popRef.current.style.top = "auto";
  }, [jobsOpen, rows.length]);

  const run = active.find((job) => job.status === "running");
  const title = run ? `后台生图 · ${jobProgressText(run)}` : active.length ? `后台排队 ${active.length}` : "后台生图";

  return (
    <div className="act-jobs" id="act-jobs" hidden={active.length === 0}>
      <button
        className="act-jobs-btn"
        id="act-jobs-btn"
        ref={btnRef}
        type="button"
        title={title}
        onClick={(e) => {
          e.stopPropagation();
          closeStudioMenus("jobs");
          setJobsOpen(!jobsOpen);
        }}
      >
        <span className="act-jobs-dot" aria-hidden="true" />
        <span id="act-jobs-count">{active.length}</span>
        <span>后台</span>
      </button>
      <div className={`pop-panel jobs-pop${jobsOpen ? " open" : ""}`} id="act-jobs-pop" ref={popRef} onClick={(e) => e.stopPropagation()}>
        <div className="pop-h jobs-pop-h">
          <span>后台生图</span>
          {active.length > 0 && (
            <button
              type="button"
              className="jobs-clear-btn"
              disabled={clearing}
              title="取消并移除所有排队中和进行中的任务"
              onClick={async (e) => {
                e.stopPropagation();
                if (clearing) return;
                const snapshot = active.slice();
                if (!snapshot.length) return;
                if (snapshot.length > 1) {
                  const ok = await confirmDialog(`取消全部 ${snapshot.length} 个后台生图任务？排队中和进行中的任务都会被终止。`, {
                    title: "全部删除",
                    confirmText: "全部删除",
                  });
                  if (!ok) return;
                }
                setClearing(true);
                try {
                  log.info("cancel_all.click", { count: snapshot.length });
                  const results = await Promise.allSettled(snapshot.map((j) => generationApi.cancelJob(j.id)));
                  const okCount = results.filter((r) => r.status === "fulfilled").length;
                  const failCount = results.length - okCount;
                  await qc.invalidateQueries({ queryKey: queryKeys.jobs });
                  if (failCount) pushToast(`已删除 ${okCount} 个任务，${failCount} 个失败`, "warn");
                  else pushToast(`已删除全部 ${okCount} 个后台任务`, "ok");
                } finally {
                  setClearing(false);
                }
              }}
            >
              {clearing ? "删除中…" : "全部删除"}
            </button>
          )}
        </div>
        <div className="jobs-pop-list" id="act-jobs-list">
          {!rows.length && <p className="jobs-pop-empty">没有后台任务</p>}
          {rows.map((job) => (
            <div className="job-row" key={job.id} data-id={job.id}>
              <button
                type="button"
                onClick={() => {
                  setJobsOpen(false);
                  if (job.source === "gallery") {
                    setView("gallery");
                    const setId = String(job.client?.testSetId || "");
                    if (setId) {
                      // 测试集属于「单画师」收藏夹，先切过去再选测试集。
                      const albums = (qc.getQueryData(queryKeys.albums) as Album[] | undefined) || [];
                      const single = albums.find((a) => isSingleArtistAlbum(a));
                      if (single) useSession.getState().setAlbumId(single.id);
                      useSession.getState().setTestSetId(setId);
                    }
                    return;
                  }
                  setView(job.source === "lottery" ? "lottery" : "studio");
                }}
              >
                <span className="ttl">{jobTitle(job)}</span>
                <span className="sub">{job.status === "done" ? "完成" : job.status === "error" ? job.error || "失败" : jobProgressText(job)}</span>
              </button>
              {jobIsActive(job) && (
                <button
                  type="button"
                  className="x"
                  title="取消"
                  onClick={async (e) => {
                    e.stopPropagation();
                    try {
                      log.info("cancel_btn.click", { jobId: job.id, source: job.source, status: job.status });
                      await generationApi.cancelJob(job.id);
                      await qc.invalidateQueries({ queryKey: queryKeys.jobs });
                    } catch (err) {
                      pushToast(err instanceof Error ? err.message : "无法取消", "warn");
                    }
                  }}
                >
                  ×
                </button>
              )}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
