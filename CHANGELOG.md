# Changelog

All notable changes to FreeMyDisk are listed here. The project follows
[Semantic Versioning](https://semver.org/).

## [1.0.4] - 2026-12-22

Large drives scan with less memory, and FreeMyDisk speaks Russian. Installed
copies offer the update automatically.

### Fixed: scanning large drives
- **Scans of very large drives no longer use up memory.** Large Files, Space
  Visualizer and Heaviest Folders keep the list of waiting folders small.
- **Space Visualizer and Heaviest Folders show live progress** while they
  scan, instead of appearing stuck.

### Added
- **Russian.** FreeMyDisk is now available in 10 languages.

### Changed: cleanup rules
- **Rules that covered the same folders twice are merged**, so nothing is
  listed twice. There are now 119 rules instead of 122, and they
  cover the same folders.

### Fixed
- The remaining English messages in the project cleanup, the recovery banner
  and the page loader are translated.

Thanks to [@AlexZander85](https://github.com/AlexZander85) for the scanner,
Russian and cleanup rule changes.

## [1.0.3] - 2026-12-03

Fixes Uninstall & Hunt. Installed copies offer the update automatically.

### Fixed: Uninstall & Hunt
- **The uninstaller opens in front of FreeMyDisk** instead of behind it, so
  the button no longer seems to spin with nothing happening.
- **Apps installed for all users run their uninstaller as administrator.**
  Microsoft Office (Click-to-Run) failed to start without it.
- **Each step is shown live with a timer:** closing the app, starting the
  uninstaller, waiting for it, confirming the removal and scanning for
  leftovers. **Stop waiting** ends the wait at any step.
- **The share of the install folder already removed is shown**, and a warning
  appears when nothing has changed for a minute.
- When the uninstaller fails, FreeMyDisk stops waiting after 15 seconds
  instead of the full 10 minutes.
- The app is found faster when the uninstall starts.

### Improved: leftover scan
- **Leftovers kept under the vendor's folder are found**, such as
  `Microsoft\Office` for Microsoft Office.
- Publisher names are matched without suffixes such as Corporation, Inc. or
  LLC.
- **Folders the app leaves empty are offered**, such as an empty
  `ClickToRun` folder.
- **Folders shared with other installed apps of the same vendor are not
  preselected.**
- **Your own files are never offered:** templates, recent-file lists, unsaved
  documents and documents stay where they are.

### Added
- The log file starts with a line naming the version, whether the app runs as
  administrator, and the architecture.

## [1.0.2] - 2026-12-03

A safety and reliability release. Everyone should update. Installed copies
offer the update automatically.

### Changed: installation
- **FreeMyDisk now installs for all users, in Program Files.** The
  administrator helper starts only from Program Files, so no program running
  as you can swap it and gain administrator rights through a FreeMyDisk UAC
  prompt. Updating from 1.0.1 asks for administrator approval once and removes
  the old per-user copy.

### Fixed: items the Recycle Bin refuses
- **The "Trash Route Failed" dialog can always be closed** with its button, the
  X or Esc. It lists every refused item at once, with the reason for each (in
  use, needs administrator, or the Recycle Bin cannot take it), and offers
  Retry, Delete permanently or Keep all. Closing it keeps the files.
- Large Files, Duplicates, project artifacts, AI models and app leftovers now
  use the same dialog instead of reporting success.
- System folders that need administrator rights are skipped by default when
  the app is not running as administrator.
- A cleanup that left items behind shows a warning instead of a success
  message.
- Privacy cleaning says when a browser's history or cookies were left alone
  because the browser was open.

### Fixed: security
- The elevated helper returns its answer through a named pipe instead of a
  file in %TEMP%, and is started only from Program Files.
- Enabling or disabling a startup app only changes its StartupApproved flag,
  as Task Manager does. Nothing is written to HKLM\Run any more.
- Large-file and project-artifact removal accepts only paths a scan returned.
- UWP package names are validated before uninstalling.
- Cookie whitelist entries match the exact domain and its subdomains only.
- The app's own data folder is protected under every spelling of its path.
- Docker prune rejects unknown targets instead of running `system prune`.
- Google Fonts are no longer loaded at startup, so the update check is again
  the only network request.

### Fixed: data safety
- Duplicate folders are removed only when every file in them matches the kept
  copy, and every group keeps at least one copy.
- Leftover registry keys are exported to a `.reg` backup before they are
  deleted, and keys other installed apps still use are kept.
- Uninstall & scan waits for the uninstaller to finish before looking for
  leftovers.
- Compacting a WSL disk asks first, because it shuts down every WSL
  distribution and Docker Desktop.
- Staged copies left for manual review are restored or moved to the Recycle
  Bin at the next start.
- Emptying the Recycle Bin waits for any other running cleanup.
- AI models are removed through the same checked, journaled engine as every
  other cleanup.

### Fixed: other
- Cleanups report the space they really freed (leftovers, Conda, Firefox
  history).
- Failed system repairs and time syncs are reported as failures.
- Scans default to the Windows system drive instead of `C:\`.
- rustup and conda no longer flash a console window.
- Custom rules whose id is already in use are skipped.
- Pages show an error when their data cannot load.
- All dialogs close with Esc.
- The remaining English messages are translated in all 9 languages.

### Added
- The app writes a log to `%LOCALAPPDATA%\FreeMyDisk\logs\freemydisk.log`
  (rotated at 2 MB), which helps when reporting a problem.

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

[1.0.4]: https://github.com/fzihak/FreeMyDisk/releases/tag/v1.0.4
[1.0.3]: https://github.com/fzihak/FreeMyDisk/releases/tag/v1.0.3
[1.0.2]: https://github.com/fzihak/FreeMyDisk/releases/tag/v1.0.2
[1.0.1]: https://github.com/fzihak/FreeMyDisk/releases/tag/v1.0.1
[1.0.0]: https://github.com/fzihak/FreeMyDisk/releases/tag/v1.0.0
