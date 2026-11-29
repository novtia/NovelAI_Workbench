import { invoke } from "@tauri-apps/api/core";

export type ComicModelStatus = {
  id: string;
  name: string;
  filename: string;
  desc: string;
  approxBytes: number;
  installed: boolean;
  sizeBytes: number;
  path: string;
};

export type ComicFontOption = {
  id: string;
  label: string;
  source: "custom" | "system";
  path: string;
};

export type ComicModelsPayload = {
  models: ComicModelStatus[];
  fonts: ComicFontOption[];
  modelsDir: string;
  fontsDir: string;
};

export function getComicModelsStatus() {
  return invoke<ComicModelsPayload>("comic_models_status");
}

export function downloadComicModel(modelId: string) {
  return invoke<ComicModelsPayload>("comic_model_download", { modelId });
}

export function deleteComicModel(modelId: string) {
  return invoke<ComicModelsPayload>("comic_model_delete", { modelId });
}

export function openComicDir(kind: "models" | "fonts") {
  return invoke<{ opened: boolean; path: string }>("comic_open_dir", { kind });
}
