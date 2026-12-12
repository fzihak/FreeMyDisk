import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "@/stores/toast-store";
import { WinUIButton } from "@/components/winui/WinUIButton";
import { Card, StatCard, Badge, SectionTitle, EmptyState } from "@/components/ui";
import {
  HardDrive20Regular,
  Link20Regular,
  ArrowClockwise20Regular,
  Folder20Regular,
  Warning20Regular,
  CheckmarkCircle20Filled,
} from "@fluentui/react-icons";

interface RelocatableCache {
  id: string;
  name: string;
  category: string;
  source_path: string;
  size_bytes: number;
  is_already_junction: boolean;
  junction_target: string | null;
  running_blockers: string[];
}

interface TargetDriveOption {
  root: string;
  label: string;
  available_bytes: number;
  total_bytes: number;
}

interface CacheRelocationOverview {
  caches: RelocatableCache[];
  target_drives: TargetDriveOption[];
  total_on_system_drive_bytes: number;
}

interface RelocateResult {
  success: boolean;
  source_path: string;
  destination_path: string;
  moved_bytes: number;
  message: string;
}

function fmtSize(bytes: number): string {
  if (!bytes) return "0 B";
  const gb = bytes / (1024 * 1024 * 1024);
  if (gb >= 1) return `${gb.toFixed(2)} GB`;
  const mb = bytes / (1024 * 1024);
  return `${mb.toFixed(1)} MB`;
}

export const CacheRelocationView: React.FC<{ refreshToken?: number }> = ({ refreshToken = 0 }) => {
  const [overview, setOverview] = useState<CacheRelocationOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [selectedDrive, setSelectedDrive] = useState<string>("");
  const [movingId, setMovingId] = useState<string | null>(null);

  const load = async () => {
    setLoading(true);
    try {
      const data = await invoke<CacheRelocationOverview>("scan_relocatable_caches");
      setOverview(data);
      if (!selectedDrive && data.target_drives.length > 0) {
        const best = [...data.target_drives].sort((a, b) => b.available_bytes - a.available_bytes)[0];
        setSelectedDrive(best.root);
      }
    } catch (e) {
      toast.error("Scan failed", String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
  }, [refreshToken]);

  const handleMove = async (cache: RelocatableCache) => {
    if (!selectedDrive) return;
    setMovingId(cache.id);
    try {
      const res = await invoke<RelocateResult>("relocate_cache_to_drive", {
        sourcePath: cache.source_path,
        targetDrive: selectedDrive,
      });
      toast.success(
        "Cache relocated via NTFS Junction",
        `${cache.name} → ${res.destination_path} (${fmtSize(res.moved_bytes)})`
      );
      await load();
    } catch (e) {
      toast.error("Relocation failed", String(e));
    } finally {
      setMovingId(null);
    }
  };

  const relocatedCount = overview?.caches.filter((c) => c.is_already_junction).length ?? 0;

  return (
    <div className="space-y-5 select-none">
      <div className="grid gap-3 sm:grid-cols-3">
        <StatCard
          label="Dev Caches on C:"
          value={fmtSize(overview?.total_on_system_drive_bytes ?? 0)}
          hint="Relocatable without re-downloading"
          icon={<HardDrive20Regular />}
        />
        <StatCard
          label="Already Junctioned"
          value={relocatedCount}
          hint="Transparently linked to another drive"
          icon={<Link20Regular />}
          tone={relocatedCount > 0 ? "success" : "neutral"}
        />
        <StatCard
          label="Target Drive"
          value={selectedDrive || "None"}
          hint={
            overview?.target_drives.find((d) => d.root === selectedDrive)
              ? `Free: ${fmtSize(
                  overview.target_drives.find((d) => d.root === selectedDrive)!.available_bytes
                )}`
              : "Requires a secondary NTFS drive"
          }
          icon={<Folder20Regular />}
        />
      </div>

      {/* Target drive picker */}
      {overview && overview.target_drives.length > 0 && (
        <Card className="py-3 flex flex-wrap items-center justify-between gap-3">
          <div className="space-y-0.5">
            <div className="text-sm font-semibold text-[var(--text-primary)]">
              Destination drive for C: caches
            </div>
            <p className="text-xs text-[var(--text-secondary)]">
              Lock-probe rename → copy → byte verification → NTFS Junction → remove original (automatic rollback on failure).
            </p>
          </div>
          <div className="flex flex-wrap gap-2">
            {overview.target_drives.map((d) => (
              <WinUIButton
                key={d.root}
                variant={selectedDrive === d.root ? "primary" : "standard"}
                size="sm"
                onClick={() => setSelectedDrive(d.root)}
              >
                {d.root} {d.label ? `(${d.label}) ` : ""}· {fmtSize(d.available_bytes)}
              </WinUIButton>
            ))}
          </div>
        </Card>
      )}

      <SectionTitle>
        Heavy Caches &amp; Toolchains (.cargo, .rustup, pnpm, uv, Playwright, NuGet, Gradle, Ollama)
      </SectionTitle>

      {loading && !overview ? (
        <EmptyState
          icon={<ArrowClockwise20Regular className="animate-spin" />}
          title="Scanning caches..."
        />
      ) : !overview || overview.caches.length === 0 ? (
        <EmptyState
          icon={<Link20Regular />}
          title="No heavy caches (> 10 MB) found on C:"
        />
      ) : (
        <Card padded={false} className="overflow-hidden">
          <div className="divide-y divide-[var(--border-divider)]">
            {overview.caches.map((cache) => {
              const busy = movingId === cache.id;
              return (
                <div
                  key={cache.id}
                  className="px-4 py-3 flex flex-col md:flex-row md:items-center gap-3 hover:bg-[var(--fill-subtle)] transition-colors"
                >
                  <div className="flex-1 min-w-0 space-y-1">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-sm font-semibold text-[var(--text-primary)]">{cache.name}</span>
                      <Badge>{cache.category}</Badge>
                      {cache.is_already_junction && (
                        <Badge tone="success">
                          <CheckmarkCircle20Filled className="w-3 h-3" />
                          NTFS Junction active
                        </Badge>
                      )}
                      {cache.running_blockers.length > 0 && !cache.is_already_junction && (
                        <Badge tone="warning">
                          <Warning20Regular className="w-3 h-3" />
                          Close: {cache.running_blockers.join(", ")}
                        </Badge>
                      )}
                    </div>
                    <div className="font-code text-xs text-[var(--text-muted)] truncate select-text" title={cache.source_path}>
                      {cache.source_path}
                      {cache.junction_target ? `  →  ${cache.junction_target}` : ""}
                    </div>
                  </div>

                  <div className="flex items-center gap-4 shrink-0 self-end md:self-center">
                    {!cache.is_already_junction && (
                      <div className="text-sm font-semibold font-ibm-mono text-[var(--text-primary)]">
                        {fmtSize(cache.size_bytes)}
                      </div>
                    )}
                    <WinUIButton
                      variant={cache.is_already_junction ? "subtle" : "primary"}
                      disabled={cache.is_already_junction || !selectedDrive || busy || movingId !== null}
                      onClick={() => handleMove(cache)}
                      icon={
                        busy ? (
                          <ArrowClockwise20Regular className="w-4 h-4 animate-spin" />
                        ) : (
                          <Link20Regular className="w-4 h-4" />
                        )
                      }
                    >
                      {cache.is_already_junction
                        ? "Relocated"
                        : busy
                        ? "Moving..."
                        : `Move to ${selectedDrive}`}
                    </WinUIButton>
                  </div>
                </div>
              );
            })}
          </div>
        </Card>
      )}
    </div>
  );
};
