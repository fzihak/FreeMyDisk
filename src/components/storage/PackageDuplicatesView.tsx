import React, { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "@/stores/toast-store";
import { WinUIButton } from "@/components/winui/WinUIButton";
import { LiveScanProgressWidget } from "@/components/shared/LiveScanProgressWidget";
import { Card, StatCard, Badge, SectionTitle, EmptyState } from "@/components/ui";
import {
  ArrowClockwise20Regular,
  Delete20Regular,
  HardDrive20Regular,
  Link20Regular,
  DocumentCopy20Regular,
  Folder20Regular,
} from "@fluentui/react-icons";

interface StorageVolumeInfo {
  mount_point: string;
  volume_name: string;
  total_bytes: number;
  available_bytes: number;
}

interface GlobalCacheInstance {
  path: string;
  scope: string;
  size_bytes: number;
  is_junction: boolean;
}

interface GlobalCacheDuplicateGroup {
  tool_id: string;
  tool_name: string;
  instances: GlobalCacheInstance[];
  wasted_bytes: number;
  recommendation: string;
}

interface PackageCopy {
  path: string;
  project_root: string;
  drive: string;
  logical_bytes: number;
  unique_physical_bytes: number;
  hardlink_shared: boolean;
}

interface DuplicatePackageGroup {
  key: string;
  ecosystem: string;
  display_name: string;
  copies: PackageCopy[];
  reclaimable_bytes: number;
  all_hardlinked: boolean;
}

interface PackageDuplicateReport {
  global_cache_groups: GlobalCacheDuplicateGroup[];
  project_package_groups: DuplicatePackageGroup[];
  total_global_wasted_bytes: number;
  total_project_reclaimable_bytes: number;
  scanned_roots: string[];
}

function fmtSize(bytes: number): string {
  if (!bytes) return "0 B";
  const gb = bytes / (1024 * 1024 * 1024);
  if (gb >= 1) return `${gb.toFixed(2)} GB`;
  const mb = bytes / (1024 * 1024);
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  return `${(bytes / 1024).toFixed(0)} KB`;
}

export const PackageDuplicatesView: React.FC<{ volumes: StorageVolumeInfo[] }> = ({ volumes }) => {
  const [selectedRoots, setSelectedRoots] = useState<string[]>(() =>
    volumes.map((v) => v.mount_point)
  );
  const [customRoot, setCustomRoot] = useState("");
  const [scanning, setScanning] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const [report, setReport] = useState<PackageDuplicateReport | null>(null);
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(new Set());

  const toggleRoot = (root: string) => {
    setSelectedRoots((prev) =>
      prev.includes(root) ? prev.filter((r) => r !== root) : [...prev, root]
    );
  };

  const handleScan = async () => {
    setScanning(true);
    setSelectedPaths(new Set());
    try {
      const roots = [...selectedRoots];
      if (customRoot.trim()) roots.push(customRoot.trim());
      const res = await invoke<PackageDuplicateReport>("scan_package_duplicates", { roots });
      setReport(res);
    } catch (e) {
      toast.error("Scan failed", String(e));
    } finally {
      setScanning(false);
    }
  };

  const togglePath = (p: string) => {
    setSelectedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(p)) next.delete(p);
      else next.add(p);
      return next;
    });
  };

  const handleCleanSelected = async () => {
    if (selectedPaths.size === 0) return;
    setCleaning(true);
    try {
      const res = await invoke<{ cleaned_count: number; freed_bytes: number; errors: string[] }>(
        "clean_duplicate_package_paths",
        { paths: Array.from(selectedPaths) }
      );
      toast.success(
        "Duplicates moved to Recycle Bin",
        `${res.cleaned_count} · ${fmtSize(res.freed_bytes)}`
      );
      setSelectedPaths(new Set());
      await handleScan();
    } catch (e) {
      toast.error("Cleanup failed", String(e));
    } finally {
      setCleaning(false);
    }
  };

  return (
    <div className="space-y-5 select-none">
      <Card className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <div className="text-sm font-semibold text-[var(--text-primary)]">
              Cross-Drive Package &amp; Global Cache Duplicates
            </div>
            <p className="text-xs text-[var(--text-secondary)]">
              Finds split global caches across user profiles and drives, plus duplicate node_modules / Rust target / .venv across worktrees with NTFS hardlink deduplication.
            </p>
          </div>
          <WinUIButton
            variant="primary"
            onClick={handleScan}
            disabled={scanning}
            icon={<ArrowClockwise20Regular className={`w-4 h-4 ${scanning ? "animate-spin" : ""}`} />}
          >
            {scanning ? "Scanning..." : "Scan Package Duplicates"}
          </WinUIButton>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {volumes.map((v) => {
            const active = selectedRoots.includes(v.mount_point);
            return (
              <WinUIButton
                key={v.mount_point}
                size="sm"
                variant={active ? "primary" : "standard"}
                onClick={() => toggleRoot(v.mount_point)}
                icon={<HardDrive20Regular className="w-3.5 h-3.5" />}
              >
                {v.mount_point}
              </WinUIButton>
            );
          })}
          <input
            type="text"
            value={customRoot}
            onChange={(e) => setCustomRoot(e.target.value)}
            placeholder="Extra root (e.g. D:\worktrees)"
            className="h-8 px-2.5 rounded-md border border-[var(--border-card)] bg-[var(--bg-input)] text-xs font-code text-[var(--text-primary)] w-56"
          />
        </div>
      </Card>

      {scanning && (
        <LiveScanProgressWidget
          scanType="package_duplicates"
          title="Scanning package & cache duplicates..."
          subtitle="Checking profile global caches and scanning node_modules, target/ and .venv with NTFS hardlink deduplication..."
        />
      )}

      {!scanning && report && (
        <>
          <div className="grid gap-3 sm:grid-cols-3">
            <StatCard
              label="Duplicate Global Caches"
              value={fmtSize(report.total_global_wasted_bytes)}
              hint={`${report.global_cache_groups.length} groups`}
              icon={<Folder20Regular />}
            />
            <StatCard
              label="Project Package Duplicates"
              value={fmtSize(report.total_project_reclaimable_bytes)}
              hint={`${report.project_package_groups.length} groups (hardlink-aware)`}
              icon={<DocumentCopy20Regular />}
            />
            <StatCard
              label="Selected for Trash"
              value={selectedPaths.size}
              hint={
                selectedPaths.size > 0
                  ? "Safe Recycle Bin removal"
                  : "Check extra copies below"
              }
              icon={<Delete20Regular />}
            />
          </div>

          {selectedPaths.size > 0 && (
            <div className="flex justify-end">
              <WinUIButton
                variant="danger"
                onClick={handleCleanSelected}
                disabled={cleaning}
                icon={<Delete20Regular className="w-4 h-4" />}
              >
                {cleaning
                  ? "Moving..."
                  : `Move selected copies to Trash (${selectedPaths.size})`}
              </WinUIButton>
            </div>
          )}

          {/* Level 1: Global Caches */}
          <SectionTitle>
            Level 1 — Split Global Caches Across Profiles &amp; Drives
          </SectionTitle>
          {report.global_cache_groups.length === 0 ? (
            <EmptyState
              icon={<Folder20Regular />}
              title="No duplicated global caches found"
            />
          ) : (
            <div className="space-y-2.5">
              {report.global_cache_groups.map((g) => (
                <Card key={g.tool_id} className="space-y-2">
                  <div className="flex items-center justify-between gap-2 flex-wrap">
                    <span className="text-sm font-semibold text-[var(--text-primary)]">{g.tool_name}</span>
                    <Badge tone="warning">Wasted: {fmtSize(g.wasted_bytes)}</Badge>
                  </div>
                  <p className="text-xs text-[var(--text-secondary)]">{g.recommendation}</p>
                  <div className="divide-y divide-[var(--border-divider)]">
                    {g.instances.map((inst, idx) => (
                      <label
                        key={inst.path}
                        className="py-1.5 flex items-center justify-between gap-2 text-xs cursor-pointer"
                      >
                        <div className="flex items-center gap-2 min-w-0">
                          {!inst.is_junction && idx > 0 ? (
                            <input
                              type="checkbox"
                              checked={selectedPaths.has(inst.path)}
                              onChange={() => togglePath(inst.path)}
                              className="accent-[var(--accent)]"
                            />
                          ) : (
                            <span className="w-3.5 inline-block" />
                          )}
                          <Badge tone={inst.is_junction ? "success" : idx === 0 ? "accent" : "neutral"}>
                            {inst.is_junction ? "Junction" : idx === 0 ? "Primary" : inst.scope}
                          </Badge>
                          <span className="font-code text-[var(--text-muted)] truncate select-text">
                            {inst.path}
                          </span>
                        </div>
                        <span className="font-mono shrink-0 text-[var(--text-primary)]">
                          {fmtSize(inst.size_bytes)}
                        </span>
                      </label>
                    ))}
                  </div>
                </Card>
              ))}
            </div>
          )}

          {/* Level 2: Project & Worktree Packages */}
          <SectionTitle>
            Level 2 — Duplicate Project &amp; Worktree Packages (node_modules, target/, .venv)
          </SectionTitle>
          {report.project_package_groups.length === 0 ? (
            <EmptyState
              icon={<DocumentCopy20Regular />}
              title="No large duplicate packages found"
            />
          ) : (
            <div className="space-y-2.5">
              {report.project_package_groups.slice(0, 60).map((g) => (
                <Card key={g.key} className="space-y-2">
                  <div className="flex items-center justify-between gap-2 flex-wrap">
                    <div className="flex items-center gap-2">
                      <span className="text-sm font-semibold text-[var(--text-primary)]">{g.display_name}</span>
                      <Badge>{g.ecosystem}</Badge>
                      {g.all_hardlinked && (
                        <Badge tone="success">
                          <Link20Regular className="w-3 h-3" />
                          NTFS Hardlink · 0 B wasted
                        </Badge>
                      )}
                    </div>
                    <span className="text-xs font-mono font-semibold text-[var(--text-primary)]">
                      Reclaimable: {fmtSize(g.reclaimable_bytes)}
                    </span>
                  </div>
                  <div className="divide-y divide-[var(--border-divider)]">
                    {g.copies.map((copy, idx) => (
                      <label
                        key={copy.path}
                        className="py-1.5 flex items-center justify-between gap-2 text-xs cursor-pointer"
                      >
                        <div className="flex items-center gap-2 min-w-0">
                          {!copy.hardlink_shared && idx > 0 ? (
                            <input
                              type="checkbox"
                              checked={selectedPaths.has(copy.path)}
                              onChange={() => togglePath(copy.path)}
                              className="accent-[var(--accent)]"
                            />
                          ) : (
                            <span className="w-3.5 inline-block" />
                          )}
                          <Badge tone="neutral">{copy.drive}</Badge>
                          <span className="font-code text-[var(--text-muted)] truncate select-text" title={copy.path}>
                            {copy.path}
                          </span>
                        </div>
                        <span className="font-mono shrink-0 text-[var(--text-secondary)]">
                          {copy.hardlink_shared ? "Hardlink (0 B)" : fmtSize(copy.unique_physical_bytes)}
                        </span>
                      </label>
                    ))}
                  </div>
                </Card>
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
};
