---
title: "How to delete temporary files on Windows 11 and 10 safely"
description: "Temporary files pile up in two Temp folders and a dozen other places on Windows. Here is what temp files are, where they live, four safe ways to delete them, the one checkbox to watch out for, and the folders you should never empty."
date: 2026-12-03
author: "FreeMyDisk Team"
tags: ["guide", "windows", "storage"]
keywords: ["delete temp files windows 11", "how to clear temp files windows 10", "is it safe to delete temp files", "%temp% folder", "windows temp folder", "c windows temp safe to delete", "delete temporary files command", "temp files taking up space"]
cover: "/blog/media/temp-files-cover.jpg"
coverAlt: "Tiles for %TEMP%, C:\\Windows\\Temp, Settings, Disk Cleanup, files in use and Prefetch next to the headline Delete temp files on Windows safely"
faq:
  - q: "Is it safe to delete temporary files on Windows?"
    a: "Yes. Temporary files are meant to be deleted, and Windows itself removes them with Storage Sense and Disk Cleanup. Files that a running app still needs are in use, and Windows skips them. Restart first and close your apps, so fewer files are locked."
  - q: "Where are temporary files stored on Windows?"
    a: "Your own apps use %TEMP%, which is C:\\Users\\YourName\\AppData\\Local\\Temp. Windows and services use C:\\Windows\\Temp. Press Win + R and type %temp% to open the first one."
  - q: "Why can't I delete some temp files?"
    a: "Because a running app, installer or Windows service has them open. Click Skip for those files. Restart the PC and try again before you open any apps, and most of them will delete."
  - q: "Should I delete the Prefetch folder?"
    a: "No. Prefetch helps Windows start apps faster, and Windows keeps its size in check on its own. Deleting it frees very little space and makes the next starts slower while Windows rebuilds it."
  - q: "How often should I delete temp files?"
    a: "There is no need to do it by hand on a schedule. Turn on Storage Sense and let it delete temporary files that apps aren't using. Clean by hand when the drive is low on space or an installer fails."
  - q: "Does deleting temp files speed up my PC?"
    a: "Rarely by much. It frees disk space, and it can fix an installer or app that trips over old temporary files. A PC that is slow for other reasons won't become fast because the Temp folder is empty."
---

Every installer, update and app on your PC writes temporary files: unpacked setup files, half-finished downloads, logs and scratch data. Apps are supposed to delete them when they finish. Many don't, and on a PC that has been running for a year or two, the Temp folders often hold several gigabytes of files nobody needs.

This guide shows where temporary files live on Windows 11 and 10, four safe ways to delete them, the checkbox that can delete your own files by mistake, and the folders that look like junk but must stay.

> **The short answer** Temporary files are **safe to delete**. The easiest way is **Settings › System › Storage › Temporary files**: tick **Temporary files**, untick **Downloads**, and click **Remove files**. To do it by hand, press **Win + R**, type `%temp%`, select everything and delete it, skipping files that are in use. Never empty `C:\Windows\Prefetch` or `C:\Windows\Installer`.

![Where temporary files live on Windows and the cleanest way to clear each one](media/temp-files-locations.webp)

> **Before you start** Restart your PC and close your apps. Finish any installer or Windows Update that is still running, because they keep their files in the Temp folders until they are done.

## What temporary files are

A temporary file is a file an app needs only for a moment: a setup package it unpacks before installing, a document it saves while you edit, a download it hasn't finished, or a log it writes while it works. When the app is done, the file should be deleted.

In practice, files are left behind when:

- an installer or update fails, or is cancelled halfway,
- an app crashes before it can clean up,
- an app simply never deletes what it writes.

Leftovers from big installers, such as Office, games, graphics drivers or Visual Studio, can be hundreds of megabytes each.

## Where temporary files live

| Folder | Who uses it | How to open it |
| --- | --- | --- |
| `%LOCALAPPDATA%\Temp` | Your apps, installers you run, browsers | **Win + R**, then `%temp%` |
| `C:\Windows\Temp` | Windows, services and installers that run as administrator | **Win + R**, then `C:\Windows\Temp` (needs admin rights) |

`%TEMP%` and `%TMP%` are environment variables that point to the first folder, usually `C:\Users\YourName\AppData\Local\Temp`. Each user on the PC has their own.

Windows' **Temporary files** category in Settings is wider than these two folders. It also covers update leftovers, the DirectX Shader Cache, thumbnails, error reports and more, which is why it often shows a much bigger number.

To see how big the two Temp folders are, run this in PowerShell:

```powershell
foreach ($p in "$env:TEMP", "$env:WINDIR\Temp") {
  $gb = (Get-ChildItem $p -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum / 1GB
  "{0,8:N2} GB  {1}" -f $gb, $p
}
```

The size of `C:\Windows\Temp` is only complete when PowerShell runs as administrator.

## Method 1: Settings (easiest)

1. Open **Settings › System › Storage**.
2. Click **Temporary files**. Windows takes a moment to measure each category.
3. Tick **Temporary files**, and any other categories you want to clear.
4. Click **Remove files**.

> **Careful** The list in Settings can include **Downloads**, which is your own Downloads folder, not a temporary folder. If you tick it, every file in Downloads is deleted. Untick it unless you have checked what is in there. Also check **Recycle Bin** before you tick it, because emptied files can't be restored from there.

Our guide to [what is safe to delete in Disk Cleanup](/blog/what-is-safe-to-delete-in-disk-cleanup) explains the other categories you see in this list, because Settings and Disk Cleanup use the same ones.

## Method 2: Disk Cleanup

Disk Cleanup is the classic tool, and it still works on Windows 11:

1. Press **Start**, type `Disk Cleanup` and open it.
2. Choose the **C:** drive.
3. Click **Clean up system files** and choose C: again. This adds the system categories and lets Disk Cleanup clear `C:\Windows\Temp`.
4. Tick **Temporary files**, and any others you want.
5. Click **OK**, then **Delete Files**.

Disk Cleanup only removes temporary files that haven't been changed for about a week. That is deliberate: newer files may belong to something that is still running. If you need the newer ones gone too, use Method 3 after a restart.

## Method 3: Empty the Temp folder by hand

This removes everything that isn't in use, however new it is.

1. Close your apps, or restart the PC first.
2. Press **Win + R**, type `%temp%` and press **Enter**.
3. Press **Ctrl + A** to select everything, then **Shift + Delete** to delete it permanently, or **Delete** to send it to the Recycle Bin.
4. When Windows says a file or folder is in use, tick **Do this for all current items** and click **Skip**.

Files you skip belong to apps that are running right now. Leave them. They will usually be deletable after the next restart.

For `C:\Windows\Temp`, do the same with administrator rights, or let Disk Cleanup handle it with **Clean up system files**.

## Method 4: PowerShell

If you prefer one command, this deletes everything in your own Temp folder that is older than a day, and skips files in use:

```powershell
Get-ChildItem $env:TEMP -Force -ErrorAction SilentlyContinue |
  Where-Object { $_.LastWriteTime -lt (Get-Date).AddDays(-1) } |
  Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
```

> **Careful** `Remove-Item` deletes permanently and bypasses the Recycle Bin. That is fine for temporary files, but check that `$env:TEMP` points to a Temp folder first: run `$env:TEMP` on its own and read the path.

The one-day limit protects files that an installer or update is using right now. Remove the `Where-Object` line to delete everything that isn't locked.

## Let Windows do it automatically

You don't have to remember to do this. **Storage Sense** cleans up temporary system and app files, on a schedule or when the drive runs low.

Open **Settings › System › Storage**, turn on **Storage Sense**, then open it and make sure **Cleanup of temporary files** is ticked. Turn on **Automatic User content cleanup** too if you want it to run on a schedule. Our [Storage Sense guide](/blog/how-to-set-up-storage-sense-on-windows-11-and-10) walks through every setting, including the ones that touch your Downloads folder.

## When the Temp folder keeps growing back

If the Temp folder is full of gigabytes again a few days after you emptied it, one app is writing to it over and over. Sort the folder by **Size** or **Date modified** in File Explorer and look at the names:

- **Folders with random names full of `.msi` or `.cab` files** usually come from an installer or updater that keeps failing. Fix or reinstall that app.
- **Large `.log` or `.etl` files** come from an app or driver with logging turned on.
- **Files that start with the name of an app** tell you which app to look at.

Our guide to [why the C: drive keeps filling up](/blog/why-does-my-c-drive-keep-filling-up) covers this and eleven other causes.

## What not to delete

![Temporary files: what is safe to clear, what to check first and what to leave alone](media/temp-files-safety.webp)

| Folder | Why |
| --- | --- |
| `C:\Windows\Prefetch` | Helps apps start faster. Windows limits its size, and deleting it only slows the next starts |
| `C:\Windows\Installer` | Holds the installers that apps need to repair, update and uninstall themselves |
| `C:\Windows\WinSxS` | The component store. Shrink it only with Windows' own tools, as our [WinSxS guide](/blog/what-is-the-winsxs-folder-and-how-to-shrink-it-safely) explains |
| `C:\Windows\SoftwareDistribution` | Windows Update's working folder. Clear it only with the steps in our [Windows Update cache guide](/blog/how-to-clear-the-windows-update-cache-safely) |
| The Temp folders themselves | Empty them, but keep the folders. Apps expect them to exist |

## Delete temp files with FreeMyDisk

[FreeMyDisk](https://github.com/fzihak/FreeMyDisk) is a free, open-source disk cleaner for Windows 10 and 11.

- Its **Windows User Temporary Files** rule covers `%LOCALAPPDATA%\Temp`. Like Disk Cleanup, it only removes items that haven't been touched for seven days, because newer ones may belong to a running installer.
- Clean Now on the **Dashboard** keeps files changed in the last 24 hours, and skips files that are in use.
- A separate rule removes abandoned browser downloads (`.crdownload`, `.part`) from your Downloads folder, without touching finished files.
- The **Optimizer** can turn on Windows' own Storage Sense for you.
- **No telemetry, no ads and no account.**

FreeMyDisk doesn't clean `C:\Windows\Temp`. Use Disk Cleanup's **Clean up system files** for that folder.

## Summary

- Temporary files are meant to be deleted. Doing so is **safe**, and files that are still in use are skipped.
- **Settings › System › Storage › Temporary files** is the easiest way. Untick **Downloads** unless you mean it.
- Press **Win + R** and type `%temp%` to empty your own Temp folder by hand. Use Disk Cleanup's **Clean up system files** for `C:\Windows\Temp`.
- Turn on **Storage Sense** so it happens automatically.
- Never empty `Prefetch`, `Installer` or `WinSxS` by hand.
