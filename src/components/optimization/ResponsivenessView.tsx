import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "@/stores/toast-store";
import { WinUIButton } from "@/components/winui/WinUIButton";
import { Badge, Card, ProgressBar, SectionTitle, StatCard } from "@/components/ui";
import {
  ArrowClockwise20Regular,
  ArrowUndo20Regular,
  CheckmarkCircle20Filled,
  Flash20Regular,
  Gauge20Regular,
  Layer20Regular,
  Sparkle20Regular,
} from "@fluentui/react-icons";

interface TopMemoryApp {
  name: string;
  processCount: number;
  memoryBytes: number;
  protected: boolean;
}

interface MemoryPressureSnapshot {
  timestamp: number;
  totalBytes: number;
  availableBytes: number;
  availPct: number;
  commitUsedBytes: number;
  commitLimitBytes: number;
  commitPct: number;
  pagesInPerSec: number;
  pagefileUsedBytes: number | null;
  level: "low" | "moderate" | "high";
  topApps: TopMemoryApp[];
}

interface RamReleaseResult {
  trimmedProcesses: number;
  excludedProcesses: number;
  availableBeforeBytes: number;
  availableAfterBytes: number;
  reclaimedBytes: number;
  foregroundExcluded: string | null;
}

interface ResponsivenessItem {
  id: string;
  title: string;
  evidence: string;
  impact: number;
  note: string;
  state: "applied" | "available" | "na";
  detail: string;
  code: string;
}

interface TuneJournalEntry {
  id: string;
  tweak: string;
  title: string;
  summary: string;
  appliedAt: number;
  undoneAt: number | null;
  undoNote: string | null;
}

interface ResponsivenessOverview {
  items: ResponsivenessItem[];
  goodChips: string[];
  journal: TuneJournalEntry[];
}

interface TuneActionResult {
  id: string;
  ok: boolean;
  message: string;
  entryId: string | null;
}

function fmtGb(bytes: number): string {
  if (!bytes) return "0 GB";
  const gb = bytes / (1024 * 1024 * 1024);
  if (gb >= 1) return `${gb.toFixed(1)} GB`;
  return `${Math.round(bytes / (1024 * 1024))} MB`;
}

export const ResponsivenessView: React.FC<{ refreshToken?: number }> = ({ refreshToken = 0 }) => {
  const [pressure, setPressure] = useState<MemoryPressureSnapshot | null>(null);
  const [overview, setOverview] = useState<ResponsivenessOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [trimmingRam, setTrimmingRam] = useState(false);
  const [reclaimingWsl, setReclaimingWsl] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);

  const loadAll = async () => {
    setLoading(true);
    try {
      const [p, o] = await Promise.all([
        invoke<MemoryPressureSnapshot>("read_memory_pressure_cmd"),
        invoke<ResponsivenessOverview>("get_responsiveness_overview_cmd"),
      ]);
      setPressure(p);
      setOverview(o);
    } catch (e) {
      toast.error("Diagnostics failed", String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    loadAll();
    const timer = window.setInterval(async () => {
      try {
        setPressure(await invoke<MemoryPressureSnapshot>("read_memory_pressure_cmd"));
      } catch {
        /* ignore background poll errors */
      }
    }, 3000);
    return () => window.clearInterval(timer);
  }, [refreshToken]);

  const handleReleaseRam = async () => {
    setTrimmingRam(true);
    try {
      const res = await invoke<RamReleaseResult>("release_ram_working_sets_cmd", {
        skipForeground: true,
      });
      toast.success(
        "RAM working sets trimmed",
        `Reclaimed ${fmtGb(res.reclaimedBytes)} · processes: ${res.trimmedProcesses}${res.foregroundExcluded ? ` (${res.foregroundExcluded} skipped)` : ""}`
      );
      setPressure(await invoke<MemoryPressureSnapshot>("read_memory_pressure_cmd"));
    } catch (e) {
      toast.error("RAM trim failed", String(e));
    } finally {
      setTrimmingRam(false);
    }
  };

  const handleReclaimWsl = async () => {
    setReclaimingWsl(true);
    try {
      const msg = await invoke<string>("reclaim_wsl_page_cache_cmd");
      toast.success("WSL2 cache dropped", msg);
      setPressure(await invoke<MemoryPressureSnapshot>("read_memory_pressure_cmd"));
    } catch (e) {
      toast.error("WSL2 unavailable", String(e));
    } finally {
      setReclaimingWsl(false);
    }
  };

  const handleApplyTweak = async (id: string) => {
    setBusyId(id);
    try {
      const res = await invoke<TuneActionResult>("apply_responsiveness_tweak_cmd", { id });
      if (res.ok) {
        toast.success("Tweak applied", res.message);
      } else {
        toast.error("Apply failed", res.message);
      }
      await loadAll();
    } catch (e) {
      toast.error("Error", String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleUndo = async (entryId: string) => {
    setBusyId(entryId);
    try {
      const res = await invoke<TuneActionResult>("undo_responsiveness_entry_cmd", { entryId });
      toast.success("Change undone", res.message);
      await loadAll();
    } catch (e) {
      toast.error("Undo failed", String(e));
    } finally {
      setBusyId(null);
    }
  };

  const pressureLabel = (lvl?: "low" | "moderate" | "high") => {
    if (lvl === "high") return "High";
    if (lvl === "moderate") return "Moderate";
    return "Low";
  };

  const pressureTone = (lvl?: "low" | "moderate" | "high") =>
    lvl === "high" ? "danger" : lvl === "moderate" ? "warning" : "success";

  return (
    <div className="space-y-4">
      <SectionTitle
        action={
          <div className="flex items-center gap-2 flex-wrap">
            <WinUIButton
              variant="primary"
              size="sm"
              onClick={handleReleaseRam}
              disabled={trimmingRam}
              icon={<Sparkle20Regular className={`w-4 h-4 ${trimmingRam ? "animate-spin" : ""}`} />}
            >
              Safe RAM Release
            </WinUIButton>
            <WinUIButton
              variant="standard"
              size="sm"
              onClick={handleReclaimWsl}
              disabled={reclaimingWsl}
              icon={<Flash20Regular className="w-4 h-4" />}
            >
              Drop WSL2 Cache
            </WinUIButton>
            <WinUIButton
              variant="subtle"
              size="sm"
              onClick={loadAll}
              disabled={loading}
              icon={<ArrowClockwise20Regular className={`w-4 h-4 ${loading ? "animate-spin" : ""}`} />}
            >
              Refresh
            </WinUIButton>
          </div>
        }
      >
        Memory Pressure & Safe RAM Trim
      </SectionTitle>

      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <StatCard
          label="Memory Pressure"
          value={pressureLabel(pressure?.level)}
          hint="Commit + available RAM + hard page faults"
          icon={<Gauge20Regular />}
          tone={pressureTone(pressure?.level)}
        />
        <StatCard
          label="Available RAM"
          value={
            pressure
              ? `${fmtGb(pressure.availableBytes)} / ${fmtGb(pressure.totalBytes)}`
              : "—"
          }
          hint={pressure ? `${pressure.availPct.toFixed(0)}% free` : ""}
          icon={<Layer20Regular />}
        />
        <StatCard
          label="Committed Memory"
          value={pressure ? `${pressure.commitPct.toFixed(0)}%` : "—"}
          hint={
            pressure
              ? `${fmtGb(pressure.commitUsedBytes)} / ${fmtGb(pressure.commitLimitBytes)}`
              : ""
          }
          icon={<Flash20Regular />}
          tone={
            (pressure?.commitPct ?? 0) >= 90
              ? "danger"
              : (pressure?.commitPct ?? 0) >= 75
              ? "warning"
              : "neutral"
          }
        />
        <StatCard
          label="Pages Input / sec"
          value={pressure ? `${pressure.pagesInPerSec.toFixed(0)} /s` : "—"}
          hint={
            pressure?.pagefileUsedBytes
              ? `Pagefile: ${fmtGb(pressure.pagefileUsedBytes)}`
              : "Hard page faults (PDH)"
          }
          icon={<Sparkle20Regular />}
        />
      </div>

      {pressure && pressure.topApps.length > 0 && (
        <Card className="space-y-2.5">
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <span className="text-xs font-semibold text-[var(--text-primary)]">
              Top RAM consumers right now
            </span>
            <span className="text-xs text-[var(--text-muted)]">
              Safe RAM release trims only same-user processes and skips the foreground window
            </span>
          </div>
          <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3">
            {pressure.topApps.map((app) => {
              const pct = pressure.totalBytes > 0 ? (app.memoryBytes / pressure.totalBytes) * 100 : 0;
              return (
                <div
                  key={app.name}
                  className="rounded-md border border-[var(--border-card)] bg-[var(--fill-subtle)] px-3 py-2 space-y-1"
                >
                  <div className="flex items-center justify-between gap-2 text-xs">
                    <span className="font-semibold text-[var(--text-primary)] truncate">
                      {app.name}
                      {app.processCount > 1 ? ` ×${app.processCount}` : ""}
                    </span>
                    <span className="font-mono text-[var(--text-secondary)] shrink-0">
                      {fmtGb(app.memoryBytes)}
                    </span>
                  </div>
                  <ProgressBar value={Math.min(100, pct * 2.5)} />
                </div>
              );
            })}
          </div>
        </Card>
      )}

      {overview && overview.goodChips.length > 0 && (
        <div className="flex items-center gap-2 flex-wrap">
          {overview.goodChips.map((chip) => (
            <Badge key={chip} tone="success">
              <CheckmarkCircle20Filled className="w-3.5 h-3.5" />
              {chip}
            </Badge>
          ))}
        </div>
      )}

      <SectionTitle>Reversible Developer Responsiveness Tweaks (with Undo)</SectionTitle>

      <Card padded={false} className="overflow-hidden">
        <div className="divide-y divide-[var(--border-divider)]">
          {(overview?.items ?? []).map((item) => (
            <div
              key={item.id}
              className="px-4 py-3 flex flex-col lg:flex-row lg:items-center justify-between gap-3 hover:bg-[var(--fill-subtle)]"
            >
              <div className="min-w-0 flex-1 space-y-1">
                <div className="flex items-center gap-2 flex-wrap">
                  <span className="text-sm font-semibold text-[var(--text-primary)]">{item.title}</span>
                  {item.state === "applied" ? (
                    <Badge tone="success">Applied</Badge>
                  ) : item.state === "available" ? (
                    <Badge tone="accent">Available</Badge>
                  ) : (
                    <Badge>N/A</Badge>
                  )}
                  <Badge>{item.note}</Badge>
                </div>
                <p className="text-xs text-[var(--text-secondary)]">{item.evidence}</p>
                <p className="text-xs text-[var(--text-muted)]">{item.detail}</p>
                <pre className="mt-1 rounded bg-[var(--bg-input)] border border-[var(--border-card)] px-2.5 py-1.5 font-mono text-[11px] text-[var(--text-secondary)] overflow-x-auto select-text">
                  {item.code}
                </pre>
              </div>
              <div className="shrink-0">
                <WinUIButton
                  variant={item.state === "available" ? "primary" : "standard"}
                  size="sm"
                  disabled={item.state !== "available" || busyId !== null}
                  onClick={() => handleApplyTweak(item.id)}
                >
                  {item.state === "applied" ? "Applied" : "Apply"}
                </WinUIButton>
              </div>
            </div>
          ))}
        </div>
      </Card>

      {overview && overview.journal.length > 0 && (
        <>
          <SectionTitle>Change Journal (1-Click Undo)</SectionTitle>
          <Card padded={false} className="overflow-hidden">
            <div className="divide-y divide-[var(--border-divider)]">
              {overview.journal.slice(0, 15).map((entry) => (
                <div
                  key={entry.id}
                  className="px-4 py-2.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2"
                >
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-xs font-semibold text-[var(--text-primary)]">{entry.title}</span>
                      {entry.undoneAt ? (
                        <Badge>Undone</Badge>
                      ) : (
                        <Badge tone="success">Active</Badge>
                      )}
                    </div>
                    <p className="text-xs text-[var(--text-secondary)]">
                      {entry.undoNote || entry.summary}
                    </p>
                  </div>
                  {!entry.undoneAt && (
                    <WinUIButton
                      variant="standard"
                      size="sm"
                      disabled={busyId !== null}
                      onClick={() => handleUndo(entry.id)}
                      icon={<ArrowUndo20Regular className="w-3.5 h-3.5" />}
                    >
                      Undo
                    </WinUIButton>
                  )}
                </div>
              ))}
            </div>
          </Card>
        </>
      )}
    </div>
  );
};

export default ResponsivenessView;
