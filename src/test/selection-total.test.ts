import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import type { RuleScanSummary } from "@/types/cleanup";
import { sumRuleBytes, useDedupedBytes } from "@/utils/selection-total";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

const rule = (rule_id: string, total_bytes: number) =>
  ({ rule_id, total_bytes } as unknown as RuleScanSummary);

// Two rules matching the same shader cache, plus the Recycle Bin entry.
const summaries = [rule("d3d", 100), rule("shader", 100), rule("windows_recycle_bin", 40)];

describe("useDedupedBytes", () => {
  beforeEach(() => {
    invokeMock.mockReset();
  });

  it("shows the backend's deduplicated total instead of the per-rule sum", async () => {
    invokeMock.mockResolvedValue({ bytes: 100, items: 1 });
    const ids = ["d3d", "shader"];
    const { result } = renderHook(() =>
      useDedupedBytes(summaries, ids, sumRuleBytes(summaries, ids))
    );
    expect(result.current).toBe(200);
    await waitFor(() => expect(result.current).toBe(100));
    expect(invokeMock).toHaveBeenCalledWith("get_cleanup_selection_total", {
      ruleIds: ["d3d", "shader"],
      skipAdminPaths: false,
    });
  });

  it("adds the Recycle Bin, which has no scanned paths, on top", async () => {
    invokeMock.mockResolvedValue({ bytes: 100, items: 1 });
    const ids = ["shader", "windows_recycle_bin", "d3d"];
    const { result } = renderHook(() =>
      useDedupedBytes(summaries, ids, sumRuleBytes(summaries, ids))
    );
    await waitFor(() => expect(result.current).toBe(140));
    expect(invokeMock.mock.calls[0][1].ruleIds).toEqual(["d3d", "shader"]);
  });

  it("keeps the plain sum when the backend cannot answer", async () => {
    invokeMock.mockImplementation(() => Promise.reject("no scan"));
    const ids = ["d3d", "shader"];
    const { result } = renderHook(() => useDedupedBytes(summaries, ids, 200));
    await waitFor(() => expect(invokeMock).toHaveBeenCalled());
    expect(result.current).toBe(200);
  });
});
