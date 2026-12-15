import { applyMute, fixCardRaw, formatArtistCard, formatArtistGroup, formatWeight, splitPromptSegments, type ArtistCard } from "@/data/artistCards";
import { formatPromptGroup, GROUP_SEP, groupColorIndex, parsePromptGroups, sanitizeGroupName } from "@/data/promptGroups";
import { highlight, weightStyle } from "@/data/studio";

/**
 * 提示词编辑器的 DOM 工具。
 * 编辑器是一个 contenteditable：普通文字是文本节点，画师 tag 是不可编辑的内联卡片，
 * 分组是带背景色和标签徽章的内联包裹元素（`.prompt-group`），
 * 末尾固定一个 <br data-end> 让最后一个换行能显示出来。
 * 所有函数都以「序列化后的字符串偏移」为准，卡片按它的原文长度计，分组按 `[[#分组名|...]]` 长度计。
 */

export const CARD_CLASS = "artist-card";
export const GROUP_CLASS = "prompt-group";
const GROUP_BADGE_ATTR = "data-pg-badge";
const GROUP_SEP_ATTR = "data-pg-sep";
const NEUTRAL_BG = "rgba(21, 20, 15, .06)";

export function isCardEl(n: Node | null | undefined): n is HTMLElement {
  return !!n && n.nodeType === 1 && (n as HTMLElement).classList.contains(CARD_CLASS);
}

export function isGroupEl(n: Node | null | undefined): n is HTMLElement {
  return !!n && n.nodeType === 1 && (n as HTMLElement).classList.contains(GROUP_CLASS);
}

export function isGroupBadgeEl(n: Node | null | undefined): n is HTMLElement {
  return !!n && n.nodeType === 1 && (n as HTMLElement).hasAttribute(GROUP_BADGE_ATTR);
}

export function isGroupSepEl(n: Node | null | undefined): n is HTMLElement {
  return !!n && n.nodeType === 1 && (n as HTMLElement).hasAttribute(GROUP_SEP_ATTR);
}

function sepText(el: HTMLElement): string {
  return el.getAttribute(GROUP_SEP_ATTR) === "0" ? "" : GROUP_SEP;
}

function createGroupSepEl(emitSep = true): HTMLElement {
  const s = document.createElement("span");
  s.className = "pg-sep";
  s.contentEditable = "false";
  s.setAttribute(GROUP_SEP_ATTR, emitSep ? "1" : "0");

  const line = document.createElement("span");
  line.className = "pg-sep-line";

  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "pg-sep-btn";
  btn.dataset.act = "insert-group";
  btn.tabIndex = -1;
  btn.title = "在此处添加新分组";
  btn.setAttribute("aria-label", "在此处添加新分组");
  btn.textContent = "+ 添加分组";

  s.append(line, btn);
  return s;
}

export function groupOf(root: HTMLElement, node: Node | null): HTMLElement | null {
  let n: Node | null = node;
  while (n && n !== root) {
    if (isGroupEl(n)) return n;
    n = n.parentNode;
  }
  return null;
}

export function groupName(el: HTMLElement): string {
  return el.dataset.group || "";
}

export function createGroupEl(name: string): HTMLElement {
  const clean = sanitizeGroupName(name) || "分组";
  const el = document.createElement("span");
  el.className = GROUP_CLASS;
  el.dataset.group = clean;
  el.dataset.gcolor = String(groupColorIndex(clean));

  const badge = document.createElement("span");
  badge.className = "pg-badge";
  badge.contentEditable = "false";
  badge.setAttribute(GROUP_BADGE_ATTR, "");

  const label = document.createElement("span");
  label.className = "pg-label";
  label.textContent = clean;

  const del = document.createElement("button");
  del.type = "button";
  del.className = "pg-ungroup";
  del.dataset.act = "ungroup";
  del.tabIndex = -1;
  del.title = `取消「${clean}」分组`;
  del.setAttribute("aria-label", `取消「${clean}」分组`);
  del.textContent = "×";

  badge.append(label, del);
  el.appendChild(badge);
  return el;
}

/** 取消分组：移除外壳和徽章，保留内部所有文本与画师卡片。 */
export function unwrapGroupEl(groupEl: HTMLElement) {
  const parent = groupEl.parentNode;
  if (!parent) return;
  const kids = Array.from(groupEl.childNodes).filter((c) => !isGroupBadgeEl(c));
  for (const k of kids) parent.insertBefore(k, groupEl);
  groupEl.remove();
  parent.normalize();
}

/** 重命名分组并同步更新配色和徽章文字。 */
export function renameGroupEl(groupEl: HTMLElement, nextName: string) {
  const clean = sanitizeGroupName(nextName);
  if (!clean) return;
  groupEl.dataset.group = clean;
  groupEl.dataset.gcolor = String(groupColorIndex(clean));
  const label = groupEl.querySelector<HTMLElement>(".pg-label");
  if (label) label.textContent = clean;
  const del = groupEl.querySelector<HTMLElement>(".pg-ungroup");
  if (del) {
    del.title = `取消「${clean}」分组`;
    del.setAttribute("aria-label", `取消「${clean}」分组`);
  }
}

function isEndEl(n: Node | null | undefined) {
  return !!n && n.nodeType === 1 && (n as HTMLElement).hasAttribute("data-end");
}

function endEl() {
  const br = document.createElement("br");
  br.setAttribute("data-end", "");
  return br;
}

export function cardWeight(el: HTMLElement): number | null {
  const w = el.dataset.weight;
  return w ? Number(w) : null;
}

export function cardName(el: HTMLElement) {
  return el.dataset.name || "";
}

/** 卡片里的全部画师名（多画师共用权重时不止一个）。 */
export function cardNames(el: HTMLElement) {
  const list = (el.dataset.names || "").split("\n").filter(Boolean);
  return list.length ? list : [cardName(el)].filter(Boolean);
}

function paintCard(el: HTMLElement, weight: number | null) {
  el.dataset.weight = weight == null ? "" : String(weight);
  el.style.background = weight == null ? NEUTRAL_BG : weightStyle(weight);
  el.classList.toggle("no-weight", weight == null);
  const input = el.querySelector<HTMLInputElement>("input.ac-w");
  if (input) input.value = weight == null ? "" : formatWeight(weight);
}

function button(act: "dec" | "inc", label: string, title: string) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "ac-btn";
  b.dataset.act = act;
  b.tabIndex = -1;
  b.title = title;
  b.textContent = label;
  return b;
}

function paintMute(el: HTMLElement, muted: boolean) {
  el.classList.toggle("is-off", muted);
  const tip = muted ? "点击启用" : "点击屏蔽";
  el.querySelectorAll<HTMLElement>(".ac-name").forEach((name) => {
    name.title = tip;
    name.setAttribute("aria-pressed", muted ? "true" : "false");
  });
}

export function createCardEl(card: Pick<ArtistCard, "raw" | "name" | "weight"> & Partial<Pick<ArtistCard, "names" | "inner" | "muted">>) {
  const names = card.names?.length ? card.names : [card.name];
  const el = document.createElement("span");
  el.className = CARD_CLASS;
  el.contentEditable = "false";
  // 闭合 `::` 紧贴数字会被模型读成权重，渲染成卡片时顺手补上空格。
  el.dataset.raw = fixCardRaw(card.raw);
  el.dataset.name = names[0];
  el.dataset.names = names.join("\n");
  // 多画师共用权重时，改权重要保留原内容，所以把 inner 记下来。
  if (names.length > 1 && card.inner) el.dataset.inner = card.inner;

  const input = document.createElement("input");
  input.type = "text";
  input.className = "ac-w";
  input.inputMode = "decimal";
  input.autocomplete = "off";
  input.spellcheck = false;
  input.placeholder = "1";
  input.setAttribute("aria-label", `${names.join(", ")} 权重`);

  const nameEls: Node[] = [];
  names.forEach((n, i) => {
    if (i) nameEls.push(document.createTextNode(", "));
    const name = document.createElement("span");
    name.className = "ac-name";
    name.setAttribute("data-artist-hover", "");
    name.setAttribute("role", "button");
    name.dataset.name = n;
    name.textContent = i ? n : `artist:${n}`;
    nameEls.push(name);
  });

  // 删除按钮悬浮在卡片右上角，不占宽度，只在悬停时出现。
  const del = document.createElement("button");
  del.type = "button";
  del.className = "ac-del";
  del.dataset.act = "del";
  del.tabIndex = -1;
  del.title = "删除";
  del.setAttribute("aria-label", `删除 ${names.join(", ")}`);
  del.textContent = "×";

  el.append(button("dec", "−", "减 0.1"), input, button("inc", "+", "加 0.1"), ...nameEls, del);
  paintCard(el, card.weight);
  paintMute(el, Boolean(card.muted));
  return el;
}

/** 屏蔽或启用：只改这张卡片的原文和样式，权重保持不变。 */
export function setCardMuted(el: HTMLElement, muted: boolean) {
  el.dataset.raw = applyMute(el.dataset.raw || "", muted);
  paintMute(el, muted);
}

/** 改权重：重写这张卡的原文（null 表示去掉权重）。 */
export function setCardWeight(el: HTMLElement, weight: number | null) {
  const inner = el.dataset.inner;
  const formatted = inner ? formatArtistGroup(inner, weight) : formatArtistCard(cardName(el), weight);
  el.dataset.raw = applyMute(formatted, el.classList.contains("is-off"));
  paintCard(el, weight);
}

/**
 * 实时渲染时，光标正在编辑的那一段 tag 先不要变成卡片，否则打到一半（`artist:fo|`）就被抢走了：
 *  - 光标严格落在 tag 中间：一律保留成文字；
 *  - 光标正好在末尾：只有无权重、无括号的 `artist:name`（后面还可能继续打字）保留成文字，
 *    写完了的 `0.5::artist:x::` / `[artist:x]` 立刻变卡片。
 */
export function stillTyping(card: { start: number; end: number; weight: number | null; bracket: boolean }, caret: number | null | undefined) {
  if (caret == null) return false;
  if (caret > card.start && caret < card.end) return true;
  return caret === card.end && card.weight == null && !card.bracket;
}

/** 渲染成卡片后，原文里补了空格会让光标之前多出几个字符；把光标偏移换算成渲染后的偏移。 */
export function caretAfterRender(value: string, caret: number) {
  let shift = 0;
  const countIn = (chunk: string, base: number) => {
    const relCaret = caret >= base && caret <= base + chunk.length ? caret - base : null;
    for (const seg of splitPromptSegments(chunk)) {
      if (seg.type !== "card" || base + seg.card.end > caret || stillTyping(seg.card, relCaret)) continue;
      shift += fixCardRaw(seg.card.raw).length - seg.card.raw.length;
    }
  };
  for (const g of parsePromptGroups(value)) {
    if (g.type === "text") countIn(g.value, g.start);
    else countIn(g.body, g.bodyStart);
  }
  return caret + shift;
}

function appendSegments(container: HTMLElement, text: string, relCaret: number | null | undefined) {
  for (const seg of splitPromptSegments(text)) {
    if (seg.type === "card" && !stillTyping(seg.card, relCaret)) {
      container.appendChild(createCardEl(seg.card));
      continue;
    }
    const tpl = document.createElement("template");
    tpl.innerHTML = highlight(seg.type === "card" ? seg.card.raw : seg.value);
    container.appendChild(tpl.content);
  }
}

export function buildEditor(root: HTMLElement, value: string, opts?: { caret?: number | null }) {
  root.textContent = "";
  const caret = opts?.caret;
  const parts = parsePromptGroups(value);
  const hasGroup = parts.some((p) => p.type === "group");
  if (hasGroup && parts[0]?.type === "group") {
    root.appendChild(createGroupSepEl(false));
  }
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i];
    if (part.type === "text") {
      const prevIsGroup = i > 0 && parts[i - 1].type === "group";
      const nextIsGroup = i + 1 < parts.length && parts[i + 1].type === "group";
      // 两个分组之间仅有 § 或孤立逗号/空白时，渲染为分组间隔，界面不再出现孤立逗号
      if (prevIsGroup && nextIsGroup && /^[\s,，§]+$/.test(part.value)) {
        root.appendChild(createGroupSepEl(true));
        continue;
      }
      if (part.value === GROUP_SEP) {
        root.appendChild(createGroupSepEl(true));
        continue;
      }
      const rel = caret != null && caret >= part.start && caret <= part.end ? caret - part.start : null;
      appendSegments(root, part.value, rel);
      continue;
    }
    if (i > 0 && parts[i - 1].type === "group") {
      root.appendChild(createGroupSepEl(false));
    }
    const gEl = createGroupEl(part.name);
    const rel = caret != null && caret >= part.bodyStart && caret <= part.bodyEnd ? caret - part.bodyStart : null;
    appendSegments(gEl, part.body, rel);
    root.appendChild(gEl);
  }
  if (hasGroup && parts[parts.length - 1]?.type === "group") {
    root.appendChild(createGroupSepEl(false));
  }
  root.appendChild(endEl());
  refreshEmpty(root);
}

/** 如果按当前文字重新渲染，结果和现在的 DOM 不一样（该变卡片、权重色该变了），才需要重建。 */
export function needsRender(root: HTMLElement, value: string, caret: number | null) {
  const probe = document.createElement("div");
  buildEditor(probe, value, { caret });
  return probe.innerHTML !== root.innerHTML;
}

/** 编辑器外面真正在滚动的那一层（重建 DOM 时用它保住滚动位置）。 */
export function scrollParentOf(root: HTMLElement) {
  let box: HTMLElement | null = root;
  while (box && !(box.scrollHeight > box.clientHeight && /(auto|scroll)/.test(getComputedStyle(box).overflowY))) {
    box = box.parentElement;
  }
  return box;
}

export function refreshEmpty(root: HTMLElement, known?: string) {
  root.toggleAttribute("data-empty", (known ?? serializeNode(root)) === "");
}

/** 保证只有一个末尾占位，且在最后。 */
export function ensureEnd(root: HTMLElement) {
  const marks = root.querySelectorAll("[data-end]");
  if (marks.length === 1 && root.lastChild === marks[0]) return;
  marks.forEach((n) => n.remove());
  root.appendChild(endEl());
}

export function serializeNode(node: Node): string {
  let out = "";
  node.childNodes.forEach((c) => {
    if (c.nodeType === 3) out += (c as Text).data;
    else if (isGroupBadgeEl(c)) return;
    else if (isGroupSepEl(c)) out += sepText(c);
    else if (isCardEl(c)) out += c.dataset.raw || "";
    else if (isGroupEl(c)) {
      const inner = serializeNode(c);
      if (inner) out += formatPromptGroup(groupName(c), inner);
    } else if (c.nodeName === "BR") return;
    else if (c.nodeType === 1 || c.nodeType === 11) out += serializeNode(c);
  });
  return out;
}

function groupPrefixLen(el: HTMLElement): number {
  const n = sanitizeGroupName(groupName(el));
  return n ? n.length + 4 : 0; // "[[#" + name + "|"
}

function lenOf(n: Node): number {
  if (n.nodeType === 3) return (n as Text).data.length;
  if (isGroupBadgeEl(n)) return 0;
  if (isGroupSepEl(n)) return sepText(n).length;
  if (isCardEl(n)) return (n.dataset.raw || "").length;
  if (isGroupEl(n)) {
    const inner = serializeNode(n);
    return inner ? formatPromptGroup(groupName(n), inner).length : 0;
  }
  if (n.nodeName === "BR") return 0;
  return serializeNode(n).length;
}

export function cardOf(root: HTMLElement, node: Node | null) {
  let n: Node | null = node;
  while (n && n !== root) {
    if (isCardEl(n) || isGroupBadgeEl(n) || isGroupSepEl(n)) return n;
    n = n.parentNode;
  }
  return null;
}

function offsetOf(root: HTMLElement, node: Node, off: number) {
  let total = 0;
  const visit = (cur: Node): boolean => {
    if (cur === node) {
      if (cur.nodeType === 3) total += off;
      else {
        if (isGroupEl(cur)) total += groupPrefixLen(cur);
        for (let i = 0; i < off && i < cur.childNodes.length; i++) total += lenOf(cur.childNodes[i]);
      }
      return true;
    }
    if (cur.nodeType === 3 || isGroupBadgeEl(cur) || isGroupSepEl(cur) || isCardEl(cur) || cur.nodeName === "BR") {
      total += lenOf(cur);
      return false;
    }
    if (isGroupEl(cur)) {
      const inner = serializeNode(cur);
      if (!inner) return false;
      const prefix = groupPrefixLen(cur);
      total += prefix;
      for (const c of Array.from(cur.childNodes)) {
        if (visit(c)) return true;
      }
      total += 2; // "]]"
      return false;
    }
    for (const c of Array.from(cur.childNodes)) if (visit(c)) return true;
    return false;
  };
  visit(root);
  return total;
}

/** 返回当前非折叠选区在序列化字符串中的起止偏移；无有效选区返回 null。 */
export function getSelectionRangeOffsets(root: HTMLElement): { start: number; end: number } | null {
  const sel = window.getSelection();
  if (!sel || !sel.rangeCount || sel.isCollapsed) return null;
  const range = sel.getRangeAt(0);
  if (!root.contains(range.commonAncestorContainer)) return null;
  const a = offsetOf(root, range.startContainer, range.startOffset);
  const b = offsetOf(root, range.endContainer, range.endOffset);
  const start = Math.min(a, b);
  const end = Math.max(a, b);
  return end > start ? { start, end } : null;
}

function selectionInEditor(root: HTMLElement) {
  const sel = window.getSelection();
  if (!sel || !sel.rangeCount || !sel.focusNode) return null;
  if (!root.contains(sel.focusNode) || cardOf(root, sel.focusNode)) return null;
  return sel;
}

/** 光标（选区终点）在序列化字符串里的偏移；不在编辑器里返回 null。 */
export function getCaretOffset(root: HTMLElement): number | null {
  const sel = selectionInEditor(root);
  if (!sel || !sel.focusNode) return null;
  return offsetOf(root, sel.focusNode, sel.focusOffset);
}

export function positionAt(root: HTMLElement, offset: number): { node: Node; offset: number } {
  let remaining = Math.max(0, offset);
  let found: { node: Node; offset: number } | null = null;
  const visit = (parent: Node): boolean => {
    const kids = Array.from(parent.childNodes);
    for (let i = 0; i < kids.length; i++) {
      const c = kids[i];
      if (c.nodeType === 3) {
        const len = (c as Text).data.length;
        if (remaining <= len) {
          found = { node: c, offset: remaining };
          return true;
        }
        remaining -= len;
      } else if (isGroupBadgeEl(c)) {
        continue;
      } else if (isGroupSepEl(c)) {
        remaining = Math.max(0, remaining - sepText(c).length);
        continue;
      } else if (isCardEl(c)) {
        if (remaining === 0) {
          found = { node: parent, offset: i };
          return true;
        }
        remaining -= lenOf(c);
        if (remaining < 0) {
          found = { node: parent, offset: i + 1 };
          return true;
        }
      } else if (isGroupEl(c)) {
        const totalLen = lenOf(c);
        if (totalLen === 0) continue;
        if (remaining === 0) {
          found = { node: parent, offset: i };
          return true;
        }
        const prefix = groupPrefixLen(c);
        if (remaining < totalLen) {
          remaining = Math.max(0, remaining - prefix);
          if (visit(c)) return true;
          found = { node: parent, offset: i + 1 };
          return true;
        }
        remaining -= totalLen;
      } else if (isEndEl(c)) {
        found = { node: parent, offset: i };
        return true;
      } else if (c.nodeName !== "BR" && visit(c)) {
        return true;
      }
    }
    return false;
  };
  visit(root);
  return found ?? { node: root, offset: Math.max(0, root.childNodes.length - 1) };
}

export function setCaretOffset(root: HTMLElement, offset: number) {
  const sel = window.getSelection();
  if (!sel) return;
  const pos = positionAt(root, offset);
  const range = document.createRange();
  range.setStart(pos.node, pos.offset);
  range.collapse(true);
  sel.removeAllRanges();
  sel.addRange(range);
}

/** 在选区处插入纯文本（替换选区）；选区不在编辑器里则插在末尾。 */
export function insertPlainText(root: HTMLElement, text: string) {
  const sel = window.getSelection();
  if (!sel) return;
  let range: Range;
  if (sel.rangeCount && root.contains(sel.getRangeAt(0).startContainer) && !cardOf(root, sel.getRangeAt(0).startContainer)) {
    range = sel.getRangeAt(0);
  } else {
    range = document.createRange();
    const pos = positionAt(root, Number.MAX_SAFE_INTEGER);
    range.setStart(pos.node, pos.offset);
    range.collapse(true);
  }
  range.deleteContents();
  const tn = document.createTextNode(text);
  range.insertNode(tn);
  range.setStartAfter(tn);
  range.collapse(true);
  sel.removeAllRanges();
  sel.addRange(range);
  root.normalize();
}

/** 选区对应的纯文本（卡片按原文）。 */
export function serializeSelection(root: HTMLElement) {
  const sel = window.getSelection();
  if (!sel || !sel.rangeCount) return "";
  const range = sel.getRangeAt(0);
  if (!root.contains(range.commonAncestorContainer)) return "";
  return serializeNode(range.cloneContents());
}

export function deleteSelection(root: HTMLElement) {
  const sel = window.getSelection();
  if (!sel || !sel.rangeCount) return;
  const range = sel.getRangeAt(0);
  if (!root.contains(range.commonAncestorContainer)) return;
  range.deleteContents();
  root.normalize();
}

/**
 * 光标前面「当前这一段文字」：从上一个逗号 / 换行 / 卡片之后到光标。
 * 只在光标折叠、且不在卡片里时有值。
 */
export function segmentBeforeCaret(root: HTMLElement): string | null {
  const sel = selectionInEditor(root);
  if (!sel || !sel.isCollapsed || !sel.focusNode) return null;
  let text = "";
  const take = (n: Node) => {
    if (n.nodeType === 3) text += (n as Text).data;
    else if (isGroupBadgeEl(n)) return;
    else if (isGroupSepEl(n)) {
      text += "\n";
      return;
    }
    else if (isCardEl(n)) text += "\n";
    else if (n.nodeName !== "BR") n.childNodes.forEach(take);
  };
  const walk = (n: Node): boolean => {
    if (n === sel.focusNode) {
      if (n.nodeType === 3) text += (n as Text).data.slice(0, sel.focusOffset);
      else Array.from(n.childNodes).slice(0, sel.focusOffset).forEach(take);
      return true;
    }
    for (const c of Array.from(n.childNodes)) {
      if (c === sel.focusNode || c.contains(sel.focusNode)) {
        if (walk(c)) return true;
      } else take(c);
    }
    return false;
  };
  if (sel.focusNode !== root) walk(root);
  else Array.from(root.childNodes).slice(0, sel.focusOffset).forEach(take);
  const idx = Math.max(text.lastIndexOf(","), text.lastIndexOf("，"), text.lastIndexOf("\n"));
  return text.slice(idx + 1);
}

/** 光标在屏幕上的位置，用来摆联想列表。 */
export function caretRect(root: HTMLElement): DOMRect {
  const sel = selectionInEditor(root);
  if (sel && sel.rangeCount) {
    const range = sel.getRangeAt(0).cloneRange();
    range.collapse(false);
    const rects = range.getClientRects();
    const r = rects.length ? rects[rects.length - 1] : range.getBoundingClientRect();
    if (r && (r.width || r.height || r.top || r.left)) return r;
    const parent = range.startContainer.nodeType === 1 ? (range.startContainer as HTMLElement) : range.startContainer.parentElement;
    const child = parent?.childNodes[range.startOffset] as HTMLElement | undefined;
    if (child?.getBoundingClientRect) {
      const b = child.getBoundingClientRect();
      if (b.height) return b;
    }
  }
  const b = root.getBoundingClientRect();
  return new DOMRect(b.left + 12, b.top + 10, 1, 18);
}

/** 某个节点结束处在序列化字符串里的偏移。 */
export function offsetAfterNode(root: HTMLElement, node: Node) {
  const parent = node.parentNode;
  if (!parent) return 0;
  return offsetOf(root, parent, Array.prototype.indexOf.call(parent.childNodes, node) + 1);
}

/** 某个节点起点在序列化字符串里的偏移。 */
export function offsetBeforeNode(root: HTMLElement, node: Node) {
  const parent = node.parentNode;
  if (!parent) return 0;
  return offsetOf(root, parent, Array.prototype.indexOf.call(parent.childNodes, node));
}

/** 光标跑出可视区时把它滚回来（程序设置光标不会自动滚动）。 */
export function revealCaret(root: HTMLElement) {
  let box: HTMLElement | null = root;
  while (box && !(box.scrollHeight > box.clientHeight && /(auto|scroll)/.test(getComputedStyle(box).overflowY))) {
    box = box.parentElement;
  }
  if (!box) return;
  const r = caretRect(root);
  const b = box.getBoundingClientRect();
  if (r.bottom > b.bottom - 24) box.scrollTop += r.bottom - b.bottom + 34;
  else if (r.top < b.top + 6) box.scrollTop -= b.top - r.top + 10;
}

export function currentCardNames(root: HTMLElement) {
  return Array.from(root.querySelectorAll<HTMLElement>(`.${CARD_CLASS}`)).flatMap(cardNames);
}
