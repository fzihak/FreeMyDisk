export interface SavingsFile {
  selected: boolean;
  is_hardlink_or_clone: boolean;
}

export interface SavingsGroup {
  file_size: number;
  files: SavingsFile[];
}

/**
 * Bytes freed by trashing the selected copies. A hard link or clone shares its
 * data with another entry, so trashing it frees nothing; at least one copy is
 * always kept.
 */
export const selectedSavingsBytes = (groups: SavingsGroup[]): number =>
  groups.reduce((acc, g) => {
    const freeing = g.files.filter((f) => f.selected && !f.is_hardlink_or_clone).length;
    const removable = Math.min(freeing, Math.max(g.files.length - 1, 0));
    return acc + g.file_size * removable;
  }, 0);
