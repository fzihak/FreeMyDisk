import React, { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "@/stores/toast-store";
import { Card, Badge, StatCard, FilterTabs } from "@/components/ui";
import { WinUIButton } from "@/components/winui/WinUIButton";
import { WinUIToggle } from "@/components/winui/WinUIToggle";
import {
  ArrowUndo20Regular,
  Shield16Regular,
  ShieldCheckmark20Regular,
  Wrench20Regular,
} from "@fluentui/react-icons";

type TweakCategory = "explorer" | "taskbar" | "privacy" | "gaming" | "storage";

interface SystemTweakItem {
  id: string;
  category: TweakCategory;
  title: string;
  description: string;
  applied: boolean;
  applicable: boolean;
  requires_admin: boolean;
  requires_explorer_restart: boolean;
  current_value: string;
  optimized_value: string;
  has_backup: boolean;
}

interface SystemTweaksOverview {
  windows_build: number;
  is_elevated: boolean;
  total_count: number;
  applied_count: number;
  backup_count: number;
  items: SystemTweakItem[];
}

interface SystemTweakActionResult {
  id: string;
  success: boolean;
  applied: boolean;
  message: string;
  requires_explorer_restart: boolean;
}

export const SystemTweaksView: React.FC<{ refreshToken?: number }> = ({ refreshToken = 0 }) => {
  const [overview, setOverview] = useState<SystemTweaksOverview | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [undoBusy, setUndoBusy] = useState(false);
  const [category, setCategory] = useState<"all" | TweakCategory>("all");
  const [search, setSearch] = useState("");

  const loadAll = useCallback(async () => {
    try {
      const tw = await invoke<SystemTweaksOverview>("get_system_tweaks_overview_cmd");
      setOverview(tw);
    } catch (e) {
      toast.error("Failed to load tweaks", String(e));
    }
  }, []);

  useEffect(() => {
    void loadAll();
  }, [loadAll, refreshToken]);

  const handleToggleTweak = async (item: SystemTweakItem) => {
    setBusyId(item.id);
    try {
      const res = await invoke<SystemTweakActionResult>("set_system_tweak_cmd", {
        id: item.id,
        enable: !item.applied,
      });
      if (res.success) {
        toast.success(
          item.title,
          res.requires_explorer_restart
            ? `${res.message}. Restart Explorer to apply.`
            : res.message
        );
      } else {
        toast.warning(item.title, res.message);
      }
      await loadAll();
    } catch (e) {
      toast.error(item.title, String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleUndoAll = async () => {
    setUndoBusy(true);
    try {
      const count = await invoke<number>("undo_all_system_tweaks_cmd");
      toast.success("Tweaks Restored", `Restored ${count} settings`);
      await loadAll();
    } catch (e) {
      toast.warning("Partial Undo", String(e));
      await loadAll();
    } finally {
      setUndoBusy(false);
    }
  };

  const filteredItems = useMemo(() => {
    if (!overview) return [];
    const q = search.trim().toLowerCase();
    return overview.items.filter((item) => {
      if (!item.applicable) return false;
      if (category !== "all" && item.category !== category) return false;
      if (q && !item.title.toLowerCase().includes(q) && !item.description.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [overview, category, search]);

  const catLabel = (c: TweakCategory): string => {
    switch (c) {
      case "explorer":
        return "Explorer";
      case "taskbar":
        return "Taskbar & Start";
      case "privacy":
        return "Privacy & AI";
      case "gaming":
        return "Gaming & UI";
      case "storage":
        return "FS & Dev";
    }
  };

  return (
    <div className="space-y-4">
      {overview && (
        <div className="grid gap-3 sm:grid-cols-3">
          <StatCard
            label="Safe Settings"
            value={overview.total_count}
            hint={`Windows Build ${overview.windows_build || "?"}`}
            icon={<Wrench20Regular />}
          />
          <StatCard
            label="Currently Applied"
            value={`${overview.applied_count} / ${overview.total_count}`}
            tone="accent"
            icon={<ShieldCheckmark20Regular />}
          />
          <Card className="flex items-center justify-between gap-3">
            <div>
              <div className="text-xs text-[var(--text-secondary)]">Recovery Backup (JSON)</div>
              <div className="text-base font-semibold font-ibm-mono text-[var(--text-primary)]">
                {overview.backup_count} saved
              </div>
            </div>
            <WinUIButton
              variant="standard"
              size="sm"
              onClick={handleUndoAll}
              disabled={undoBusy || overview.backup_count === 0}
              icon={<ArrowUndo20Regular className="w-4 h-4" />}
            >
              Undo All
            </WinUIButton>
          </Card>
        </div>
      )}

      <Card className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <FilterTabs<"all" | TweakCategory>
            items={[
              { id: "all", label: "All", count: overview?.total_count ?? 0 },
              { id: "explorer", label: catLabel("explorer") },
              { id: "taskbar", label: catLabel("taskbar") },
              { id: "privacy", label: catLabel("privacy") },
              { id: "gaming", label: catLabel("gaming") },
              { id: "storage", label: catLabel("storage") },
            ]}
            value={category}
            onChange={setCategory}
          />
          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Filter settings..."
            className="h-8 px-3 rounded-md bg-[var(--bg-input)] border border-[var(--border-card)] text-xs text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)] w-52"
          />
        </div>
        <div className="text-xs text-[var(--text-muted)]">
          High-risk tweaks (disabling Defender, SmartScreen, VBS, SMB2, System Restore, or Windows Update) are intentionally excluded. Every change is readback-verified with exact rollback.
        </div>
      </Card>

      <Card padded={false} className="overflow-hidden divide-y divide-[var(--border-divider)]">
        {filteredItems.map((item) => {
          const needsAdminNow = item.requires_admin && !(overview?.is_elevated ?? false);
          return (
            <div
              key={item.id}
              className="px-4 py-3 flex items-center justify-between gap-4 hover:bg-[var(--fill-subtle)]"
            >
              <div className="min-w-0 space-y-0.5">
                <div className="flex items-center gap-2 flex-wrap">
                  <span className="text-sm font-medium text-[var(--text-primary)]">{item.title}</span>
                  <Badge>{catLabel(item.category)}</Badge>
                  {item.requires_admin && (
                    <Badge tone={needsAdminNow ? "warning" : "neutral"}>
                      <Shield16Regular className="w-3 h-3" />
                      HKLM · Admin
                    </Badge>
                  )}
                  {item.has_backup && <Badge tone="accent">Backed up</Badge>}
                </div>
                <p className="text-xs text-[var(--text-secondary)]">{item.description}</p>
                <div className="text-[11px] font-ibm-mono text-[var(--text-muted)]">
                  Current: {item.current_value} · Target: {item.optimized_value}
                </div>
              </div>

              <div className="shrink-0 flex items-center gap-2">
                <WinUIToggle
                  checked={item.applied}
                  onChange={() => handleToggleTweak(item)}
                  disabled={busyId === item.id || needsAdminNow}
                />
              </div>
            </div>
          );
        })}
      </Card>
    </div>
  );
};

export default SystemTweaksView;
