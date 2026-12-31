import { useMemo } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ApiError, galleryApi, generationApi } from "@/api";
import {
  ARTIST_TEST_PRESET_ID,
  ARTIST_TEST_PRESET_NAME,
  resolveArtistTestForm,
  buildSkinLayout,
  buildTestTargets,
  formToPayload,
  hasInsertTag,
  indexSkins,
  placeChain,
  isSingleArtistAlbum,
  jobIsActive,
  missingTargets,
  queryKeys,
  remapOpenId,
  skinKeyOf,
  testJobKey,
} from "@/data";
import type { Artwork, Job, ParamSet, StudioForm } from "@/data/types";
import type { TestTarget } from "@/data/testRun";
import { createLogger } from "@/lib/logger";
import { useCollection } from "./collection";
import { useJobsQuery, useParamSetsQuery } from "./queries";
import { useSession } from "./session";
import { useSettings } from "./settingsStore";
import { confirmDialog } from "./confirm";
import { pushToast } from "./toast";
import { useTestRunStore } from "./testRunStore";

const log = createLogger("testRun");

/** 用户点了取消的测试集：排队循环下一轮就会停。 */
const stopped = new Set<string>();

const pad = (n: number) => String(n).padStart(2, "0");

function stamp(withSeconds: boolean) {
  const d = new Date();
  const base = `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  return withSeconds ? `${base}:${pad(d.getSeconds())}` : base;
}

/** 和抽奖 buildPayload 一致：预设表单 + 画师串放最前，每位画师 1 张。 */
function buildPayload(
  preset: ParamSet,
  target: TestTarget,
  dest: { testSetId?: string; targetAlbumId?: string },
  replaceItemId = "",
) {
  const form: StudioForm = {
    ...preset.form,
    nSamples: 1,
    // 重绘必须换一张：预设里固定了种子也改成随机。
    ...(replaceItemId ? { seed: -1 } : {}),
    characters: (preset.form.characters || []).map((c) => ({ ...c })),
  };
  const hasChar = (form.characters || []).some((c) => String(c.prompt || "").trim());
  if (!hasChar) form.characters = [{ prompt: "girl, solo", uc: "", x: 0.5, y: 0.5 }];
  // 预设里写了 <插入位置:图库,...>：画师串就地替换，不再加在最前。
  const inPlace = hasInsertTag(form.prompt, "图库");
  return {
    ...(inPlace
      ? formToPayload({ ...form, prompt: placeChain(target.artistLine, form.prompt, "图库") }, { artists: "", source: "gallery" })
      : formToPayload(form, { artists: target.artistLine, source: "gallery" })),
    source: "gallery",
    client: {
      ...(dest.testSetId ? { testSetId: dest.testSetId } : { targetAlbumId: dest.targetAlbumId }),
      testIndex: target.index,
      artist: target.name,
      artists: [target.name],
      artistLine: target.artistLine,
      form,
      // 重绘：新图落库后，后端删掉这张被替换的旧图。
      ...(replaceItemId ? { replaceItemId } : {}),
    },
  };
}

export function useTestRun() {
  const qc = useQueryClient();
  const { album, testSets, testSet, testSetId, baseItems, baseFiltered, skinItems, openItem, query } = useCollection();
  const setsQ = useParamSetsQuery();
  const jobsQ = useJobsQuery();
  const runs = useTestRunStore((s) => s.runs);
  const storedPresetId = useSession((s) => s.testPresetId);
  const submitting = useTestRunStore((s) => s.submitting);
  const sets = setsQ.data || [];
  const jobs = jobsQ.data || [];
  // 设置里「画师测试」的参数，作为下拉里一个固定的「默认测试参数」预设；没有保存过任何预设时默认选它。
  const artistTest = useSettings((s) => s.artistTest);
  const defaultPreset = useMemo<ParamSet>(() => {
    const { form, preset } = resolveArtistTestForm(artistTest, setsQ.data || []);
    return { id: ARTIST_TEST_PRESET_ID, name: preset ? `${ARTIST_TEST_PRESET_NAME}（${preset.name}）` : ARTIST_TEST_PRESET_NAME, form, createdAt: 0 };
  }, [artistTest, setsQ.data]);
  const findPreset = (id: string) => (id === ARTIST_TEST_PRESET_ID ? defaultPreset : sets.find((s) => s.id === id) || null);
  const presetId = findPreset(storedPresetId) ? storedPresetId : sets[0]?.id || ARTIST_TEST_PRESET_ID;
  const preset = findPreset(presetId);
  const run = testSetId ? runs[testSetId] || null : null;
  const isSubmitting = Boolean(testSetId) && submitting === testSetId;
  // 测试集自己的预设（绝不串用顶栏下拉里别的预设）：
  // 1) 创建记录里的 presetId；2) 按测试集名称前缀「预设名 · 时间」反查；3) 从该测试集历史任务的 client.form 还原。
  const runPreset = useMemo<ParamSet | null>(() => {
    if (!testSet) return null;
    if (run) {
      const hit = run.presetId === ARTIST_TEST_PRESET_ID ? defaultPreset : sets.find((s) => s.id === run.presetId) || null;
      if (hit) return hit;
    }
    const prefix = testSet.name.split(" · ")[0].trim();
    if (prefix) {
      const byName = sets.find((s) => s.name.trim() === prefix) || null;
      if (byName) return byName;
      if (prefix === defaultPreset.name || prefix === ARTIST_TEST_PRESET_NAME) return defaultPreset;
    }
    const jobForm = jobs.find(
      (j) =>
        j.source === "gallery" &&
        String(j.client?.testSetId || "") === testSet.id &&
        j.client?.form &&
        typeof j.client.form === "object",
    )?.client?.form as StudioForm | undefined;
    if (jobForm) {
      return { id: `__testset:${testSet.id}`, name: prefix || testSet.name, form: jobForm, createdAt: 0 };
    }
    return null;
  }, [testSet, run, sets, defaultPreset, jobs]);
  // 「默认（导入的原图）」固定用设置里的默认测试参数（defaultPreset），其他测试集固定用该测试集自己的预设。
  const redrawPreset = testSet ? runPreset : defaultPreset;

  // 进度按整个默认集算；网格显示按搜索过滤后的默认集算。两者无搜索时是同一份。
  const fullLayout = useMemo(
    () => buildSkinLayout(baseItems, skinItems, jobs, testSetId, isSubmitting),
    [baseItems, skinItems, jobs, testSetId, isSubmitting],
  );
  const layout = useMemo(
    () => (query.trim() ? buildSkinLayout(baseFiltered, skinItems, jobs, testSetId, isSubmitting) : fullLayout),
    [query, baseFiltered, skinItems, jobs, testSetId, isSubmitting, fullLayout],
  );
  const progress = testSet ? fullLayout.progress : null;
  const running = Boolean(progress && progress.pending > 0) || isSubmitting;
  const canResume = Boolean(testSet) && !running && Boolean(progress && progress.missing > 0);
  const busyKeys = useMemo(() => {
    const set = new Set<string>();
    const isSingle = isSingleArtistAlbum(album);
    if (!testSetId && !(isSingle && album?.id)) return set;
    for (const j of jobs) {
      if (j.source !== "gallery" || !jobIsActive(j)) continue;
      const hit = testSetId
        ? String(j.client?.testSetId || "") === testSetId
        : !j.client?.testSetId && String(j.client?.targetAlbumId || "") === album?.id;
      if (!hit) continue;
      const k = testJobKey(j);
      if (k) set.add(k);
    }
    return set;
  }, [jobs, testSetId, album]);

  async function cancelActive(id: string, list: Job[]) {
    const pending = list.filter((j) => j.source === "gallery" && String(j.client?.testSetId || "") === id && jobIsActive(j));
    log.info("cancelActive", { testSetId: id, totalJobs: list.length, pendingCount: pending.length });
    await Promise.allSettled(pending.map((j) => generationApi.cancelJob(j.id)));
  }

  async function createRunSet(preset: ParamSet) {
    const base = `${preset.name} · `;
    try {
      return await galleryApi.createTestSet(`${base}${stamp(false)}`);
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) return galleryApi.createTestSet(`${base}${stamp(true)}`);
      throw err;
    }
  }

  function presetReady(p: ParamSet | null): p is ParamSet {
    if (!p) {
      pushToast("请先选择生图预设", "warn");
      return false;
    }
    if (!String(p.form.prompt || "").trim() && p.form.quality === "off") {
      pushToast("先填主体 Prompt，或打开质量词", "warn");
      return false;
    }
    return true;
  }

  /** 按顺序把这些画师逐个排进队；图生成完成后由后端自动存进测试集。 */
  async function submitAll(p: ParamSet, targets: TestTarget[], id: string) {
    let n = 0;
    log.info("submitAll.start", { testSetId: id, presetId: p.id, presetName: p.name, total: targets.length });
    try {
      for (const target of targets) {
        if (stopped.has(id)) {
          log.info("submitAll.stopped", { testSetId: id, submitted: n });
          break;
        }
        try {
          const job = await generationApi.submitJob(buildPayload(p, target, { testSetId: id }));
          n += 1;
          if (n <= 3 || n === targets.length) {
            log.debug("submitAll.item", { testSetId: id, n, targetIndex: target.index, artist: target.name, jobId: job.id });
          }
        } catch (err) {
          log.error("submitAll.err", { testSetId: id, n, targetIndex: target.index, artist: target.name, err });
          pushToast(err instanceof Error ? err.message : "排队失败", "error");
          break;
        }
      }
    } finally {
      log.info("submitAll.done", { testSetId: id, submitted: n });
      useTestRunStore.getState().setSubmitting("");
      await qc.invalidateQueries({ queryKey: queryKeys.jobs });
    }
    if (n) pushToast(`已在后台排队 ${n} 张，切换页面不会中断`, "ok");
  }

  /** 新建以预设命名的测试集，从默认集排序第一位开始给每位画师生成皮肤。 */
  async function start() {
    const store = useTestRunStore.getState();
    if (store.submitting) {
      pushToast("上一轮还在排队，请稍候", "warn");
      return;
    }
    if (!isSingleArtistAlbum(album)) return;
    if (!presetReady(preset)) return;
    const targets = buildTestTargets(baseItems);
    if (!targets.length) {
      pushToast("「单画师」图库里没有可生图的画师", "warn");
      return;
    }
    const ok = await confirmDialog(
      `将新建测试集，按图库顺序为 ${targets.length} 位画师各生成 1 张皮肤图（会消耗点数）。未生成完的画师继续显示默认图。继续？`,
      { title: "生成测试集", confirmText: "开始生成" },
    );
    if (!ok) return;

    store.setSubmitting("_creating");
    let set;
    try {
      set = await createRunSet(preset);
    } catch (err) {
      store.setSubmitting("");
      pushToast(err instanceof Error ? err.message : "创建测试集失败", "error");
      return;
    }
    const id = set.id;
    stopped.delete(id);
    store.addRun({ testSetId: id, presetId: preset.id, createdAt: Date.now() });
    store.setSubmitting(id);
    await qc.invalidateQueries({ queryKey: queryKeys.albums });
    const session = useSession.getState();
    session.setQuery("");
    session.setTestSetId(id);
    await submitAll(preset, targets, id);
  }

  /** 停止后继续：只给当前测试集里还没有皮肤的画师生成，不新建测试集。 */
  async function resume() {
    const store = useTestRunStore.getState();
    if (store.submitting) {
      pushToast("上一轮还在排队，请稍候", "warn");
      return;
    }
    if (!testSet || !presetReady(runPreset)) return;
    const targets = missingTargets(baseItems, skinItems);
    if (!targets.length) {
      pushToast("这个测试集已经全部生成完了", "ok");
      return;
    }
    const ok = await confirmDialog(`继续为剩下 ${targets.length} 位画师生成皮肤图（会消耗点数），用预设「${runPreset.name}」。继续？`, {
      title: "继续生成",
      confirmText: "继续",
    });
    if (!ok) return;
    const id = testSet.id;
    stopped.delete(id);
    if (!run) store.addRun({ testSetId: id, presetId: runPreset.id, createdAt: Date.now() });
    store.setSubmitting(id);
    await submitAll(runPreset, targets, id);
  }

  /** 重绘（或补生）单画师 / 当前测试集里这位画师的测试图：默认视图固定用默认测试参数，测试集固定用该测试集自己的预设。 */
  async function redraw(item: Artwork) {
    if (!isSingleArtistAlbum(album) || !album?.id) return;
    if (!redrawPreset) {
      pushToast(testSet ? "找不到该测试集对应的预设或参数" : "请先在「设置 → 画师测试」里配置默认测试参数", "warn");
      return;
    }
    if (!presetReady(redrawPreset)) return;
    const key = skinKeyOf(item);
    const target = buildTestTargets(baseItems).find((t) => t.key === key);
    if (!target) {
      pushToast("找不到这张图对应的画师", "warn");
      return;
    }
    if (busyKeys.has(key)) {
      pushToast("这位画师正在生成中", "warn");
      return;
    }
    const dest = testSet ? { testSetId: testSet.id } : { targetAlbumId: album.id };
    const replaceId = testSet
      ? (item.albumId === testSet.id ? item : indexSkins(skinItems).get(key) || null)?.id || ""
      : item.albumId === album.id
        ? item.id
        : "";
    try {
      await generationApi.submitJob(buildPayload(redrawPreset, target, dest, replaceId));
      await qc.invalidateQueries({ queryKey: queryKeys.jobs });
      pushToast(
        replaceId
          ? `已用「${redrawPreset.name}」加入重绘队列，完成后原位替换旧图`
          : `已用「${redrawPreset.name}」加入生成队列，完成后写入当前测试集`,
        "ok",
      );
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "排队失败", "error");
    }
  }

  /** 批量单独重绘（或补生）所选画师的测试图：按画师去重，跳过正在生成中或无法匹配画师的项。 */
  async function redrawMany(items: Artwork[]) {
    if (!isSingleArtistAlbum(album) || !album?.id || !items.length) return;
    if (!redrawPreset) {
      pushToast(testSet ? "找不到该测试集对应的预设或参数" : "请先在「设置 → 画师测试」里配置默认测试参数", "warn");
      return;
    }
    if (!presetReady(redrawPreset)) return;
    const targetByKey = new Map(buildTestTargets(baseItems).map((t) => [t.key, t]));
    const skinsByKey = testSet ? indexSkins(skinItems) : null;
    const dest = testSet ? { testSetId: testSet.id } : { targetAlbumId: album.id };
    const seen = new Set<string>();
    const queue: Array<{ target: TestTarget; replaceId: string }> = [];
    let skipped = 0;
    for (const item of items) {
      const key = skinKeyOf(item);
      if (!key || seen.has(key)) continue;
      seen.add(key);
      const target = targetByKey.get(key);
      if (!target || busyKeys.has(key)) {
        skipped += 1;
        continue;
      }
      const replaceId = testSet
        ? (item.albumId === testSet.id ? item : skinsByKey?.get(key) || null)?.id || ""
        : item.albumId === album.id
          ? item.id
          : "";
      queue.push({ target, replaceId });
    }
    if (!queue.length) {
      pushToast(skipped ? "所选画师正在生成中或无法匹配" : "没有可生成的画师", "warn");
      return;
    }
    let queued = 0;
    try {
      for (const entry of queue) {
        await generationApi.submitJob(buildPayload(redrawPreset, entry.target, dest, entry.replaceId));
        queued += 1;
      }
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "排队失败", "error");
    } finally {
      await qc.invalidateQueries({ queryKey: queryKeys.jobs });
    }
    if (queued) {
      const suffix = skipped ? `（跳过 ${skipped} 位）` : "";
      pushToast(`已用「${redrawPreset.name}」加入 ${queued} 张测试图生成队列${suffix}`, "ok");
    }
  }

  async function cancel() {
    if (!testSetId) return;
    log.info("cancel.click", { testSetId });
    stopped.add(testSetId);
    await cancelActive(testSetId, jobs);
    await qc.invalidateQueries({ queryKey: queryKeys.jobs });
    pushToast("已停止，可以随时点「继续」补齐剩下的画师", "ok");
  }

  /** 切测试集只换格子里的图：不重播入场动画、不关掉打开着的图，新测试集的图没取到前先沿用旧皮肤。 */
  async function selectTestSet(id: string) {
    const session = useSession.getState();
    if (id === session.testSetId) return;
    const open = openItem || null;
    // 有打开的图时，先把新测试集的图取到手，才能让它原地换成对应画师的新皮肤。
    let next = id ? qc.getQueryData<Artwork[]>(queryKeys.items(id)) : [];
    if (open && !next) {
      try {
        next = await qc.fetchQuery({ queryKey: queryKeys.items(id), queryFn: () => galleryApi.listItems(id) });
      } catch {
        next = undefined;
      }
    }
    session.setTestSetId(id);
    if (open) session.setOpenId(next ? remapOpenId(open, baseItems, next) : null);
  }

  function renameTestSet() {
    if (!testSet) return;
    useSession.getState().openRenameDialog(testSet.id, testSet.name);
  }

  async function deleteTestSet() {
    if (!testSet) return;
    const n = testSet.count ?? 0;
    const msg = n
      ? `删除测试集「${testSet.name}」以及其中 ${n} 张图片？会同时删除本地文件，无法恢复。`
      : `删除测试集「${testSet.name}」？会同时删除本地文件，无法恢复。`;
    if (!(await confirmDialog(msg, { title: "删除测试集", confirmText: "删除" }))) return;
    const id = testSet.id;
    try {
      stopped.add(id);
      await cancelActive(id, jobs);
      await galleryApi.deleteAlbum(id);
      useTestRunStore.getState().removeRun(id);
      useSession.getState().setTestSetId("");
      await qc.invalidateQueries({ queryKey: queryKeys.albums });
      pushToast("已删除测试集", "ok");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "删除失败", "error");
    }
  }

  return {
    testSets,
    testSet,
    testSetId,
    sets,
    presetId,
    preset,
    setPresetId: useSession.getState().setTestPresetId,
    run,
    layout,
    progress,
    running,
    canResume,
    submitting: isSubmitting,
    busyKeys,
    redrawPreset,
    start,
    resume,
    redraw,
    redrawMany,
    cancel,
    selectTestSet,
    renameTestSet,
    deleteTestSet,
  };
}

