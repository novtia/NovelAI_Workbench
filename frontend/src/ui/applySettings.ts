import type { Settings, ThemeMode } from "@/data/settings";
import { themeWipe } from "./themeWipe";

export function resolveTheme(mode: ThemeMode): "light" | "dark" {
  if (mode === "auto") {
    return typeof matchMedia === "function" && matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return mode;
}

/** 把外观类设置落到 <html> 的 data 属性 / CSS 变量上，样式全部在 CSS 里按这些属性切换。 */
export function applySettingsToDom(s: Settings, root: HTMLElement = document.documentElement) {
  const a = s.appearance;
  const g = s.gallery;
  const theme = resolveTheme(a.theme);
  root.dataset.theme = theme;
  // 背景层和界面的深浅（见 styles/theme.css）；都跟着主题走。
  // 主题切换的墨迹扩散期间页面固定按浅色渲染，深色那一侧由墨幕反相（见 ui/themeInk.ts），结束时由它落回真实主题
  const look = themeWipe.active ? "light" : theme;
  root.dataset.bg = look;
  root.dataset.ui = look;
  root.dataset.font = a.font;
  root.dataset.grain = a.grain ? "on" : "off";
  root.dataset.motion = a.reduceMotion ? "reduce" : "full";
  root.dataset.labels = a.sidebarLabels ? "on" : "off";
  root.dataset.density = g.density;
  root.dataset.artists = g.showArtists ? "on" : "off";
  root.style.setProperty("--card-min", `${g.cardMinWidth}px`);
  root.style.setProperty("--card-min-compact", `${Math.max(110, Math.round(g.cardMinWidth * 0.65))}px`);
}
