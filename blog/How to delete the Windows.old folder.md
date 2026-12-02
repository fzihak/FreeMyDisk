---
title: "How to delete the Windows.old folder on Windows 11 and 10"
description: "After an upgrade, Windows keeps your previous installation in C:\\Windows.old, often 15–30 GB. Here is what is inside it, how long Windows keeps it, how to get your files out first, and the safe ways to delete it."
date: 2026-12-03
author: "FreeMyDisk Team"
tags: ["guide", "windows", "storage"]
keywords: ["delete windows.old", "can i delete windows.old", "windows.old folder windows 11", "remove previous windows installation", "windows.old won't delete", "how to delete windows.old folder windows 10", "recover files from windows.old", "previous windows installations disk cleanup"]
cover: "/blog/media/windows-old-cover.jpg"
coverAlt: "Tiles for the size, origin, automatic removal and rollback of Windows.old next to the headline Delete Windows.old the safe way"
faq:
  - q: "Is it safe to delete Windows.old?"
    a: "Yes, once the new version of Windows works well and you have copied any files you need from it. Windows.old only holds your previous installation. Deleting it removes the option to go back to that version, nothing else."
  - q: "Will Windows delete Windows.old by itself?"
    a: "Yes. Windows removes it automatically about 10 days after the upgrade, when the option to go back expires. If you need the space sooner, delete it with Settings or Disk Cleanup."
  - q: "Why can't I delete Windows.old in File Explorer?"
    a: "Because its files belong to the system and to TrustedInstaller, not to your account, so Explorer is refused. Use Settings › System › Storage › Temporary files › Previous Windows installation(s), or Disk Cleanup's Clean up system files, which have the rights to remove it."
  - q: "Can I get my files back from Windows.old?"
    a: "Usually, as long as the folder still exists. Open C:\\Windows.old\\Users\\YourName and copy what you need from Desktop, Documents, Pictures or Downloads to your current user folder."
  - q: "What happens if I delete Windows.old?"
    a: "You get its space back, typically 15–30 GB, and Settings › System › Recovery › Go back no longer works. Your current Windows, apps and files are not affected."
  - q: "How do I keep Windows.old for longer than 10 days?"
    a: "Run DISM /Online /Set-OSUninstallWindow /Value:30 in an administrator terminal to keep it for 30 days, up to a maximum of 60. Run it soon after the upgrade, before the 10 days are over."
---

You upgraded Windows, or installed a big feature update, and suddenly C: has 20 GB less free space. The reason is a folder called `C:\Windows.old`: a complete copy of your previous Windows installation, kept so you can go back if the new version gives you trouble.

This guide explains what is inside `Windows.old`, how long Windows keeps it, how to rescue files from it, and the safe ways to delete it on Windows 11 and 10, including what to do when it refuses to go.

> **The short answer** `Windows.old` is **safe to delete** once the new Windows works well and you have copied any files you need from `C:\Windows.old\Users`. Open **Settings › System › Storage › Temporary files**, tick **Previous Windows installation(s)** and click **Remove files**. Windows also deletes it by itself about 10 days after the upgrade. After it is gone, you can't roll back to the previous version.

![The four ways to remove Windows.old: wait, Settings, Disk Cleanup or the command line](media/windows-old-ways.webp)

> **Before you start** Check `C:\Windows.old\Users` for files you still need, especially if you did a clean install or a reset. Copy them out first. Once the folder is deleted, they are gone for good.

## What Windows.old is

When Windows installs a new version over the old one, it moves the previous installation into `C:\Windows.old` instead of deleting it. That happens when you:

- upgrade from Windows 10 to Windows 11,
- install a yearly feature update, such as moving to a new version of Windows 11,
- reset or reinstall Windows while keeping your files.

Inside you'll find the old `Windows`, `Program Files` and `Users` folders. Settings uses this copy for **System › Recovery › Go back**, which restores the previous version.

It is usually **15–30 GB**, and more if the old installation was large. Monthly updates don't create it, only version upgrades and reinstalls.

## How long Windows keeps it

Windows gives you **10 days** to go back. After that, a scheduled Windows task deletes `Windows.old` automatically.

If you want more time to test the new version, you can extend the window to as many as 60 days. Open **Terminal (Admin)** soon after the upgrade and run:

```powershell
DISM /Online /Get-OSUninstallWindow
DISM /Online /Set-OSUninstallWindow /Value:30
```

The first command shows how many days you have. The second sets it to 30. This only works while the rollback files still exist.

## Get your files out first

After a normal upgrade, your files are already in your current user folder, and `Windows.old\Users` holds little of value. After a **clean install or reset**, it can be the only remaining copy of your old Desktop, Documents and Pictures.

![Before deleting Windows.old: check the Users folder, decide whether you still need to go back, then delete it](media/windows-old-check.webp)

1. Open File Explorer and go to `C:\Windows.old\Users`.
2. Open the folder with your old user name. If Windows asks for permission, click **Continue**.
3. Look in **Desktop**, **Documents**, **Pictures**, **Videos**, **Music** and **Downloads**.
4. Copy anything you need to the same folders of your current account.

Also think about apps that kept data in their install folder, under `Windows.old\Program Files` or `Windows.old\ProgramData`, such as old games' save files or a local database.

## Method 1: Settings

On **Windows 11**:

1. Open **Settings › System › Storage**.
2. Click **Temporary files** and wait while Windows measures each category.
3. Tick **Previous Windows installation(s)**. Untick anything you don't want removed, especially **Downloads**.
4. Click **Remove files** and confirm.

On **Windows 10**, open **Settings › System › Storage**, click **Temporary files** (or **Free up space now** on older versions), and tick **Previous version of Windows** or **Previous Windows installation(s)**.

If the option is missing, Windows has already removed the folder, or the leftover folder is no longer registered as a previous installation. Try Disk Cleanup next.

## Method 2: Disk Cleanup

1. Press **Start**, type `Disk Cleanup` and open it.
2. Choose the **C:** drive.
3. Click **Clean up system files**, and choose C: again.
4. Tick **Previous Windows installation(s)**.
5. Click **OK**, then **Delete Files**, and confirm the warning.

It can take several minutes, because the folder holds hundreds of thousands of files.

While you are there, two related options are also safe after an upgrade that works:

- **Temporary Windows installation files** are setup files left in `C:\$WINDOWS.~BT` and similar folders.
- **Windows upgrade log files** are the logs of the upgrade itself. Keep them only if the upgrade failed and you are troubleshooting it.

Our guide to [what is safe to delete in Disk Cleanup](/blog/what-is-safe-to-delete-in-disk-cleanup) covers every other option in that list.

## Method 3: When Windows.old won't delete

Sometimes a `Windows.old` folder stays behind, for example after a failed upgrade, or a folder renamed to `Windows.old.000`, and Settings and Disk Cleanup don't offer to remove it. Its files belong to the system, so File Explorer can't delete them either.

> **Careful** Use these commands only on a folder named `Windows.old`, and type the path exactly. Taking ownership of the wrong folder, such as `C:\Windows`, can make Windows unbootable. Copy your files out first: this deletes permanently, with no Recycle Bin.

Open **Command Prompt as administrator** (not PowerShell) and run these three commands one at a time:

```bat
takeown /F "C:\Windows.old" /A /R /D Y
icacls "C:\Windows.old" /grant *S-1-5-32-544:F /T /C /Q
rd /S /Q "C:\Windows.old"
```

- `takeown` makes the Administrators group the owner of every file. `/D Y` answers "yes" to its prompts on English Windows. On other languages, use the first letter of that language's "yes".
- `icacls` gives the Administrators group full control. `*S-1-5-32-544` is the Administrators group in every language.
- `rd` deletes the folder and everything in it.

If a few files still refuse, restart the PC and run `rd` again.

## What you lose

Deleting `Windows.old` removes exactly one thing: the ability to roll back to the previous version of Windows from **Settings › System › Recovery**. Your current Windows, apps, settings and files are not touched.

If you later need the older version, the only way back is a clean install from installation media, so make sure the new version runs your important apps and devices first.

## Delete Windows.old and the rest of the upgrade leftovers

[FreeMyDisk](https://github.com/fzihak/FreeMyDisk) is a free, open-source disk cleaner for Windows 10 and 11. It doesn't delete `Windows.old`: Windows' own tools above are the right way to remove a previous installation.

Where it helps is what comes next. An upgrade is a good moment for a wider cleanup:

- The **Space Visualizer** shows `Windows.old` and every other large folder on the drive as a treemap, so you can see what is really using the space.
- **Deep Cleanup** covers temporary files, update leftovers, crash dumps and caches from browsers, apps and developer tools, each with a risk label.
- Its removals go to the **Recycle Bin first**, with a crash-safe journal.
- **No telemetry, no ads and no account.**

## Summary

- `Windows.old` is your previous Windows installation, kept for **10 days** so you can go back. It is usually 15–30 GB.
- Check `C:\Windows.old\Users` and copy out anything you still need, especially after a clean install or reset.
- Delete it with **Settings › System › Storage › Temporary files › Previous Windows installation(s)**, or Disk Cleanup's **Clean up system files**.
- Use `takeown`, `icacls` and `rd` only for a leftover folder that Windows' tools won't remove.
- After it is gone, **Go back** no longer works. Nothing else changes.
