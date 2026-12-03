import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Warning20Filled, Dismiss16Regular } from "@fluentui/react-icons";
import { useI18nStore } from "@/i18n";
import { toast } from "@/stores/toast-store";
import { WinUIButton } from "@/components/winui/WinUIButton";
import { Card } from "@/components/ui";

interface DisposalItemResult {
  path: string;
  success: boolean;
  bytes_freed: number;
  route_used: string;
  error?: string | null;
}

type ItemStatus = "pending" | "recycled" | "deleted" | "partial";

export interface FailedTrashItem {
  path: string;
  /** Why the last attempt failed: a backend code or an error message. */
  error?: string | null;
  status: ItemStatus;
}

/** Items of a cleanup the Recycle Bin refused, with the reason for each. */
export const failedTrashItems = (
  results: DisposalItemResult[],
  failedPaths: string[]
): FailedTrashItem[] => {
  const failed = new Set(failedPaths);
  return results
    .filter((r) => !r.success && failed.has(r.path))
    .map((r) => ({ path: r.path, error: r.error, status: "pending" as const }));
};

/** Lower-case, forward-slash form for comparing paths from different sources. */
export const normalizePath = (p: string) => p.replace(/\\/g, "/").toLowerCase();

/** Paths the dialog removed from disk (moved to the bin or deleted, also in part). */
export const resolvedPaths = (items: FailedTrashItem[]): Set<string> =>
  new Set(items.filter((i) => i.status !== "pending").map((i) => normalizePath(i.path)));

type Reason = "admin" | "inUse" | "other";

const classify = (error?: string | null): Reason => {
  const e = (error ?? "").toLowerCase();
  if (e === "needs_administrator" || e.includes("os error 5") || e.includes("access is denied"))
    return "admin";
  if (e === "in_use" || e.includes("in use") || e.includes("os error 32") || e.includes("being used"))
    return "inUse";
  return "other";
};

interface Props {
  items: FailedTrashItem[];
  onChange: (items: FailedTrashItem[]) => void;
  /**
   * Called when the dialog closes, with the final state of every item; anything
   * still pending stays on disk.
   */
  onClose: (items: FailedTrashItem[]) => void;
}

/**
 * Lists everything the Recycle Bin refused at once. The user can retry the
 * Recycle Bin, delete permanently, or keep all of it; the dialog can always be
 * closed (button, X or Esc), and closing keeps the files.
 */
export const FailedTrashDialog: React.FC<Props> = ({ items, onChange, onClose }) => {
  const { t } = useI18nStore();
  const [busy, setBusy] = useState(false);
  const pending = items.filter((i) => i.status === "pending");

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) onClose(items);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, items, onClose]);

  const run = async (command: "retry_failed_trash" | "force_delete_permanently") => {
    setBusy(true);
    let next = items;
    for (const item of items) {
      if (item.status !== "pending") continue;
      let updated: FailedTrashItem;
      try {
        const r = await invoke<DisposalItemResult>(command, { path: item.path });
        if (r.success) {
          updated = { ...item, status: command === "retry_failed_trash" ? "recycled" : "deleted" };
        } else if (command === "force_delete_permanently" && r.bytes_freed > 0) {
          // Most of it is gone; what is left is held open by another program.
          updated = { ...item, status: "partial", error: r.error };
        } else {
          updated = { ...item, error: r.error };
        }
      } catch (e) {
        updated = { ...item, error: String(e) };
      }
      next = next.map((i) => (i.path === item.path ? updated : i));
      onChange(next);
    }
    setBusy(false);
    if (next.every((i) => i.status !== "pending")) {
      toast.success(t.cleanup.cleanComplete, "");
      onClose(next);
    }
  };

  const statusLabel = (item: FailedTrashItem): string => {
    switch (item.status) {
      case "recycled":
        return t.cleanup.statusRecycled;
      case "deleted":
        return t.cleanup.statusDeleted;
      case "partial":
        return t.cleanup.statusPartlyDeleted;
      default: {
        const reason = classify(item.error);
        if (reason === "admin") return t.dashboard.reasonNeedsAdmin;
        if (reason === "inUse") return t.dashboard.reasonInUse;
        return t.dashboard.reasonTrashUnavailable;
      }
    }
  };

  const anyInUse = pending.some((i) => classify(i.error) === "inUse");
  const anyAdmin = pending.some((i) => classify(i.error) === "admin");

  return (
    <div
      className="fixed inset-0 bg-black/60 backdrop-blur-sm flex items-center justify-center p-4 z-50"
      onClick={() => !busy && onClose(items)}
    >
      <Card
        className="max-w-2xl w-full p-6 space-y-4 shadow-xl"
        onClick={(e: React.MouseEvent) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-labelledby="failed-trash-title"
      >
        <div className="flex items-start gap-3">
          <div className="w-10 h-10 rounded-lg bg-[var(--fill-subtle)] border border-[var(--border-card)] flex items-center justify-center text-[var(--brand-amber)] shrink-0">
            <Warning20Filled className="w-5 h-5" />
          </div>
          <div className="flex-1 min-w-0">
            <h3 id="failed-trash-title" className="font-semibold text-[var(--text-primary)] text-base">
              {t.cleanup.trashFailedTitle}
            </h3>
            <p className="text-sm text-[var(--text-secondary)]">
              {t.cleanup.trashFailedListDesc.replace("{count}", String(items.length))}
            </p>
          </div>
          <button
            onClick={() => onClose(items)}
            disabled={busy}
            aria-label={t.common.dismiss}
            className="p-1.5 rounded-md text-[var(--text-muted)] hover:bg-[var(--fill-subtle)] hover:text-[var(--text-primary)] disabled:opacity-40"
          >
            <Dismiss16Regular />
          </button>
        </div>

        <ul className="max-h-64 overflow-auto rounded-md border border-[var(--border-card)] divide-y divide-[var(--border-card)]">
          {items.map((item) => (
            <li key={item.path} className="flex items-center gap-3 px-3 py-2">
              <span
                className="flex-1 min-w-0 truncate font-code text-xs text-[var(--text-secondary)]"
                title={item.path}
              >
                {item.path}
              </span>
              <span
                className={`shrink-0 text-xs ${
                  item.status === "pending" ? "text-[var(--brand-amber)]" : "text-[var(--success)]"
                }`}
              >
                {statusLabel(item)}
              </span>
            </li>
          ))}
        </ul>

        {anyInUse && <p className="text-sm text-[var(--text-secondary)]">{t.cleanup.inUseHint}</p>}
        {anyAdmin && <p className="text-sm text-[var(--text-secondary)]">{t.cleanup.adminHint}</p>}
        <p className="text-sm text-[var(--text-secondary)] leading-relaxed">{t.cleanup.trashFailedHelp}</p>

        <div className="flex items-center justify-end gap-2 pt-2">
          <WinUIButton variant="standard" onClick={() => onClose(items)} disabled={busy}>
            {pending.length > 0 ? t.cleanup.keepAllAction : t.common.dismiss}
          </WinUIButton>
          <WinUIButton
            variant="standard"
            onClick={() => run("retry_failed_trash")}
            disabled={busy || pending.length === 0}
          >
            {t.cleanup.retryTrash}
          </WinUIButton>
          <WinUIButton
            variant="danger"
            onClick={() => run("force_delete_permanently")}
            disabled={busy || pending.length === 0}
          >
            {t.cleanup.permanentDeleteAction}
          </WinUIButton>
        </div>
      </Card>
    </div>
  );
};
