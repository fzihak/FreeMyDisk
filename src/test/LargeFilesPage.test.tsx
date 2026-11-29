import { describe, it, expect, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import { useSettingsStore } from "@/stores/settings-store";
import { LargeFilesPage } from "@/pages/LargeFilesPage";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue([]),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: vi.fn(),
}));

describe("LargeFilesPage", () => {
  it("starts with the size threshold chosen in Settings", () => {
    useSettingsStore.setState({ largeFileThresholdMb: 1024 });
    render(<LargeFilesPage />);
    const select = screen.getByRole("combobox") as HTMLSelectElement;
    expect(select.value).toBe("1024");
  });
});
