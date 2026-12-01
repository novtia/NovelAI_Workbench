import { describe, expect, it } from "vitest";
import {
  buildAlbumTree,
  flattenAlbumTree,
  getAlbumAncestors,
  getAlbumPathLabel,
  isDescendantOrSelf,
  isInsideComicProject,
} from "./albumTree";
import type { Album } from "./types";

const SAMPLE: Album[] = [
  { id: "single-artist", name: "单画师", kind: "singleArtist", createdAt: 1, order: 1, count: 10 },
  { id: "proj-1", name: "暗夜魔女", kind: "comicProject", createdAt: 2, order: 2, count: 1, docCount: 1 },
  { id: "ch-1", name: "第01话", parentId: "proj-1", createdAt: 3, order: 3, count: 0 },
  { id: "ch-1-raw", name: "原图", parentId: "ch-1", createdAt: 4, order: 4, count: 4 },
  { id: "ch-1-ts", name: "嵌字成图", parentId: "ch-1", createdAt: 5, order: 5, count: 3, docCount: 2 },
  { id: "testset-abc", name: "测试集1", kind: "testSet", createdAt: 6, order: 6, count: 2 },
];

describe("albumTree", () => {
  it("builds nested tree, filters test sets, and aggregates counts", () => {
    const tree = buildAlbumTree(SAMPLE);
    expect(tree.map((n) => n.album.id)).toEqual(["single-artist", "proj-1"]);
    const proj = tree[1];
    expect(proj.totalImageCount).toBe(8);
    expect(proj.totalDocCount).toBe(3);
    expect(proj.children).toHaveLength(1);
    expect(proj.children[0].children.map((c) => c.album.id)).toEqual(["ch-1-raw", "ch-1-ts"]);
  });

  it("computes breadcrumbs, path labels, and comic project ancestry", () => {
    expect(getAlbumAncestors(SAMPLE, "ch-1-ts").map((a) => a.name)).toEqual([
      "暗夜魔女",
      "第01话",
      "嵌字成图",
    ]);
    expect(getAlbumPathLabel(SAMPLE, "ch-1-ts")).toBe("暗夜魔女 / 第01话 / 嵌字成图");
    expect(isInsideComicProject(SAMPLE, "ch-1-ts")).toBe(true);
    expect(isInsideComicProject(SAMPLE, "single-artist")).toBe(false);
  });

  it("detects descendant cycles and flattens in DFS order", () => {
    expect(isDescendantOrSelf(SAMPLE, "ch-1-ts", "proj-1")).toBe(true);
    expect(isDescendantOrSelf(SAMPLE, "proj-1", "proj-1")).toBe(true);
    expect(isDescendantOrSelf(SAMPLE, "single-artist", "proj-1")).toBe(false);
    const flat = flattenAlbumTree(buildAlbumTree(SAMPLE));
    expect(flat.map((x) => `${x.depth}:${x.album.id}`)).toEqual([
      "0:single-artist",
      "0:proj-1",
      "1:ch-1",
      "2:ch-1-raw",
      "2:ch-1-ts",
    ]);
  });
});
