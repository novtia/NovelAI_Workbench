import { isSingleArtistAlbum, isTestSetAlbum } from "./singleArtist";
import type { Album } from "./types";

export type AlbumTreeNode = {
  album: Album;
  depth: number;
  children: AlbumTreeNode[];
  /** 当前目录及所有子目录累计图片总数 */
  totalImageCount: number;
  /** 当前目录及所有子目录累计文档总数 */
  totalDocCount: number;
};

export function isComicProjectAlbum(album?: Album | null): boolean {
  return album?.kind === "comicProject";
}

/** 判断某目录本身或其任意祖先是否为漫画项目根目录。 */
export function isInsideComicProject(albums: Album[], albumId: string): boolean {
  const byId = new Map(albums.map((a) => [a.id, a]));
  let cur = byId.get(albumId);
  let hops = 0;
  while (cur && hops < 32) {
    if (isComicProjectAlbum(cur)) return true;
    const pid = (cur.parentId || "").trim();
    if (!pid) break;
    cur = byId.get(pid);
    hops += 1;
  }
  return false;
}

/** 获取目录所在的最顶层漫画项目（若存在）。 */
export function findProjectRoot(albums: Album[], albumId: string): Album | null {
  const byId = new Map(albums.map((a) => [a.id, a]));
  let cur = byId.get(albumId);
  let hops = 0;
  while (cur && hops < 32) {
    if (isComicProjectAlbum(cur)) return cur;
    const pid = (cur.parentId || "").trim();
    if (!pid) break;
    cur = byId.get(pid);
    hops += 1;
  }
  return null;
}

/** 将扁平 Album[] 构造成嵌套目录树（自动过滤测试集，保留排序）。 */
export function buildAlbumTree(albums: Album[]): AlbumTreeNode[] {
  const regular = albums.filter((a) => !isTestSetAlbum(a));
  const byId = new Map(regular.map((a) => [a.id, a]));
  const childrenMap = new Map<string, Album[]>();

  for (const a of regular) {
    const rawParent = (a.parentId || "").trim();
    const validParent =
      rawParent && rawParent !== a.id && byId.has(rawParent) && !isSingleArtistAlbum(a)
        ? rawParent
        : "";
    const list = childrenMap.get(validParent) || [];
    list.push(a);
    childrenMap.set(validParent, list);
  }

  const visited = new Set<string>();

  const build = (album: Album, depth: number): AlbumTreeNode => {
    visited.add(album.id);
    const rawChildren = childrenMap.get(album.id) || [];
    const children: AlbumTreeNode[] = [];
    for (const child of rawChildren) {
      if (!visited.has(child.id) && depth < 16) {
        children.push(build(child, depth + 1));
      }
    }
    const ownImages = album.count ?? 0;
    const ownDocs = album.docCount ?? 0;
    const totalImageCount =
      ownImages + children.reduce((sum, c) => sum + c.totalImageCount, 0);
    const totalDocCount = ownDocs + children.reduce((sum, c) => sum + c.totalDocCount, 0);
    return { album, depth, children, totalImageCount, totalDocCount };
  };

  const roots = childrenMap.get("") || [];
  return roots.map((r) => build(r, 0));
}

/** 获取从顶层到当前目录的面包屑链（含自身）。 */
export function getAlbumAncestors(albums: Album[], albumId: string): Album[] {
  const byId = new Map(albums.map((a) => [a.id, a]));
  const chain: Album[] = [];
  const seen = new Set<string>();
  let cur = byId.get(albumId);
  while (cur && !seen.has(cur.id)) {
    seen.add(cur.id);
    chain.unshift(cur);
    const pid = (cur.parentId || "").trim();
    cur = pid ? byId.get(pid) : undefined;
  }
  return chain;
}

/** 生成人类可读路径（如 `暗夜魔女 / 第01话 / 嵌字成图`）。 */
export function getAlbumPathLabel(albums: Album[], albumId: string): string {
  const chain = getAlbumAncestors(albums, albumId);
  if (!chain.length) return "";
  return chain.map((a) => a.name).join(" / ");
}

/** 判断 candidateParentId 是否等于 movingAlbumId 或为其后代（拖拽防环）。 */
export function isDescendantOrSelf(
  albums: Album[],
  candidateParentId: string,
  movingAlbumId: string,
): boolean {
  if (!candidateParentId || !movingAlbumId) return false;
  if (candidateParentId === movingAlbumId) return true;
  const byId = new Map(albums.map((a) => [a.id, a]));
  let cur = byId.get(candidateParentId);
  let hops = 0;
  while (cur && hops < 32) {
    const pid = (cur.parentId || "").trim();
    if (!pid) return false;
    if (pid === movingAlbumId) return true;
    cur = byId.get(pid);
    hops += 1;
  }
  return false;
}

/** 将树按深度优先展平（适合下拉选择框展示嵌套层级）。 */
export function flattenAlbumTree(nodes: AlbumTreeNode[]): Array<{ album: Album; depth: number }> {
  const out: Array<{ album: Album; depth: number }> = [];
  const walk = (list: AlbumTreeNode[]) => {
    for (const n of list) {
      out.push({ album: n.album, depth: n.depth });
      if (n.children.length) walk(n.children);
    }
  };
  walk(nodes);
  return out;
}
