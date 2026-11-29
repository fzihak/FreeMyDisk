# Changelog

All notable changes to FreeMyDisk are listed here. The project follows
[Semantic Versioning](https://semver.org/).

## [1.0.1] - 2026-11-29

A safety release. Everyone on 1.0.0 should update. Installed copies offer the
update automatically.

### Fixed: data safety
- **Links are never followed when moving items to the Recycle Bin.** In 1.0.0 a
  symlink or junction inside a cache folder was resolved, and the folder it
  pointed to could go to the Recycle Bin instead of the link. Only the link is
  removed now.
- **Duplicates never offer a file as its own duplicate.** When overlapping
  folders, a `subst` drive or a mapped drive reached the same file twice, the
  only copy could be selected. Each physical file is now listed once, and hard
  links are never selected.
- **The Dashboard's one-click Clean uses the curated default set.** In 1.0.0 it
  took every rule marked safe, including Ollama models, the Hugging Face hub,
  Zoom data, Codex sessions and the Maven repository. It now uses the same set
  as Smart Select.
- **The search index reset and other repair actions report what actually
  happened**, instead of always saying they succeeded.
- **Registry leftovers match the whole app name.** An app called "Java" no
  longer offers `HKCU\Software\JavaSoft`. Keys shared by several products are
  never pre-selected.
- **The elevated helper no longer runs a diskpart script from your user Temp
  folder**, where another program could have changed it.
- **`C:\Windows\TempXYZ`-style folders stay protected.** Only the real Windows
  Temp folder is treated as cleanable.

### Fixed: cleanup
- Smart Select now selects 60 safe, rebuildable caches (browser caches, app
  caches and logs, crash dumps, Windows Update downloads, thumbnails and more).
  AI models, package stores and app data stay opt-in.
- The headline totals count each file once. Rules that cover the same folders
  no longer add up to more than a cleanup can free.
- A permanent delete that leaves files in use behind is reported as partial,
  not as success.
- Emptying the Recycle Bin waits for any other running cleanup, and the confirm
  dialog says that it is permanent.
- Recycle Bin retries are limited to items whose move failed, and folder sizes
  are measured correctly.
- SSD TRIM runs on every drive that was cleaned, not only C:.
- The recovery banner no longer returns on every start after an interrupted
  cleanup, and clearing history keeps items that still need a manual review.
- Starting the app while a CLI cleanup is running no longer moves the CLI's
  staged files back.

### Fixed: scanning
- Large Files and Duplicates now list OneDrive files that are on this PC and
  NTFS-compressed files. Online-only files stay out of Large Files.
- Large Files starts from the size threshold chosen in Settings.
- Duplicates no longer count hard links toward the space you would free.
- Risk labels match each rule (Safe, Low risk, Moderate, Recoverable).
- Paths with non-ASCII letters (for example `Ü` and `ü`) match case-insensitively.

### Fixed: command line
- `freemydisk clean` cleans every scanned item, not only the first 500 per rule.
- `clean` now cleans only the default rules. Pass `--include-risky` for the rest.
- `clean` loads the desktop app's custom rules, plus `--rules-path <folder>`.
- `--always-trash=false` now works.
- The summary shows the bytes moved to the Recycle Bin.

### Translations
- About 280 strings per language that were still in English are now translated
  in Bengali, Chinese (Simplified), French, German, Japanese, Korean,
  Portuguese (Brazil) and Spanish. Cleanup notifications are translated too.
  Error messages from the cleanup engine are still in English.

## [1.0.0] - 2026-11-26

The first public release.

### Added
- **122 cleanup rules** for Windows, browsers, apps, developer tools and AI
  caches. Each rule shows its risk level, the app that owns it and its exact
  size.
- **Dashboard** with drive health, one-click **Clean Now**, and Recycle Bin,
  memory and low-space cards.
- **Deep Cleanup**, with separate views for project build artifacts
  (`node_modules`, Rust `target`, `.venv` and more) and AI models and
  toolchains (Ollama, LM Studio, Hugging Face, Rust toolchains, Conda).
- **Space Visualizer**: an interactive treemap and a list of heavy folders.
- **Large Files** and **Duplicate Files**. Duplicates are confirmed with a
  full BLAKE3 hash, and every group keeps one copy.
- **Privacy Cleaner** for browser history, cookies, caches and sessions, with
  a cookie whitelist.
- **Apps & Leftovers**, **Startup Apps**, **System Maintenance** and
  **Windows Optimizer**, including compaction of WSL and Docker virtual disks.
- **Emergency Rescue** for a nearly full drive.
- **Audit Log & History**, with recovery of interrupted cleanups.
- **Command-line tool** `freemydisk-cli.exe` with 14 commands and `text`,
  `json` and `csv` output.
- **In-app updates** that ask before downloading and verify the signature.
- Dark, Light and OLED Night themes, and 9 languages.

### Safety
- Removals go to the Recycle Bin first. A file that can't be moved there is
  kept and flagged, never silently deleted.
- Every step is written to a crash-safe journal before it happens.
- System folders and files in use are never touched.
- No ads, no accounts and no telemetry. The only network request is the
  update check, which you can turn off.

[1.0.1]: https://github.com/fzihak/FreeMyDisk/releases/tag/v1.0.1
[1.0.0]: https://github.com/fzihak/FreeMyDisk/releases/tag/v1.0.0
