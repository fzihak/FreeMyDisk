import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { RuleScanSummary } from "@/types/cleanup";

/** Reported by the scan as an extra entry; the backend has no paths for it. */
const RECYCLE_BIN_RULE = "windows_recycle_bin";

/** Plain sum of the per-rule totals. Paths that several rules match count more than once. */
export function sumRuleBytes(summaries: RuleScanSummary[], ruleIds: Iterable<string>): number {
  const ids = new Set(ruleIds);
  return summaries.filter((r) => ids.has(r.rule_id)).reduce((acc, r) => acc + r.total_bytes, 0);
}

/**
 * Bytes the given rules would remove, with every path counted once. Several
 * rules can match the same cache folder (or a folder inside another rule's
 * folder), so the per-rule totals cannot simply be added up. The backend
 * dedupes the last scan's paths; until it answers, or if it fails, the plain
 * sum (`fallback`) is shown. The result is never larger than the fallback.
 */
export function useDedupedBytes(
  summaries: RuleScanSummary[],
  ruleIds: string[],
  fallback: number,
  options: { skipAdminPaths?: boolean } = {}
): number {
  const [deduped, setDeduped] = useState<{ key: string; bytes: number } | null>(null);
  const skipAdminPaths = options.skipAdminPaths ?? false;
  const scanIds = ruleIds.filter((id) => id !== RECYCLE_BIN_RULE).sort();
  const binBytes = ruleIds.includes(RECYCLE_BIN_RULE) ? sumRuleBytes(summaries, [RECYCLE_BIN_RULE]) : 0;
  const key = `${skipAdminPaths}|${scanIds.join(",")}`;

  useEffect(() => {
    let stale = false;
    if (scanIds.length === 0) {
      setDeduped({ key, bytes: 0 });
      return;
    }
    invoke<{ bytes: number; items: number }>("get_cleanup_selection_total", {
      ruleIds: scanIds,
      skipAdminPaths,
    })
      .then((res) => {
        if (!stale) setDeduped({ key, bytes: res.bytes });
      })
      .catch(() => {
        if (!stale) setDeduped(null);
      });
    return () => {
      stale = true;
    };
    // `summaries` changes on every rescan; the key covers the selection itself.
  }, [key, summaries]);

  if (!deduped || deduped.key !== key) return fallback;
  return Math.min(fallback, deduped.bytes + binBytes);
}
