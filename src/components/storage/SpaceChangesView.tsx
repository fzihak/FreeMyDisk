import React, { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { toast } from "@/stores/toast-store";
import { Card, Badge, StatCard, FilterTabs } from "@/components/ui";
import { WinUIButton } from "@/components/winui/WinUIButton";
import {
  ArrowClockwise20Regular,
  ArrowTrending20Regular,
  Delete20Regular,
  FolderOpen20Regular,
  History20Regular,
} from "@fluentui/react-icons";

export interface SpaceSnapshotSummary {
  id: string;
  root: string;
  captured_at_ms: number;
  total_bytes: number;
  file_count: number;
  dir_count: number;
  entry_count: number;
}

export interface SpaceChangeItem {
  path: string;
  name: string;
  depth: number;
  before_bytes: number;
  after_bytes: number;
  delta_bytes: number;
  before_files: number;
  after_files: number;
  status: "grown" | "new" | "shrunk" | "removed";
}

export interface SpaceDiffResult {
  before_id: string;
  after_id: string;
  root: string;
  before_at_ms: number;
  after_at_ms: number;
  before_total_bytes: number;
  after_total_bytes: number;
  total_delta_bytes: number;
  grown_count: number;
  new_count: number;
  shrunk_count: number;
  removed_count: number;
  grown: SpaceChangeItem[];
  shrunk: SpaceChangeItem[];
}

interface SpaceChangesViewProps {
  selectedRoot: string;
  onCaptureSnapshot: () => void;
  capturing: boolean;
  refreshToken: number;
}

const formatBytes = (bytes: number): string => {
  const abs = Math.abs(bytes);
  if (abs === 0) return "0 B";
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.min(sizes.length - 1, Math.floor(Math.log(abs) / Math.log(k)));
  return `${(abs / Math.pow(k, i)).toFixed(i >= 3 ? 2 : 1)} ${sizes[i]}`;
};

const formatSignedBytes = (delta: number): string => {
  if (delta === 0) return "0 B";
  return `${delta > 0 ? "+" : "−"}${formatBytes(delta)}`;
};

const formatDateTime = (ms: number): string => {
  if (!ms) return "—";
  try {
    return new Date(ms).toLocaleString(undefined, {
      day: "2-digit",
      month: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return String(ms);
  }
};

export const SpaceChangesView: React.FC<SpaceChangesViewProps> = ({
  selectedRoot,
  onCaptureSnapshot,
  capturing,
  refreshToken,
}) => {
  const [snapshots, setSnapshots] = useState<SpaceSnapshotSummary[]>([]);
  const [beforeId, setBeforeId] = useState<string>("");
  const [afterId, setAfterId] = useState<string>("");
  const [diff, setDiff] = useState<SpaceDiffResult | null>(null);
  const [loading, setLoading] = useState<boolean>(false);
  const [bucket, setBucket] = useState<"grown" | "shrunk">("grown");
  const [depthFilter, setDepthFilter] = useState<"all" | "top">("all");

  const loadSnapshots = useCallback(async () => {
    setLoading(true);
    try {
      const list = await invoke<SpaceSnapshotSummary[]>("list_space_snapshots_cmd", {
        root: selectedRoot || null,
      });
      setSnapshots(list);
      if (list.length >= 2) {
        const newest = list[0].id;
        const previous = list[1].id;
        setAfterId(newest);
        setBeforeId(previous);
        const res = await invoke<SpaceDiffResult>("compare_space_snapshots_cmd", {
          beforeId: previous,
          afterId: newest,
        });
        setDiff(res);
      } else {
        setBeforeId(list[0]?.id ?? "");
        setAfterId(list[0]?.id ?? "");
        setDiff(null);
      }
    } catch (e) {
      toast.error("Failed to load snapshots", String(e));
    } finally {
      setLoading(false);
    }
  }, [selectedRoot]);

  useEffect(() => {
    void loadSnapshots();
  }, [loadSnapshots, refreshToken]);

  const handleCompare = async (b: string, a: string) => {
    setBeforeId(b);
    setAfterId(a);
    if (!b || !a || b === a) {
      setDiff(null);
      return;
    }
    try {
      const res = await invoke<SpaceDiffResult>("compare_space_snapshots_cmd", {
        beforeId: b,
        afterId: a,
      });
      setDiff(res);
    } catch (e) {
      toast.error("Comparison failed", String(e));
    }
  };

  const handleDeleteSnapshot = async (id: string) => {
    try {
      await invoke("delete_space_snapshot_cmd", { id });
      await loadSnapshots();
    } catch (e) {
      toast.error("Failed to delete snapshot", String(e));
    }
  };

  const activeItems = (bucket === "grown" ? diff?.grown : diff?.shrunk) ?? [];
  const visibleItems =
    depthFilter === "top" ? activeItems.filter((item) => item.depth === 1) : activeItems;

  return (
    <div className="space-y-4">
      <Card className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0">
            <h2 className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
              <History20Regular className="w-4 h-4 text-[var(--accent-text)]" />
              {`Space Changes on ${selectedRoot || "drive"}`}
            </h2>
            <p className="text-xs text-[var(--text-secondary)] mt-0.5">
              Every Storage Map scan saves a compact snapshot automatically. Compare any two snapshots
              to see which folders grew or shrank.
            </p>
          </div>
          <div className="flex items-center gap-2 shrink-0">
            <WinUIButton
              variant="primary"
              size="sm"
              onClick={onCaptureSnapshot}
              disabled={capturing}
              icon={<ArrowClockwise20Regular className={`w-4 h-4 ${capturing ? "animate-spin" : ""}`} />}
            >
              {capturing ? "Capturing..." : "Capture Snapshot"}
            </WinUIButton>
            <WinUIButton variant="standard" size="sm" onClick={() => loadSnapshots()} disabled={loading}>
              Refresh
            </WinUIButton>
          </div>
        </div>

        {snapshots.length >= 2 && (
          <div className="pt-3 border-t border-[var(--border-divider)] flex flex-wrap items-center gap-3 text-xs">
            <label className="flex items-center gap-2 text-[var(--text-secondary)]">
              <span>Before:</span>
              <select
                value={beforeId}
                onChange={(e) => handleCompare(e.target.value, afterId)}
                className="h-8 px-2 rounded-md bg-[var(--bg-input)] border border-[var(--border-card)] text-[var(--text-primary)] font-ibm-mono"
              >
                {snapshots.map((s) => (
                  <option key={s.id} value={s.id} className="bg-[var(--bg-card)]">
                    {formatDateTime(s.captured_at_ms)} · {formatBytes(s.total_bytes)}
                  </option>
                ))}
              </select>
            </label>

            <label className="flex items-center gap-2 text-[var(--text-secondary)]">
              <span>After:</span>
              <select
                value={afterId}
                onChange={(e) => handleCompare(beforeId, e.target.value)}
                className="h-8 px-2 rounded-md bg-[var(--bg-input)] border border-[var(--border-card)] text-[var(--text-primary)] font-ibm-mono"
              >
                {snapshots.map((s) => (
                  <option key={s.id} value={s.id} className="bg-[var(--bg-card)]">
                    {formatDateTime(s.captured_at_ms)} · {formatBytes(s.total_bytes)}
                  </option>
                ))}
              </select>
            </label>

            <Badge className="font-ibm-mono">{`Snapshots: ${snapshots.length}`}</Badge>
          </div>
        )}
      </Card>

      {snapshots.length < 2 ? (
        <Card className="py-10 px-6 text-center space-y-2">
          <ArrowTrending20Regular className="w-8 h-8 text-[var(--text-muted)] mx-auto" />
          <div className="text-sm font-medium text-[var(--text-primary)]">
            {snapshots.length === 0
              ? `No snapshots saved for ${selectedRoot || "this drive"} yet`
              : `1 snapshot saved (${formatDateTime(snapshots[0].captured_at_ms)} · ${formatBytes(snapshots[0].total_bytes)}). Capture a second snapshot to compare.`}
          </div>
          <p className="text-xs text-[var(--text-secondary)] max-w-md mx-auto">
            Click Capture Snapshot now, then capture again later to see exact per-folder growth and
            reduction.
          </p>
        </Card>
      ) : diff ? (
        <>
          <div className="grid gap-3 sm:grid-cols-3">
            <StatCard
              label="Net Change"
              value={formatSignedBytes(diff.total_delta_bytes)}
              tone={diff.total_delta_bytes > 0 ? "warning" : diff.total_delta_bytes < 0 ? "success" : "neutral"}
              hint={`${formatBytes(diff.before_total_bytes)} → ${formatBytes(diff.after_total_bytes)}`}
              icon={<ArrowTrending20Regular />}
            />
            <StatCard
              label="Grown / New"
              value={`${diff.grown_count + diff.new_count}`}
              hint={`${diff.grown_count} grown, ${diff.new_count} new`}
            />
            <StatCard
              label="Shrunk / Removed"
              value={`${diff.shrunk_count + diff.removed_count}`}
              hint={`${diff.shrunk_count} shrunk, ${diff.removed_count} removed`}
            />
          </div>

          <Card padded={false} className="overflow-hidden">
            <div className="px-4 py-3 border-b border-[var(--border-divider)] flex flex-wrap items-center justify-between gap-2">
              <FilterTabs<"grown" | "shrunk">
                items={[
                  { id: "grown", label: "Grown & New", count: diff.grown.length },
                  { id: "shrunk", label: "Shrunk & Removed", count: diff.shrunk.length },
                ]}
                value={bucket}
                onChange={setBucket}
              />
              <FilterTabs<"all" | "top">
                items={[
                  { id: "all", label: "All depths" },
                  { id: "top", label: "Top-level only" },
                ]}
                value={depthFilter}
                onChange={setDepthFilter}
              />
            </div>

            {visibleItems.length === 0 ? (
              <div className="py-10 text-center text-xs text-[var(--text-secondary)]">
                No changes in this category.
              </div>
            ) : (
              <div className="divide-y divide-[var(--border-divider)] max-h-[460px] overflow-auto">
                {visibleItems.map((item) => (
                  <div
                    key={item.path}
                    className="px-4 py-2.5 flex items-center justify-between gap-3 hover:bg-[var(--fill-subtle)]"
                  >
                    <div className="min-w-0">
                      <div className="flex items-center gap-2 flex-wrap">
                        <span className="text-sm font-medium text-[var(--text-primary)] truncate">
                          {item.name}
                        </span>
                        <Badge
                          tone={
                            item.status === "new" || item.status === "grown"
                              ? "warning"
                              : "success"
                          }
                        >
                          {item.status === "new"
                            ? "New"
                            : item.status === "grown"
                            ? "Grew"
                            : item.status === "removed"
                            ? "Removed"
                            : "Shrunk"}
                        </Badge>
                        <span className="text-xs font-ibm-mono text-[var(--text-muted)]">
                          {formatBytes(item.before_bytes)} → {formatBytes(item.after_bytes)}
                        </span>
                      </div>
                      <div className="text-xs font-code text-[var(--text-muted)] truncate mt-0.5">
                        {item.path}
                      </div>
                    </div>

                    <div className="flex items-center gap-2 shrink-0">
                      <span
                        className={`text-sm font-ibm-mono font-semibold tabular-nums ${
                          item.delta_bytes > 0 ? "text-[var(--danger)]" : "text-[var(--success)]"
                        }`}
                      >
                        {formatSignedBytes(item.delta_bytes)}
                      </span>
                      {item.status !== "removed" && (
                        <WinUIButton
                          variant="subtle"
                          size="sm"
                          className="w-8 !px-0"
                          onClick={() => revealItemInDir(item.path).catch(() => {})}
                          icon={<FolderOpen20Regular className="w-4 h-4" />}
                          title="Open in Explorer"
                        />
                      )}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </Card>
        </>
      ) : null}

      {snapshots.length > 0 && (
        <Card className="space-y-2">
          <div className="text-xs font-semibold text-[var(--text-secondary)]">Saved Snapshots</div>
          <div className="divide-y divide-[var(--border-divider)]">
            {snapshots.slice(0, 6).map((s) => (
              <div key={s.id} className="py-1.5 flex items-center justify-between gap-2 text-xs">
                <div className="flex items-center gap-2 min-w-0 font-ibm-mono">
                  <span className="text-[var(--text-primary)]">{formatDateTime(s.captured_at_ms)}</span>
                  <Badge>{s.root}</Badge>
                  <span className="text-[var(--text-secondary)]">{formatBytes(s.total_bytes)}</span>
                  <span className="text-[var(--text-muted)]">({s.entry_count} dirs)</span>
                </div>
                <WinUIButton
                  variant="subtle"
                  size="sm"
                  onClick={() => handleDeleteSnapshot(s.id)}
                  icon={<Delete20Regular className="w-3.5 h-3.5" />}
                  title="Delete snapshot"
                />
              </div>
            ))}
          </div>
        </Card>
      )}
    </div>
  );
};
