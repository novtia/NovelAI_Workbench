import { describe, expect, it } from "vitest";
import {
  activeCharRefCount,
  activeRefPayload,
  defaultPreciseRef,
  defaultPreferSameOutfit,
  hasActiveRefs,
  infillRefWarning,
  isMediumEffort,
  REF_SLIDER_STEP,
  refStrengthToSlider,
  sliderToRefStrength,
} from "./studio";

const HASH = "A".repeat(64);

describe("precise reference helpers", () => {
  it("maps slider track with 1.0 exactly at midpoint", () => {
    expect(refStrengthToSlider(0)).toBe(0);
    expect(refStrengthToSlider(1)).toBe(0.5);
    expect(refStrengthToSlider(5)).toBe(1);
    expect(refStrengthToSlider(-1.5)).toBe(0);
    expect(refStrengthToSlider(9)).toBe(1);

    expect(sliderToRefStrength(0)).toBe(0);
    expect(sliderToRefStrength(0.5)).toBe(1);
    expect(sliderToRefStrength(1)).toBe(5);
    // 0.5 必须精准落在 REF_SLIDER_STEP 的整数倍上
    expect(Number.isInteger(0.5 / REF_SLIDER_STEP)).toBe(true);
    expect(sliderToRefStrength(0.5 + REF_SLIDER_STEP)).toBe(1.02);
    expect(sliderToRefStrength(0.5 - REF_SLIDER_STEP)).toBe(0.995);
  });

  it("applies default preferSameOutfit per reference type", () => {
    expect(defaultPreferSameOutfit("character&style")).toBe(true);
    expect(defaultPreferSameOutfit("character")).toBe(false);
    expect(defaultPreferSameOutfit("style")).toBe(false);
    expect(defaultPreferSameOutfit("outfit")).toBe(false);
  });

  it("filters disabled references and counts character blending refs", () => {
    const r1 = defaultPreciseRef({ blobHash: HASH, url: "/a", width: 832, height: 1216 }, "character");
    const r2 = defaultPreciseRef({ blobHash: "b".repeat(64), url: "/b", width: 832, height: 1216 }, "character&style");
    const r3 = defaultPreciseRef({ blobHash: "c".repeat(64), url: "/c", width: 832, height: 1216 }, "outfit");
    const r4 = {
      ...defaultPreciseRef({ blobHash: "d".repeat(64), url: "/d", width: 832, height: 1216 }, "character"),
      enabled: false,
    };
    expect(hasActiveRefs([r4])).toBe(false);
    expect(hasActiveRefs([r1, r4])).toBe(true);
    expect(activeCharRefCount([r1, r2, r3, r4])).toBe(2);
    const payload = activeRefPayload([r1, r3, r4]);
    expect(payload).toHaveLength(2);
    expect(payload[0].blobHash).toBe("a".repeat(64));
    expect(payload[0].enabled).toBe(true);
    expect(payload[1].type).toBe("outfit");
  });

  it("disables medium effort when active references exist", () => {
    const form = { model: "nai-diffusion-5-full", effort: "medium" };
    expect(isMediumEffort(form)).toBe(true);
    expect(isMediumEffort(form, false)).toBe(true);
    expect(isMediumEffort(form, true)).toBe(false);
  });

  it("distinguishes Full and Curated infill warnings", () => {
    expect(infillRefWarning("nai-diffusion-5-full")).toContain("完整");
    expect(infillRefWarning("nai-diffusion-5-curated")).toContain("精选");
  });
});
