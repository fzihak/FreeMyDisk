import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import { UninstallProgress } from "@/components/applications/UninstallProgress";

type Payload = { appId: string; stage: string; totalBytes?: number; removedBytes?: number; stalled?: boolean };
type Handler = (e: { payload: Payload }) => void;
let handler: Handler | undefined;

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_name: string, cb: Handler) => {
    handler = cb;
    return () => {};
  }),
}));

describe("UninstallProgress", () => {
  beforeEach(() => {
    handler = undefined;
    vi.mocked(listen).mockClear();
  });

  it("shows each step and moves on when the backend reports one", async () => {
    render(<UninstallProgress appId="office" appName="Office" wasRunning={false} onStop={() => {}} />);
    expect(screen.getByText("Uninstalling Office")).toBeInTheDocument();
    // Not running, so there is no "closing the app" step.
    expect(screen.queryByText("Closing the app")).not.toBeInTheDocument();
    expect(screen.getByText(/If Windows asks for permission/)).toBeInTheDocument();

    await act(async () => {});
    act(() => handler?.({ payload: { appId: "office", stage: "confirming_removal" } }));
    expect(screen.getByText(/Microsoft Office can take a few minutes/)).toBeInTheDocument();
    expect(screen.queryByText(/If Windows asks for permission/)).not.toBeInTheDocument();

    // Events for another app are ignored.
    act(() => handler?.({ payload: { appId: "other", stage: "scanning_leftovers" } }));
    expect(screen.getByText(/Microsoft Office can take a few minutes/)).toBeInTheDocument();
  });

  it("shows how much of the install folder is gone, and a stall", async () => {
    render(<UninstallProgress appId="x" appName="X" wasRunning={false} onStop={() => {}} />);
    await act(async () => {});
    act(() => handler?.({ payload: { appId: "x", stage: "confirming_removal" } }));
    expect(screen.getByText(/reports no progress/)).toBeInTheDocument();

    act(() =>
      handler?.({
        payload: { appId: "x", stage: "confirming_removal", totalBytes: 2048, removedBytes: 1024, stalled: false },
      })
    );
    expect(screen.getByText("50% removed (1.0 KB of 2.0 KB)")).toBeInTheDocument();
    expect(screen.queryByText(/Nothing has been removed/)).not.toBeInTheDocument();

    act(() =>
      handler?.({
        payload: { appId: "x", stage: "confirming_removal", totalBytes: 2048, removedBytes: 1024, stalled: true },
      })
    );
    expect(screen.getByText(/Nothing has been removed for a minute/)).toBeInTheDocument();
  });

  it("calls onStop from Stop waiting", () => {
    const onStop = vi.fn();
    render(<UninstallProgress appId="a" appName="App" wasRunning onStop={onStop} />);
    expect(screen.getByText("Closing the app")).toBeInTheDocument();
    fireEvent.click(screen.getByText("Stop waiting"));
    expect(onStop).toHaveBeenCalled();
  });
});
