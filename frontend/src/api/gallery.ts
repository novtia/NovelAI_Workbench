import { call, callRaw } from "./client";
import type {
  Album,
  AlbumMeta,
  ArtistProfile,
  ArtistTaggingStatus,
  Artwork,
  BasketArtist,
  GalleryDoc,
  GalleryDocType,
} from "@/data/types";

export async function listAlbums() {
  const data = await call<{ albums: Album[] }>("gallery_list_albums");
  return data.albums;
}

export type CreateAlbumOptions = {
  parentId?: string;
  kind?: "comicProject" | "";
  meta?: AlbumMeta;
  withTemplate?: boolean;
};

export async function createAlbum(name: string, opts?: CreateAlbumOptions) {
  const data = await call<{ album: Album; folders?: Record<string, Album> }>("gallery_create_album", {
    name,
    parentId: opts?.parentId || undefined,
    kind: opts?.kind || undefined,
    meta: opts?.meta || undefined,
    withTemplate: opts?.withTemplate,
  });
  return data.album;
}

export async function moveAlbum(id: string, parentId: string, order?: number) {
  const data = await call<{ album: Album }>("gallery_move_album", { id, parentId, order });
  return data.album;
}

export async function updateAlbumMeta(id: string, kind?: string, meta?: AlbumMeta) {
  const data = await call<{ album: Album }>("gallery_update_album_meta", { id, kind, meta });
  return data.album;
}

export type GalleryView = { albumId: string; testSetId: string; presetId: string; version?: number };

export async function getView() {
  const data = await call<{ view: GalleryView }>("gallery_get_view");
  return data.view;
}

export async function putView(view: Partial<GalleryView>) {
  const data = await call<{ view: GalleryView }>("gallery_put_view", { view });
  return data.view;
}

export async function getBasket() {
  const data = await call<{ artists: BasketArtist[] }>("gallery_get_basket");
  return data.artists;
}

export async function addToBasket(names: string[]) {
  const data = await call<{ artists: BasketArtist[] }>("gallery_add_basket", { names });
  return data.artists;
}

export async function removeFromBasket(key: string) {
  const data = await call<{ artists: BasketArtist[] }>("gallery_remove_basket", { key });
  return data.artists;
}

export async function clearBasket() {
  const data = await call<{ artists: BasketArtist[] }>("gallery_clear_basket");
  return data.artists;
}

export async function listArtistProfiles() {
  const data = await call<{ profiles: ArtistProfile[] }>("gallery_list_artist_profiles");
  return data.profiles;
}

export async function setArtistProfile(
  name: string,
  tags: string[],
  note: string,
  sourceArtworkId?: string,
) {
  const data = await call<{ profile: ArtistProfile }>("gallery_set_artist_profile", {
    name,
    tags,
    note,
    sourceArtworkId,
  });
  return data.profile;
}

export type StartArtistTaggingOptions = {
  mode?: "missing" | "all" | "selected";
  artists?: string[];
  concurrency?: number;
  customInstruction?: string;
  sessionId?: string;
};

export async function startArtistTagging(opts: StartArtistTaggingOptions = {}) {
  const data = await call<{ status: ArtistTaggingStatus }>("artist_tagger_start", {
    mode: opts.mode,
    artists: opts.artists,
    concurrency: opts.concurrency,
    customInstruction: opts.customInstruction,
    sessionId: opts.sessionId,
  });
  return data.status;
}

export async function getArtistTaggingStatus() {
  const data = await call<{ status: ArtistTaggingStatus }>("artist_tagger_status");
  return data.status;
}

export async function cancelArtistTagging() {
  const data = await call<{ status: ArtistTaggingStatus }>("artist_tagger_cancel");
  return data.status;
}

export async function createTestSet(name: string) {
  const data = await call<{ album: Album }>("gallery_create_test_set", { name });
  return data.album;
}

export async function renameAlbum(id: string, name: string) {
  const data = await call<{ album: Album }>("gallery_rename_album", { id, name });
  return data.album;
}

export async function deleteAlbum(id: string) {
  await call("gallery_delete_album", { id });
}

export async function listItems(albumId: string, sort?: "added_desc" | "added_asc" | "manual") {
  const data = await call<{ items: Artwork[] }>("gallery_list_items", { albumId, sort });
  return data.items;
}

export async function clearAlbum(albumId: string) {
  await call("gallery_clear_album", { albumId });
}

export async function hashExists(albumId: string, hash: string) {
  const data = await call<{ exists: boolean }>("gallery_has_hash", { albumId, hash });
  return data.exists;
}

/**
 * 导入图片的请求体：`u32le 头长度 | 头 JSON {albumId, meta, thumbLen} | 缩略图字节 | 原图字节`。
 * 对应 Rust 端 `gallery_import_item`。
 */
export async function packImport(
  albumId: string,
  file: Blob,
  meta: Record<string, unknown>,
  thumb?: Blob,
): Promise<Uint8Array> {
  const fileBytes = new Uint8Array(await file.arrayBuffer());
  const thumbBytes = thumb ? new Uint8Array(await thumb.arrayBuffer()) : new Uint8Array(0);
  const head = new TextEncoder().encode(JSON.stringify({ albumId, meta, thumbLen: thumbBytes.length }));
  const out = new Uint8Array(4 + head.length + thumbBytes.length + fileBytes.length);
  new DataView(out.buffer).setUint32(0, head.length, true);
  out.set(head, 4);
  out.set(thumbBytes, 4 + head.length);
  out.set(fileBytes, 4 + head.length + thumbBytes.length);
  return out;
}

export async function importItem(albumId: string, file: Blob, meta: Record<string, unknown>, thumb?: Blob) {
  const body = await packImport(albumId, file, meta, thumb);
  const data = await callRaw<{ item: Artwork }>("gallery_import_item", body);
  return data.item;
}

export async function moveItem(id: string, albumId: string) {
  const data = await call<{ item: Artwork }>("gallery_move_item", { id, albumId });
  return data.item;
}

export async function renameItem(id: string, name: string) {
  const data = await call<{ item: Artwork }>("gallery_rename_item", { id, name });
  return data.item;
}

export async function reorderItems(albumId: string, ids: string[]) {
  const data = await call<{ items: Artwork[] }>("gallery_reorder_items", { albumId, ids });
  return data.items;
}

export async function deleteItem(id: string) {
  await call("gallery_delete_item", { id });
}

export async function listDocs(albumId: string) {
  const data = await call<{ docs: GalleryDoc[] }>("gallery_list_docs", { albumId });
  return data.docs;
}

export async function getDoc(id: string) {
  const data = await call<{ doc: GalleryDoc }>("gallery_get_doc", { id });
  return data.doc;
}

export async function createDoc(
  albumId: string,
  name: string,
  docType: GalleryDocType = "note",
  content = "",
) {
  const data = await call<{ doc: GalleryDoc }>("gallery_create_doc", {
    albumId,
    name,
    docType,
    content,
  });
  return data.doc;
}

export async function updateDoc(
  id: string,
  patch: { name?: string; docType?: GalleryDocType; content?: string },
) {
  const data = await call<{ doc: GalleryDoc }>("gallery_update_doc", { id, ...patch });
  return data.doc;
}

export async function moveDoc(id: string, albumId: string) {
  const data = await call<{ doc: GalleryDoc }>("gallery_move_doc", { id, albumId });
  return data.doc;
}

export async function deleteDoc(id: string) {
  await call("gallery_delete_doc", { id });
}

export type ExportFolderResult = {
  cancelled?: boolean;
  exportDir?: string;
  imageCount?: number;
  docCount?: number;
  folderCount?: number;
};

export async function exportFolder(
  albumId: string,
  opts?: { destDir?: string; recursive?: boolean; numberPages?: boolean },
) {
  return call<ExportFolderResult>("gallery_export_folder", {
    albumId,
    destDir: opts?.destDir,
    recursive: opts?.recursive ?? true,
    numberPages: opts?.numberPages ?? true,
  });
}

export async function exportEntries(
  batch: { itemIds?: string[]; docIds?: string[]; albumIds?: string[] },
  opts?: { destDir?: string; recursive?: boolean; numberPages?: boolean },
) {
  return call<ExportFolderResult>("gallery_export_entries", {
    itemIds: batch.itemIds ?? [],
    docIds: batch.docIds ?? [],
    albumIds: batch.albumIds ?? [],
    destDir: opts?.destDir,
    recursive: opts?.recursive ?? true,
    numberPages: opts?.numberPages ?? false,
  });
}
