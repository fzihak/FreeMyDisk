import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import { UninstallProgress } from "@/components/applications/UninstallProgress";

type Handler = (e: { payload: { appId: string; stage: string } }) => void;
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

  it("calls onStop from Stop waiting", () => {
    const onStop = vi.fn();
    render(<UninstallProgress appId="a" appName="App" wasRunning onStop={onStop} />);
    expect(screen.getByText("Closing the app")).toBeInTheDocument();
    fireEvent.click(screen.getByText("Stop waiting"));
    expect(onStop).toHaveBeenCalled();
  });
});
