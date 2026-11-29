import { describe, it, expect } from "vitest";
import { selectedSavingsBytes } from "@/utils/duplicate-savings";

const f = (selected: boolean, is_hardlink_or_clone = false) => ({ selected, is_hardlink_or_clone });

describe("selectedSavingsBytes", () => {
  it("counts each selected real copy once", () => {
    expect(selectedSavingsBytes([{ file_size: 10, files: [f(false), f(true), f(true)] }])).toBe(20);
  });

  it("does not count hard links, which free no space", () => {
    expect(selectedSavingsBytes([{ file_size: 10, files: [f(false), f(true, true), f(true)] }])).toBe(10);
  });

  it("never counts the last copy", () => {
    expect(selectedSavingsBytes([{ file_size: 10, files: [f(true), f(true)] }])).toBe(10);
  });
});
