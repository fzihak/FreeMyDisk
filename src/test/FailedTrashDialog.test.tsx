import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  FailedTrashDialog,
  failedTrashItems,
  type FailedTrashItem,
} from "@/components/cleanup/FailedTrashDialog";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const results = [
  { path: "C:/Chrome/Cache", success: false, bytes_freed: 0, route_used: "trash", error: "in_use" },
  { path: "C:/thumbcache_16.db", success: false, bytes_freed: 0, route_used: "trash", error: "trash_unavailable" },
  { path: "C:/ok.tmp", success: true, bytes_freed: 10, route_used: "trash" },
];

const Harness = ({ onClose }: { onClose: () => void }) => {
  const [items, setItems] = useState<FailedTrashItem[]>(
    failedTrashItems(results, ["C:/Chrome/Cache", "C:/thumbcache_16.db"])
  );
  return <FailedTrashDialog items={items} onChange={setItems} onClose={onClose} />;
};

describe("FailedTrashDialog", () => {
  beforeEach(() => vi.mocked(invoke).mockReset());

  it("lists every refused item at once and closes on Escape", () => {
    const onClose = vi.fn();
    render(<Harness onClose={onClose} />);
    expect(screen.getByText("C:/Chrome/Cache")).toBeInTheDocument();
    expect(screen.getByText("C:/thumbcache_16.db")).toBeInTheDocument();
    expect(screen.queryByText("C:/ok.tmp")).not.toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });

  it("deletes all pending items and counts a partial delete as handled", async () => {
    vi.mocked(invoke).mockImplementation(async (_cmd, args) => {
      const path = (args as { path?: string } | undefined)?.path ?? "";
      return path.includes("Chrome")
        ? { path, success: false, bytes_freed: 500, route_used: "permanent", error: "1 file(s) could not be removed (in use)" }
        : { path, success: true, bytes_freed: 20, route_used: "permanent" };
    });
    const onClose = vi.fn();
    const { container } = render(<Harness onClose={onClose} />);
    const danger = Array.from(container.querySelectorAll("button")).pop()!;
    fireEvent.click(danger);
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === "force_delete_permanently")).toHaveLength(2);
    expect(invoke).toHaveBeenCalledWith("force_delete_permanently", { path: "C:/Chrome/Cache" });
  });
});
