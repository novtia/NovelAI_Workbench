import { describe, expect, it } from "vitest";
import { defaultForm, formToPayload } from "./studio";
import {
  groupColorIndex,
  insertGroupAt,
  parsePromptGroups,
  stripPromptGroups,
  wrapRangeWithGroup,
} from "./promptGroups";

describe("promptGroups", () => {
  it("parses and strips inline group markers cleanly", () => {
    const raw =
      "[[#画师串|artist:ciloranko, 0.8::artist:ask_(askzy)::]], [[#人物外貌|1girl, white hair, red eyes]]";
    const segs = parsePromptGroups(raw);
    expect(segs).toHaveLength(3);
    expect(segs[0]).toMatchObject({ type: "group", name: "画师串" });
    expect(segs[1]).toMatchObject({ type: "text", value: ", " });
    expect(segs[2]).toMatchObject({ type: "group", name: "人物外貌", body: "1girl, white hair, red eyes" });

    expect(stripPromptGroups(raw)).toBe(
      "artist:ciloranko, 0.8::artist:ask_(askzy)::, 1girl, white hair, red eyes",
    );

    const withSep =
      "[[#画质画风|best quality, absurdres]]§[[#画师串|artist:ciloranko]]§[[#人物外貌|1girl, white hair]]";
    expect(stripPromptGroups(withSep)).toBe(
      "best quality, absurdres, artist:ciloranko, 1girl, white hair",
    );
  });

  it("wraps selection range into a named group without nesting", () => {
    const base = "artist:ciloranko, 1girl, white hair";
    const res = wrapRangeWithGroup(base, 0, "artist:ciloranko".length, "画师串");
    expect(res.text).toBe("[[#画师串|artist:ciloranko]], 1girl, white hair");

    // 跨已有分组再选区重分组时自动解包避免嵌套
    const rewrapped = wrapRangeWithGroup(res.text, 0, res.text.length, "全部");
    expect(rewrapped.text).toBe("[[#全部|artist:ciloranko, 1girl, white hair]]");
  });

  it("assigns distinct preset colors and strips groups in formToPayload", () => {
    expect(groupColorIndex("画师串")).not.toBe(groupColorIndex("人物外貌"));
    expect(groupColorIndex("环境场景")).not.toBe(groupColorIndex("画面剧情"));

    const form = {
      ...defaultForm(),
      prompt: "[[#画师串|artist:ciloranko]], [[#人物外貌|1girl, silver hair]]",
      uc: "[[#基础负面|lowres, bad anatomy]]",
    };
    const payload = formToPayload(form);
    expect(payload.prompt).toBe("artist:ciloranko, 1girl, silver hair");
    expect(payload.uc).toBe("lowres, bad anatomy");
  });

  it("inserts a new group between, before, or after existing groups", () => {
    const base = "[[#画质画风|best quality]]§[[#人物外貌|1girl]]";
    const sepAt = base.indexOf("§");
    const mid = insertGroupAt(base, sepAt, sepAt + 1, "画师串");
    expect(mid.text).toBe("[[#画质画风|best quality]]§[[#画师串| ]]§[[#人物外貌|1girl]]");
    expect(mid.text.slice(mid.caret, mid.caret + 1)).toBe(" ");
    expect(stripPromptGroups(mid.text)).toBe("best quality, 1girl");

    const top = insertGroupAt(base, 0, 0, "画师串");
    expect(top.text).toBe("[[#画师串| ]]§[[#画质画风|best quality]]§[[#人物外貌|1girl]]");
    expect(stripPromptGroups(top.text)).toBe("best quality, 1girl");

    const bottom = insertGroupAt(base, base.length, base.length, "画面剧情");
    expect(bottom.text).toBe("[[#画质画风|best quality]]§[[#人物外貌|1girl]]§[[#画面剧情| ]]");
    expect(stripPromptGroups(bottom.text)).toBe("best quality, 1girl");
  });
});
