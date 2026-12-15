/**
 * 提示词内联分组语法：`[[#分组名|提示词内容]]`
 *
 * - 前端编辑器（PromptWell）与 Agent 提示词卡片（PromptCardView）会按分组名渲染不同背景色与标签徽章；
 * - 提交 NovelAI 生图、统计 token 或复制纯净提示词时，自动剥离 `[[#...|...]]` 外壳，只保留内部提示词内容。
 */

export type PromptGroupSegment =
  | { type: "text"; value: string; start: number; end: number }
  | {
      type: "group";
      name: string;
      body: string;
      raw: string;
      start: number;
      end: number;
      bodyStart: number;
      bodyEnd: number;
    };

export const PROMPT_GROUP_PRESETS = [
  "画质画风",
  "画师串",
  "风格特效",
  "人物外貌",
  "环境场景",
  "漫画元件",
  "构图动作",
  "画面剧情",
] as const;

const PRESET_COLOR_MAP: Record<string, number> = {
  画师串: 0,
  画师: 0,
  人物外貌: 1,
  外貌: 1,
  角色外貌: 1,
  人物: 1,
  环境场景: 2,
  环境: 2,
  场景: 2,
  背景: 2,
  画质画风: 3,
  画质: 3,
  画风: 3,
  漫画元件: 4,
  漫画: 4,
  元件: 4,
  构图动作: 5,
  动作: 5,
  构图: 5,
  画面剧情: 6,
  剧情: 6,
  自然语言: 6,
  分镜: 6,
  风格特效: 7,
  特殊效果: 7,
  特效: 7,
  渲染: 7,
};

export const GROUP_COLOR_COUNT = 8;
/** 分组之间的隐藏分隔符：界面渲染不显示，生图/复制时自动转为英文逗号 `, `。 */
export const GROUP_SEP = "§";

const GROUP_RE = /\[\[#([^|\[\]\r\n]+)\|([\s\S]*?)\]\]/g;

export function sanitizeGroupName(name: string): string {
  return String(name || "")
    .replace(/[|\[\]\r\n]/g, "")
    .trim()
    .slice(0, 24);
}

/** 根据分组名返回稳定的调色板索引（0 ~ 7）。 */
export function groupColorIndex(name: string): number {
  const clean = sanitizeGroupName(name);
  if (!clean) return 0;
  if (clean in PRESET_COLOR_MAP) return PRESET_COLOR_MAP[clean];
  for (const [k, idx] of Object.entries(PRESET_COLOR_MAP)) {
    if (clean.includes(k)) return idx;
  }
  let h = 2166136261;
  for (let i = 0; i < clean.length; i++) {
    h ^= clean.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return Math.abs(h) % GROUP_COLOR_COUNT;
}

export function formatPromptGroup(name: string, body: string): string {
  const clean = sanitizeGroupName(name);
  if (!clean || !body) return body;
  return `[[#${clean}|${body}]]`;
}

/** 把字符串拆分为普通文本与分组段。 */
export function parsePromptGroups(text: string): PromptGroupSegment[] {
  const s = String(text || "");
  if (!s) return [];
  const out: PromptGroupSegment[] = [];
  let last = 0;
  GROUP_RE.lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = GROUP_RE.exec(s)) !== null) {
    const start = m.index;
    const raw = m[0];
    const name = sanitizeGroupName(m[1]);
    const body = m[2];
    const end = start + raw.length;
    if (!name) continue;
    if (start > last) {
      out.push({ type: "text", value: s.slice(last, start), start: last, end: start });
    }
    const bodyStart = start + 3 + m[1].length + 1;
    out.push({
      type: "group",
      name,
      body,
      raw,
      start,
      end,
      bodyStart,
      bodyEnd: end - 2,
    });
    last = end;
  }
  if (last < s.length) {
    out.push({ type: "text", value: s.slice(last), start: last, end: s.length });
  }
  return out;
}

/** 剥离所有 `[[#分组名|...]]` 外壳，并将分组分隔符 `§`（或相邻分组边界）转为 `, `，返回纯净提示词。 */
export function stripPromptGroups(text: string): string {
  let out = String(text || "");
  // 先清除仅含空白的空分组及其多余分隔符，避免生图时出现多余逗号
  out = out.replace(/\[\[#[^|\[\]\r\n]+\|\s*\]\]/g, "");
  out = out.replace(/^\s*§+\s*|\s*§+\s*$/g, "");
  // 相邻分组间仅用 § 或空白隔开时统一补英文逗号分隔
  out = out.replace(/\]\]\s*§+\s*\[\[#|\]\]\s*\n+\s*\[\[#|\]\]\[\[#/g, "]], [[#");
  out = out.replace(/\s*§+\s*/g, ", ");
  let prev = "";
  while (out !== prev) {
    prev = out;
    out = out.replace(GROUP_RE, (_, _name, body: string) => body);
  }
  // 清理因分组尾部本身已带逗号导致的重复逗号
  out = out.replace(/(?:,\s*){2,}/g, ", ").replace(/\.\s*,/g, ".");
  return out;
}

/** 从提示词中提取已有的「画师串」分组内容（优先匹配 `[[#画师串|...]]`，便于 Agent 精准继承）。 */
export function extractArtistGroup(text: string): { name: string; body: string; raw: string } | null {
  for (const seg of parsePromptGroups(text)) {
    if (seg.type === "group" && (seg.name === "画师串" || seg.name.includes("画师"))) {
      return { name: seg.name, body: seg.body, raw: seg.raw };
    }
  }
  return null;
}

/** 将序列化文本中的 `[start, end)` 选区包裹为一个新分组（自动解包选区内已有分组标记避免嵌套）。 */
export function wrapRangeWithGroup(text: string, start: number, end: number, name: string): {
  text: string;
  caret: number;
} {
  const clean = sanitizeGroupName(name);
  const s = String(text || "");
  const a = Math.max(0, Math.min(start, end, s.length));
  const b = Math.max(a, Math.min(Math.max(start, end), s.length));
  if (!clean || a === b) return { text: s, caret: b };

  // 若选区正好落在某个已有分组内部，避免产生非法嵌套：先将选区前后拆平
  const before = s.slice(0, a);
  const selected = stripPromptGroups(s.slice(a, b));
  const after = s.slice(b);
  if (!selected.trim()) return { text: s, caret: b };

  const wrapped = formatPromptGroup(clean, selected);
  const next = before + wrapped + after;
  return { text: next, caret: before.length + wrapped.length };
}

/** 在序列化文本的 `[start, end)` 处（通常为分组间隔）插入一个新分组，并将光标定位到新分组正文起点。 */
export function insertGroupAt(
  text: string,
  start: number,
  end: number,
  name: string,
): { text: string; caret: number } {
  const clean = sanitizeGroupName(name);
  const s = String(text || "");
  const a = Math.max(0, Math.min(start, end, s.length));
  const b = Math.max(a, Math.min(Math.max(start, end), s.length));
  if (!clean) return { text: s, caret: b };

  const before = s.slice(0, a);
  const after = s.slice(b);
  const prefix = before.length > 0 && !before.endsWith(GROUP_SEP) ? GROUP_SEP : "";
  const suffix = after.length > 0 && !after.startsWith(GROUP_SEP) ? GROUP_SEP : "";
  const group = formatPromptGroup(clean, " ");
  const next = before + prefix + group + suffix + after;
  const caret = before.length + prefix.length + 3 + clean.length + 1;
  return { text: next, caret };
}
