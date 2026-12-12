import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "@/stores/toast-store";
import { WinUIButton } from "@/components/winui/WinUIButton";
import { WinUIToggle } from "@/components/winui/WinUIToggle";
import { Badge, Card, EmptyState, SectionTitle, StatCard } from "@/components/ui";
import {
  ArrowClockwise20Regular,
  ArrowUndo20Regular,
  Clock20Regular,
  Delete20Regular,
  Flash20Regular,
  Gauge20Regular,
  Warning20Filled,
  Wrench20Regular,
} from "@fluentui/react-icons";

interface BootTimingRecord {
  timestamp: string;
  totalMs: number;
  mainPathMs: number;
  postBootMs: number;
  degraded: boolean;
}

interface SlowBootCulprit {
  kind: string;
  name: string;
  path: string;
  count: number;
  avgDegradationMs: number;
  avgTotalMs: number;
  maxDegradationMs: number;
}

interface BrokenStartupEntry {
  id: string;
  name: string;
  location: string;
  command: string;
  missingTarget: string;
}

interface StoreStartupTask {
  id: string;
  displayName: string;
  packageName: string;
  taskId: string;
  registryPath: string;
  enabled: boolean;
  policyLocked: boolean;
}

interface ThirdPartySchedTask {
  path: string;
  enabled: boolean;
  logon: boolean;
  boot: boolean;
  command: string;
  author: string;
  simple: boolean;
}

interface DelayableService {
  name: string;
  displayName: string;
  path: string;
  state: string;
  isDelayed: boolean;
}

interface BootChangeRecord {
  id: string;
  kind: string;
  label: string;
  target: string;
  taskName: string | null;
  delaySecs: number | null;
  appliedAt: number;
  undoneAt: number | null;
}

interface BootOptimizerOverview {
  isAdmin: boolean;
  eventLogStatus: string;
  recentBoots: BootTimingRecord[];
  slowCulprits: SlowBootCulprit[];
  brokenEntries: BrokenStartupEntry[];
  storeTasks: StoreStartupTask[];
  thirdPartyTasks: ThirdPartySchedTask[];
  delayableServices: DelayableService[];
  changes: BootChangeRecord[];
}

function fmtSec(ms: number): string {
  return `${(ms / 1000).toFixed(1)} s`;
}

export const BootOptimizerView: React.FC<{ refreshToken?: number; onStartupChanged?: () => void }> = ({
  refreshToken = 0,
  onStartupChanged,
}) => {
  const [data, setData] = useState<BootOptimizerOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);

  const load = async () => {
    setLoading(true);
    try {
      setData(await invoke<BootOptimizerOverview>("get_boot_optimizer_overview_cmd"));
    } catch (e) {
      toast.error("Boot scan failed", String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
  }, [refreshToken]);

  const handleDeleteBroken = async (entry: BrokenStartupEntry) => {
    setBusyKey(`broken:${entry.id}`);
    try {
      await invoke("delete_startup_item", { itemId: entry.id });
      toast.success("Broken entry removed", entry.name);
      onStartupChanged?.();
      await load();
    } catch (e) {
      toast.error("Delete failed", String(e));
    } finally {
      setBusyKey(null);
    }
  };

  const handleToggleStore = async (task: StoreStartupTask) => {
    setBusyKey(`store:${task.id}`);
    try {
      await invoke("toggle_store_startup_task_cmd", {
        registryPath: task.registryPath,
        enable: !task.enabled,
      });
      await load();
    } catch (e) {
      toast.error("Store task error", String(e));
    } finally {
      setBusyKey(null);
    }
  };

  const handleToggleSchedTask = async (task: ThirdPartySchedTask) => {
    setBusyKey(`task:${task.path}`);
    try {
      await invoke("toggle_third_party_sched_task_cmd", {
        taskPath: task.path,
        enable: !task.enabled,
      });
      await load();
    } catch (e) {
      toast.error("Task Scheduler error", String(e));
    } finally {
      setBusyKey(null);
    }
  };

  const handleToggleServiceDelay = async (svc: DelayableService) => {
    setBusyKey(`svc:${svc.name}`);
    try {
      await invoke("set_service_delayed_mode_cmd", {
        serviceName: svc.name,
        delayed: !svc.isDelayed,
      });
      toast.success(
        "Startup mode updated",
        `${svc.displayName}: ${!svc.isDelayed ? "Delayed Start" : "Automatic"}`
      );
      await load();
    } catch (e) {
      toast.error("Service error", String(e));
    } finally {
      setBusyKey(null);
    }
  };

  const handleUndo = async (changeId: string) => {
    setBusyKey(`undo:${changeId}`);
    try {
      const msg = await invoke<string>("undo_boot_change_cmd", { changeId });
      toast.success("Change restored", msg);
      onStartupChanged?.();
      await load();
    } catch (e) {
      toast.error("Undo failed", String(e));
    } finally {
      setBusyKey(null);
    }
  };

  const latestBoot = data?.recentBoots[0];

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <p className="text-xs text-[var(--text-secondary)]">
          Analyzes Windows Diagnostics-Performance boot logs, broken startup entries, Store startup tasks, third-party logon tasks, and service delayed start.
        </p>
        <WinUIButton
          variant="standard"
          size="sm"
          onClick={load}
          disabled={loading}
          icon={<ArrowClockwise20Regular className={`w-4 h-4 ${loading ? "animate-spin" : ""}`} />}
        >
          Refresh
        </WinUIButton>
      </div>

      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <StatCard
          label="Last Boot Time"
          value={latestBoot ? fmtSec(latestBoot.totalMs) : "—"}
          hint={
            latestBoot
              ? `Main: ${fmtSec(latestBoot.mainPathMs)} · Post: ${fmtSec(latestBoot.postBootMs)}`
              : data?.eventLogStatus || ""
          }
          icon={<Gauge20Regular />}
          tone={latestBoot?.degraded ? "warning" : "neutral"}
        />
        <StatCard
          label="Slow-boot culprits"
          value={data?.slowCulprits.length ?? 0}
          hint="Diagnostics-Performance 101-109"
          icon={<Clock20Regular />}
        />
        <StatCard
          label="Broken entries"
          value={data?.brokenEntries.length ?? 0}
          hint="Pointing to missing executables"
          icon={<Warning20Filled />}
          tone={(data?.brokenEntries.length ?? 0) > 0 ? "warning" : "success"}
        />
        <StatCard
          label="3rd-party auto services"
          value={data?.delayableServices.length ?? 0}
          hint="Eligible for Delayed Start"
          icon={<Wrench20Regular />}
        />
      </div>

      <SectionTitle>Slow-Boot Culprits (Windows Event Log)</SectionTitle>
      {data && data.slowCulprits.length > 0 ? (
        <Card padded={false} className="overflow-hidden">
          <div className="divide-y divide-[var(--border-divider)]">
            {data.slowCulprits.map((c) => (
              <div
                key={`${c.kind}:${c.name}`}
                className="px-4 py-2.5 flex items-center justify-between gap-3"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-sm font-semibold text-[var(--text-primary)]">{c.name}</span>
                    <Badge>{c.kind}</Badge>
                    <Badge tone="warning">
                      +{fmtSec(c.avgDegradationMs)} ({c.count}×)
                    </Badge>
                  </div>
                  {c.path && (
                    <div className="font-code text-xs text-[var(--text-muted)] truncate">{c.path}</div>
                  )}
                </div>
                <span className="font-mono text-xs text-[var(--text-secondary)] shrink-0">
                  total {fmtSec(c.avgTotalMs)}
                </span>
              </div>
            ))}
          </div>
        </Card>
      ) : (
        <Card className="text-xs text-[var(--text-secondary)]">
          {data?.eventLogStatus && data.eventLogStatus !== "ok"
            ? data.eventLogStatus
            : "No slow-boot degradation events recorded."}
        </Card>
      )}

      {data && data.brokenEntries.length > 0 && (
        <>
          <SectionTitle>Broken Startup Entries</SectionTitle>
          <Card padded={false} className="overflow-hidden">
            <div className="divide-y divide-[var(--border-divider)]">
              {data.brokenEntries.map((b) => (
                <div
                  key={b.id}
                  className="px-4 py-2.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-sm font-semibold text-[var(--text-primary)]">{b.name}</span>
                      <Badge tone="danger">Missing target</Badge>
                      <Badge className="font-mono">{b.location}</Badge>
                    </div>
                    <div className="font-code text-xs text-[var(--text-muted)] truncate">
                      {b.missingTarget}
                    </div>
                  </div>
                  <WinUIButton
                    variant="danger"
                    size="sm"
                    disabled={busyKey !== null}
                    onClick={() => handleDeleteBroken(b)}
                    icon={<Delete20Regular className="w-3.5 h-3.5" />}
                  >
                    Remove
                  </WinUIButton>
                </div>
              ))}
            </div>
          </Card>
        </>
      )}

      {data && data.storeTasks.length > 0 && (
        <>
          <SectionTitle>Microsoft Store Startup Tasks</SectionTitle>
          <Card padded={false} className="overflow-hidden">
            <div className="divide-y divide-[var(--border-divider)]">
              {data.storeTasks.map((st) => (
                <div
                  key={st.id}
                  className="px-4 py-2.5 flex items-center justify-between gap-3"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-sm font-semibold text-[var(--text-primary)]">{st.displayName}</span>
                      {st.policyLocked && <Badge tone="accent">Policy</Badge>}
                    </div>
                    <div className="font-code text-xs text-[var(--text-muted)] truncate">{st.packageName}</div>
                  </div>
                  <span className="w-[92px] flex shrink-0">
                    <WinUIToggle
                      checked={st.enabled}
                      disabled={st.policyLocked || busyKey !== null}
                      onChange={() => handleToggleStore(st)}
                      labelOn="On"
                      labelOff="Off"
                    />
                  </span>
                </div>
              ))}
            </div>
          </Card>
        </>
      )}

      <SectionTitle>Third-Party Logon/Boot Scheduled Tasks</SectionTitle>
      {data && data.thirdPartyTasks.length > 0 ? (
        <Card padded={false} className="overflow-hidden">
          <div className="divide-y divide-[var(--border-divider)]">
            {data.thirdPartyTasks.map((t) => (
              <div
                key={t.path}
                className="px-4 py-2.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-sm font-semibold text-[var(--text-primary)]">{t.path}</span>
                    {t.boot && <Badge tone="warning">At boot</Badge>}
                    {t.logon && <Badge>At logon</Badge>}
                  </div>
                  <div className="font-code text-xs text-[var(--text-muted)] truncate">{t.command}</div>
                </div>
                <span className="w-[92px] flex shrink-0">
                  <WinUIToggle
                    checked={t.enabled}
                    disabled={!t.simple || busyKey !== null}
                    onChange={() => handleToggleSchedTask(t)}
                    labelOn="On"
                    labelOff="Off"
                  />
                </span>
              </div>
            ))}
          </div>
        </Card>
      ) : (
        <EmptyState
          icon={<Flash20Regular />}
          title="No third-party logon tasks"
        />
      )}

      <SectionTitle>Third-Party Automatic Services → Delayed Start</SectionTitle>
      {data && data.delayableServices.length > 0 ? (
        <Card padded={false} className="overflow-hidden">
          <div className="divide-y divide-[var(--border-divider)]">
            {data.delayableServices.slice(0, 40).map((svc) => (
              <div
                key={svc.name}
                className="px-4 py-2.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-sm font-semibold text-[var(--text-primary)]">{svc.displayName}</span>
                    <span className="font-mono text-xs text-[var(--text-muted)]">{svc.name}</span>
                    <Badge tone={svc.isDelayed ? "success" : "neutral"}>
                      {svc.isDelayed ? "Delayed Start" : "Automatic"}
                    </Badge>
                  </div>
                  <div className="font-code text-xs text-[var(--text-muted)] truncate">{svc.path}</div>
                </div>
                <WinUIButton
                  variant={svc.isDelayed ? "standard" : "primary"}
                  size="sm"
                  disabled={busyKey !== null}
                  onClick={() => handleToggleServiceDelay(svc)}
                >
                  {svc.isDelayed ? "Set Automatic" : "Delay Start"}
                </WinUIButton>
              </div>
            ))}
          </div>
        </Card>
      ) : (
        <Card className="text-xs text-[var(--text-secondary)]">
          No eligible third-party automatic services.
        </Card>
      )}

      {data && data.changes.length > 0 && (
        <>
          <SectionTitle>Boot Optimization Journal (Undo)</SectionTitle>
          <Card padded={false} className="overflow-hidden">
            <div className="divide-y divide-[var(--border-divider)]">
              {data.changes.slice(0, 20).map((c) => (
                <div
                  key={c.id}
                  className="px-4 py-2.5 flex items-center justify-between gap-2"
                >
                  <div className="min-w-0">
                    <span className="text-xs font-semibold text-[var(--text-primary)]">{c.label}</span>
                    <span className="ml-2 text-xs text-[var(--text-muted)]">({c.kind})</span>
                  </div>
                  {c.undoneAt ? (
                    <Badge>Restored</Badge>
                  ) : (
                    <WinUIButton
                      variant="standard"
                      size="sm"
                      disabled={busyKey !== null}
                      onClick={() => handleUndo(c.id)}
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

export default BootOptimizerView;
