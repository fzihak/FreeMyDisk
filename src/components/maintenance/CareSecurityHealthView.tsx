import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "@/stores/toast-store";
import { WinUIButton } from "@/components/winui/WinUIButton";
import { Badge, Card, EmptyState, ProgressBar, SectionTitle, StatCard } from "@/components/ui";
import {
  ArrowClockwise20Regular,
  ArrowUndo20Regular,
  CheckmarkCircle20Filled,
  Delete20Regular,
  HardDrive20Regular,
  ShieldCheckmark20Regular,
  Warning20Filled,
} from "@fluentui/react-icons";

interface OrphanRegistryItem {
  id: string;
  kind: "uninstall" | "app_path" | "shared_dll";
  title: string;
  hive: string;
  subkey: string;
  valueName: string | null;
  missingTarget: string;
  needsAdmin: boolean;
}

interface RegistryCleanResult {
  cleaned: number;
  skipped: number;
  backupDir: string;
  errors: string[];
}

interface SecurityCheckStatus {
  id: string;
  title: string;
  detail: string;
  group: string;
  location: string;
  status: "compliant" | "non_compliant" | "unknown";
  risk: "safe" | "review" | "info";
  fixable: boolean;
  needsAdmin: boolean;
}

interface CareUndoEntry {
  id: string;
  category: string;
  label: string;
  appliedAt: number;
  undoneAt: number | null;
}

interface PhysicalDriveHealth {
  deviceId: string;
  model: string;
  mediaType: string;
  busType: string;
  healthStatus: string;
  sizeBytes: number;
  temperatureC: number | null;
  wearPct: number | null;
  powerOnHours: number | null;
  readErrors: number | null;
  writeErrors: number | null;
}

interface VolumeDirtyStatus {
  drive: string;
  dirty: boolean | null;
}

interface DriveHealthReport {
  disks: PhysicalDriveHealth[];
  volumes: VolumeDirtyStatus[];
  note: string;
}

function fmtSizeTb(bytes: number): string {
  const tb = bytes / 1024 ** 4;
  if (tb >= 1) return `${tb.toFixed(2)} TB`;
  const gb = bytes / 1024 ** 3;
  return `${gb.toFixed(0)} GB`;
}

export const RegistryAndSecurityView: React.FC = () => {
  const [regItems, setRegItems] = useState<OrphanRegistryItem[]>([]);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [checks, setChecks] = useState<SecurityCheckStatus[]>([]);
  const [undoLog, setUndoLog] = useState<CareUndoEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [showCompliant, setShowCompliant] = useState(false);

  const scanAll = async () => {
    setLoading(true);
    try {
      const [reg, sec, undo] = await Promise.all([
        invoke<OrphanRegistryItem[]>("scan_orphan_registry_entries_cmd"),
        invoke<SecurityCheckStatus[]>("scan_security_checks_cmd"),
        invoke<CareUndoEntry[]>("load_care_undo_cmd"),
      ]);
      setRegItems(reg);
      setSelectedIds(new Set()); // Conservative: NEVER preselect registry deletions.
      setChecks(sec);
      setUndoLog(undo);
    } catch (e) {
      toast.error("Scan failed", String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    scanAll();
  }, []);

  const toggleSelect = (id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const handleCleanRegistry = async () => {
    const ids = Array.from(selectedIds);
    if (ids.length === 0) return;
    setBusy("clean-reg");
    try {
      const res = await invoke<RegistryCleanResult>("clean_orphan_registry_entries_cmd", { ids });
      if (res.cleaned > 0) {
        toast.success(
          "Registry cleaned with backup",
          `Removed: ${res.cleaned} · Backup: ${res.backupDir}`
        );
      }
      if (res.errors.length > 0) {
        toast.error("Some entries skipped", res.errors[0]);
      }
      await scanAll();
    } catch (e) {
      toast.error("Registry clean failed", String(e));
    } finally {
      setBusy(null);
    }
  };

  const handleFixSecurity = async (checkId: string) => {
    setBusy(`sec:${checkId}`);
    try {
      const msg = await invoke<string>("fix_security_check_cmd", { checkId });
      toast.success("Hardening applied", msg);
      await scanAll();
    } catch (e) {
      toast.error("Fix failed", String(e));
    } finally {
      setBusy(null);
    }
  };

  const handleUndo = async (entryId: string) => {
    setBusy(`undo:${entryId}`);
    try {
      const msg = await invoke<string>("undo_care_entry_cmd", { entryId });
      toast.success("Restored", msg);
      await scanAll();
    } catch (e) {
      toast.error("Undo failed", String(e));
    } finally {
      setBusy(null);
    }
  };

  const compliantCount = checks.filter((c) => c.status === "compliant").length;
  const nonCompliantCount = checks.filter((c) => c.status === "non_compliant").length;
  const visibleChecks = showCompliant
    ? checks
    : checks.filter((c) => c.status !== "compliant");

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <p className="text-xs text-[var(--text-secondary)]">
          Conservative registry scan (orphaned Uninstall, App Paths, SharedDLLs outside C:\Windows with mandatory reg export) and 31 Windows security checks with Undo.
        </p>
        <WinUIButton
          variant="standard"
          size="sm"
          onClick={scanAll}
          disabled={loading}
          icon={<ArrowClockwise20Regular className={`w-4 h-4 ${loading ? "animate-spin" : ""}`} />}
        >
          Rescan
        </WinUIButton>
      </div>

      <div className="grid gap-3 sm:grid-cols-3">
        <StatCard
          label="Orphan registry entries"
          value={regItems.length}
          hint="Never preselected"
          icon={<Delete20Regular />}
          tone={regItems.length > 0 ? "warning" : "success"}
        />
        <StatCard
          label="Security checks"
          value={`${compliantCount} / ${checks.length}`}
          hint={
            nonCompliantCount > 0
              ? `${nonCompliantCount} recommendations`
              : "All compliant"
          }
          icon={<ShieldCheckmark20Regular />}
          tone={nonCompliantCount > 0 ? "warning" : "success"}
        />
        <StatCard
          label="Undo journal entries"
          value={undoLog.filter((u) => !u.undoneAt).length}
          hint="1-click rollback available"
          icon={<ArrowUndo20Regular />}
        />
      </div>

      {/* Conservative Registry Cleaner */}
      <SectionTitle
        action={
          selectedIds.size > 0 ? (
            <WinUIButton
              variant="primary"
              size="sm"
              disabled={busy !== null}
              onClick={handleCleanRegistry}
              icon={<Delete20Regular className="w-4 h-4" />}
            >
              Clean selected ({selectedIds.size}) with .reg backup
            </WinUIButton>
          ) : undefined
        }
      >
        Orphaned Registry Entries
      </SectionTitle>

      {regItems.length === 0 ? (
        <EmptyState
          icon={<CheckmarkCircle20Filled />}
          title="No orphaned registry entries found"
        />
      ) : (
        <Card padded={false} className="overflow-hidden">
          <div className="divide-y divide-[var(--border-divider)]">
            {regItems.slice(0, 60).map((it) => (
              <label
                key={it.id}
                className="px-4 py-2.5 flex items-start gap-3 hover:bg-[var(--fill-subtle)] cursor-pointer"
              >
                <input
                  type="checkbox"
                  className="mt-1"
                  checked={selectedIds.has(it.id)}
                  onChange={() => toggleSelect(it.id)}
                />
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-sm font-semibold text-[var(--text-primary)]">{it.title}</span>
                    <Badge>{it.kind}</Badge>
                    <Badge className="font-mono">{it.hive}</Badge>
                    {it.needsAdmin && <Badge tone="warning">Admin</Badge>}
                  </div>
                  <div className="font-code text-xs text-[var(--text-muted)] truncate">
                    Missing: {it.missingTarget}
                  </div>
                </div>
              </label>
            ))}
          </div>
        </Card>
      )}

      {/* 31 Windows Security Hardening Checks */}
      <SectionTitle
        action={
          <label className="flex items-center gap-2 text-xs text-[var(--text-secondary)] cursor-pointer">
            <input
              type="checkbox"
              checked={showCompliant}
              onChange={(e) => setShowCompliant(e.target.checked)}
            />
            Show compliant ({compliantCount})
          </label>
        }
      >
        31 Windows Security Hardening Checks
      </SectionTitle>

      <Card padded={false} className="overflow-hidden">
        <div className="divide-y divide-[var(--border-divider)]">
          {visibleChecks.map((c) => (
            <div
              key={c.id}
              className="px-4 py-3 flex flex-col sm:flex-row sm:items-center justify-between gap-2 hover:bg-[var(--fill-subtle)]"
            >
              <div className="min-w-0 flex-1 space-y-0.5">
                <div className="flex items-center gap-2 flex-wrap">
                  <span className="text-sm font-semibold text-[var(--text-primary)]">{c.title}</span>
                  <Badge>{c.group}</Badge>
                  {c.status === "compliant" ? (
                    <Badge tone="success">Compliant</Badge>
                  ) : c.status === "non_compliant" ? (
                    <Badge tone={c.risk === "safe" ? "warning" : "accent"}>
                      {c.risk === "info" ? "Info" : "Recommend"}
                    </Badge>
                  ) : (
                    <Badge>Unknown</Badge>
                  )}
                </div>
                <p className="text-xs text-[var(--text-secondary)]">{c.detail}</p>
                <div className="font-code text-[11px] text-[var(--text-muted)] truncate">{c.location}</div>
              </div>

              {c.status === "non_compliant" && c.fixable && (
                <WinUIButton
                  variant={c.risk === "safe" ? "primary" : "standard"}
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => handleFixSecurity(c.id)}
                >
                  Fix
                </WinUIButton>
              )}
            </div>
          ))}
        </div>
      </Card>

      {/* Care Undo Journal */}
      {undoLog.length > 0 && (
        <>
          <SectionTitle>Registry &amp; Security Undo Journal</SectionTitle>
          <Card padded={false} className="overflow-hidden">
            <div className="divide-y divide-[var(--border-divider)]">
              {undoLog.slice(0, 20).map((u) => (
                <div key={u.id} className="px-4 py-2.5 flex items-center justify-between gap-2">
                  <div className="min-w-0">
                    <span className="text-xs font-semibold text-[var(--text-primary)]">{u.label}</span>
                    <span className="ml-2 text-xs text-[var(--text-muted)]">({u.category})</span>
                  </div>
                  {u.undoneAt ? (
                    <Badge>Undone</Badge>
                  ) : (
                    <WinUIButton
                      variant="standard"
                      size="sm"
                      disabled={busy !== null}
                      onClick={() => handleUndo(u.id)}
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

export const DriveHealthView: React.FC = () => {
  const [report, setReport] = useState<DriveHealthReport | null>(null);
  const [loading, setLoading] = useState(false);

  const load = async () => {
    setLoading(true);
    try {
      setReport(await invoke<DriveHealthReport>("scan_drive_health_cmd"));
    } catch (e) {
      toast.error("SMART scan failed", String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
  }, []);

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <p className="text-xs text-[var(--text-secondary)]">
          {report?.note ||
            "Reads SSD/HDD reliability counters (wear, temperature, read/write errors) and NTFS dirty volume flags."}
        </p>
        <WinUIButton
          variant="standard"
          size="sm"
          onClick={load}
          disabled={loading}
          icon={<ArrowClockwise20Regular className={`w-4 h-4 ${loading ? "animate-spin" : ""}`} />}
        >
          Refresh SMART
        </WinUIButton>
      </div>

      {/* Physical disks */}
      <SectionTitle>Physical Drives (SMART / NVMe)</SectionTitle>
      {report && report.disks.length > 0 ? (
        <div className="grid gap-3 md:grid-cols-2">
          {report.disks.map((d) => {
            const healthy = d.healthStatus.toLowerCase() === "healthy";
            return (
              <Card key={`${d.deviceId}-${d.model}`} className="space-y-2.5">
                <div className="flex items-start justify-between gap-2">
                  <div className="flex items-center gap-2 min-w-0">
                    <HardDrive20Regular className="w-5 h-5 shrink-0 text-[var(--accent)]" />
                    <div className="min-w-0">
                      <div className="text-sm font-semibold text-[var(--text-primary)] truncate">{d.model}</div>
                      <div className="text-xs text-[var(--text-muted)]">
                        {d.mediaType} · {d.busType} · {fmtSizeTb(d.sizeBytes)}
                      </div>
                    </div>
                  </div>
                  <Badge tone={healthy ? "success" : "warning"}>
                    {healthy ? "Healthy" : d.healthStatus}
                  </Badge>
                </div>

                {d.wearPct !== null && (
                  <div className="space-y-1">
                    <div className="flex justify-between text-xs">
                      <span className="text-[var(--text-secondary)]">SSD Wear</span>
                      <span className="font-mono text-[var(--text-primary)]">
                        {d.wearPct}% (remaining {100 - d.wearPct}%)
                      </span>
                    </div>
                    <ProgressBar value={d.wearPct} />
                  </div>
                )}

                <div className="grid grid-cols-2 gap-2 text-xs text-[var(--text-secondary)] pt-1">
                  <div>
                    Temp:{" "}
                    <span className="font-mono text-[var(--text-primary)]">
                      {d.temperatureC !== null ? `${d.temperatureC} °C` : "—"}
                    </span>
                  </div>
                  <div>
                    Power-on:{" "}
                    <span className="font-mono text-[var(--text-primary)]">
                      {d.powerOnHours !== null ? `${d.powerOnHours} h` : "—"}
                    </span>
                  </div>
                  <div>
                    Read errors:{" "}
                    <span className="font-mono text-[var(--text-primary)]">{d.readErrors ?? "—"}</span>
                  </div>
                  <div>
                    Write errors:{" "}
                    <span className="font-mono text-[var(--text-primary)]">{d.writeErrors ?? "—"}</span>
                  </div>
                </div>
              </Card>
            );
          })}
        </div>
      ) : (
        <EmptyState
          icon={<HardDrive20Regular />}
          title="No physical disk data"
        />
      )}

      {/* Dirty volume status */}
      {report && report.volumes.length > 0 && (
        <>
          <SectionTitle>NTFS Volume Integrity (FSCTL_IS_VOLUME_DIRTY)</SectionTitle>
          <div className="flex items-center gap-2 flex-wrap">
            {report.volumes.map((v) => (
              <Badge
                key={v.drive}
                tone={v.dirty === true ? "danger" : v.dirty === false ? "success" : "neutral"}
              >
                {v.dirty === true ? (
                  <Warning20Filled className="w-3.5 h-3.5" />
                ) : (
                  <CheckmarkCircle20Filled className="w-3.5 h-3.5" />
                )}
                {v.drive}{" "}
                {v.dirty === true
                  ? "Dirty (needs chkdsk)"
                  : v.dirty === false
                  ? "Clean"
                  : "Admin required"}
              </Badge>
            ))}
          </div>
        </>
      )}
    </div>
  );
};
