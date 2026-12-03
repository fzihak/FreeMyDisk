import React, { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ArrowClockwise20Regular, CheckmarkCircle20Regular, Circle20Regular } from "@fluentui/react-icons";
import { useI18nStore } from "@/i18n";
import { WinUIButton } from "@/components/winui/WinUIButton";
import { ProgressBar } from "@/components/ui";

/** Steps of Uninstall & Hunt, in order, as the backend reports them. */
export const UNINSTALL_STAGES = [
  "closing_app",
  "starting_uninstaller",
  "uninstaller_running",
  "confirming_removal",
  "scanning_leftovers",
] as const;
export type UninstallStage = (typeof UNINSTALL_STAGES)[number];

interface ProgressEvent {
  appId: string;
  stage: UninstallStage;
  /** Size of the install folder before the uninstaller started, when known. */
  totalBytes?: number | null;
  /** How much of it is gone. */
  removedBytes?: number | null;
  /** Nothing was removed for a while. */
  stalled?: boolean;
}

const formatBytes = (bytes: number): string => {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 10 ? 0 : 1)} ${units[i]}`;
};

const formatElapsed = (seconds: number) => {
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
};

interface Props {
  appId: string;
  appName: string;
  /** Whether the app was running, so "closing the app" is one of the steps. */
  wasRunning: boolean;
  onStop: () => void;
}

/**
 * Shows which step Uninstall & Hunt is on, how long it has taken, and a
 * Stop waiting button, so a long wait for an uninstaller is never a bare spinner.
 */
export const UninstallProgress: React.FC<Props> = ({ appId, appName, wasRunning, onStop }) => {
  const { t } = useI18nStore();
  const [stage, setStage] = useState<UninstallStage>(wasRunning ? "closing_app" : "starting_uninstaller");
  const [elapsed, setElapsed] = useState(0);
  const [removal, setRemoval] = useState<ProgressEvent | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    listen<ProgressEvent>("uninstall-progress", (e) => {
      if (e.payload.appId !== appId) return;
      setStage(e.payload.stage);
      if (e.payload.stage === "confirming_removal") setRemoval(e.payload);
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    const started = Date.now();
    const timer = window.setInterval(() => setElapsed(Math.floor((Date.now() - started) / 1000)), 1000);
    return () => {
      cancelled = true;
      unlisten?.();
      window.clearInterval(timer);
    };
  }, [appId]);

  const a = t.applications;
  const label: Record<UninstallStage, string> = {
    closing_app: a.stageClosingApp,
    starting_uninstaller: a.stageStartingUninstaller,
    uninstaller_running: a.stageUninstallerRunning,
    confirming_removal: a.stageConfirmingRemoval,
    scanning_leftovers: a.stageScanningLeftovers,
  };
  const hint: Partial<Record<UninstallStage, string>> = {
    starting_uninstaller: a.stageStartingUninstallerHint,
    uninstaller_running: a.stageUninstallerRunningHint,
    confirming_removal: a.stageConfirmingRemovalHint,
  };

  const steps = UNINSTALL_STAGES.filter((s) => wasRunning || s !== "closing_app");
  const current = steps.indexOf(stage);

  return (
    <div
      role="status"
      aria-live="polite"
      className="mx-4 mb-3 px-3 py-3 rounded-md border border-[var(--border-card)] bg-[var(--fill-subtle)] space-y-2"
    >
      <div className="flex items-center gap-2">
        <span className="flex-1 text-sm font-medium text-[var(--text-primary)] truncate">
          {a.uninstallingTitle.replace("{name}", appName)}
        </span>
        <span className="text-xs font-ibm-mono tabular-nums text-[var(--text-muted)]">{formatElapsed(elapsed)}</span>
        <WinUIButton variant="standard" size="sm" onClick={onStop}>
          {a.stopWaiting}
        </WinUIButton>
      </div>
      <ol className="space-y-1">
        {steps.map((s, i) => {
          const done = i < current;
          const active = i === current;
          return (
            <li key={s} className="flex items-start gap-2 text-xs">
              <span className="mt-0.5 shrink-0">
                {done ? (
                  <CheckmarkCircle20Regular className="w-4 h-4 text-[var(--success)]" />
                ) : active ? (
                  <ArrowClockwise20Regular className="w-4 h-4 animate-spin text-[var(--accent-text)]" />
                ) : (
                  <Circle20Regular className="w-4 h-4 text-[var(--text-muted)]" />
                )}
              </span>
              <span className="min-w-0">
                <span
                  className={
                    active
                      ? "text-[var(--text-primary)] font-medium"
                      : done
                        ? "text-[var(--text-secondary)]"
                        : "text-[var(--text-muted)]"
                  }
                >
                  {label[s].replace("{name}", appName)}
                </span>
                {active && hint[s] && (
                  <span className="block text-[var(--text-secondary)] leading-relaxed">
                    {hint[s]!.replace("{name}", appName)}
                  </span>
                )}
                {active && s === "confirming_removal" && <RemovalStatus removal={removal} />}
              </span>
            </li>
          );
        })}
      </ol>
    </div>
  );
};

/** How much of the install folder is gone, or why that cannot be shown. */
const RemovalStatus: React.FC<{ removal: ProgressEvent | null }> = ({ removal }) => {
  const { t } = useI18nStore();
  const a = t.applications;
  const total = removal?.totalBytes ?? 0;
  const removed = Math.min(removal?.removedBytes ?? 0, total);
  if (!removal || total <= 0) {
    return <span className="block mt-1 text-[var(--text-muted)]">{a.removalNoProgress}</span>;
  }
  const percent = Math.round((removed / total) * 100);
  return (
    <span className="block mt-1.5 space-y-1">
      <ProgressBar value={percent} />
      <span className="block font-ibm-mono tabular-nums text-[var(--text-secondary)]">
        {a.removalProgress
          .replace("{percent}", String(percent))
          .replace("{removed}", formatBytes(removed))
          .replace("{total}", formatBytes(total))}
      </span>
      {removal.stalled && (
        <span className="block text-[var(--brand-amber)] leading-relaxed">{a.removalStalled}</span>
      )}
    </span>
  );
};
