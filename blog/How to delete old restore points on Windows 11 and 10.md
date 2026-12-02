---
title: "How to delete old restore points and limit System Restore's disk space on Windows 11 and 10"
description: "System Restore can quietly use 5–10% of your drive. Here is how to see how much space restore points use, delete all but the newest one, cap their size, and when it is safe to delete them all."
date: 2026-12-03
author: "FreeMyDisk Team"
tags: ["guide", "windows", "storage"]
keywords: ["delete restore points windows 11", "delete old restore points windows 10", "system restore taking up space", "how much space for restore points", "vssadmin resize shadowstorage", "system volume information large", "delete all but the most recent restore point", "max usage system protection"]
cover: "/blog/media/restore-points-cover.jpg"
coverAlt: "Tiles for System Volume Information, Max Usage, Disk Cleanup and vssadmin next to the headline Shrink System Restore safely"
faq:
  - q: "Is it safe to delete old restore points?"
    a: "Yes. Old restore points are only useful for undoing changes from weeks or months ago. Keep at least one recent point, so you can still undo a bad driver or update. Disk Cleanup's System Restore and Shadow Copies option deletes everything except the newest one."
  - q: "Where are restore points stored?"
    a: "In the hidden, protected System Volume Information folder at the root of each drive, as volume shadow copies. Never delete or change that folder by hand. Use System Protection, Disk Cleanup or vssadmin instead."
  - q: "How much disk space should System Restore use?"
    a: "On most PCs, 3–5% of the system drive, or around 10–15 GB, is enough for several restore points. Set it in System Protection › Configure › Max Usage. When the space is full, Windows deletes the oldest points to make room."
  - q: "How do I see how much space restore points use?"
    a: "Run vssadmin list shadowstorage in an administrator terminal. Used Shadow Copy Storage space is what restore points use now, and Maximum Shadow Copy Storage space is the limit."
  - q: "Should I turn off System Restore to save space?"
    a: "Usually not. Restore points are small insurance against a bad driver, update or app install. Lower Max Usage instead. Turn protection off only if you have another way to recover, such as a full system image backup."
  - q: "Does deleting restore points delete my files?"
    a: "No. Restore points hold copies of system files, settings and installed programs. Your documents and photos aren't in them, and deleting restore points doesn't touch the files on your drive."
---

System Restore is one of Windows' quiet safety nets. Before a driver install, a Windows update or an app install, it takes a snapshot of system files and settings, so you can undo the change if it breaks something. Those snapshots, called **restore points**, live in a hidden folder and can grow to 5–10% of your drive without you ever seeing them.

This guide shows how to see how much space restore points use, how to delete old ones while keeping the newest, how to cap their size, and when deleting all of them, or turning System Restore off, makes sense.

> **The short answer** Open Disk Cleanup, click **Clean up system files**, go to the **More Options** tab and click **Clean up** under **System Restore and Shadow Copies**. That deletes every restore point except the newest one. To stop them from growing back, open **System Protection**, click **Configure** and set **Max Usage** to about 3–5%. Don't turn System Restore off unless you have other backups.

![What each restore point option does: lower Max Usage, delete all but the newest, resize with vssadmin, delete all or turn protection off](media/restore-points-options.webp)

> **Before you start** If something on your PC is broken right now, or you just installed a driver or update you're not sure about, don't delete restore points yet. You may need the most recent one to undo it.

## How restore points use space

Restore points are stored as **volume shadow copies** in the `System Volume Information` folder at the root of each protected drive. The folder is hidden and protected, so File Explorer shows neither it nor its size.

Each drive with protection turned on has a **Max Usage** limit. When restore points fill it, Windows deletes the oldest ones to make room. So they don't grow forever, but the limit is often larger than you need, especially on a big drive.

Restore points don't contain your documents or photos. They hold system files, the registry and installed programs, which is why deleting them never touches your own files.

## See how much space restore points use

Open **Terminal (Admin)** and run:

```powershell
vssadmin list shadowstorage
```

For each drive, look at three lines:

- **Used Shadow Copy Storage space**: what restore points use right now.
- **Allocated Shadow Copy Storage space**: what Windows has reserved.
- **Maximum Shadow Copy Storage space**: the Max Usage limit.

If the command says *No items found that satisfy the query*, there are no shadow copies on any drive and System Restore uses no space.

To list the restore points themselves, run this in **Windows PowerShell** as administrator:

```powershell
Get-ComputerRestorePoint | Format-Table SequenceNumber, CreationTime, Description
```

You can also see them in the **System Restore** window, as described below.

## Open System Protection

Most of the settings in this guide are in one window:

1. Press **Win + R**, type `SystemPropertiesProtection` and press **Enter**. You can also search the Start menu for **Create a restore point**.
2. On the **System Protection** tab, the list shows each drive and whether protection is **On** or **Off**.
3. Select your system drive, usually **C:**, and click **Configure**.

## Delete all restore points except the newest

This is the best option for most people: it frees almost all the space and keeps the most recent restore point as a safety net.

1. Press **Start**, type `Disk Cleanup` and open it.
2. Choose the **C:** drive.
3. Click **Clean up system files**, and choose C: again.
4. Open the **More Options** tab.
5. Under **System Restore and Shadow Copies**, click **Clean up**, then **Delete**.

Disk Cleanup can take a minute to measure the drive first. The space is freed straight away.

## Cap the space restore points can use

Deleting old points frees space today. Lowering **Max Usage** stops it from filling up again.

1. Open **System Protection**, select **C:** and click **Configure**.
2. Move the **Max Usage** slider. **3–5%** of the drive is enough for several restore points on most PCs.
3. Click **Apply**. If the new limit is below what restore points already use, Windows deletes the oldest ones until they fit.

![Restore points: what is safe to change, what to check first and what to leave alone](media/restore-points-safety.webp)

### With vssadmin

If you prefer an exact size, run this in **Terminal (Admin)**:

```powershell
vssadmin resize shadowstorage /for=C: /on=C: /maxsize=10GB
```

`/for` is the drive being protected, `/on` is where the shadow copies are stored, and `/maxsize` accepts sizes such as `10GB` or a percentage such as `5%`. Windows deletes the oldest restore points if they no longer fit.

## Delete all restore points

If you need every byte back, for example on a nearly full drive, you can delete all restore points on a drive:

1. Open **System Protection**, select the drive and click **Configure**.
2. Click **Delete**, then **Continue**.

> **Careful** After this, there is no restore point to go back to. If a driver or update causes trouble, System Restore can't undo it. Create a fresh restore point once your PC is in a good state: click **Create** on the **System Protection** tab.

### A note on vssadmin delete shadows

You'll find `vssadmin delete shadows /for=C: /all` recommended online. It deletes every shadow copy on the drive, not only restore points. Some backup tools also use shadow copies, and Windows' older **Backup and Restore** feature keeps earlier system image versions that way. Use the System Protection window instead, so only restore points are removed.

## Should you turn System Restore off?

On the **Configure** screen, **Disable system protection** stops new restore points and deletes the existing ones. It frees all the space, but it removes a useful safety net, and Windows Update and many driver installers rely on it to create a point before they make changes.

Turn it off only if you have another way to recover your system, such as a full system image backup you test regularly. For everyone else, a small **Max Usage** is the better trade-off.

On some new PCs, System Protection is **Off** by default. If you want restore points, turn it on for **C:** with **Turn on system protection** and a Max Usage of 3–5%.

## Restore points on other drives

System Protection can be on for data drives too, for example `D:`. Restore points there use that drive's space, and usually aren't needed, because System Restore mainly protects Windows itself. Check the list on the **System Protection** tab, and for drives that hold only your files, consider turning protection off and using a real backup instead.

## What not to delete

| Item | Why |
| --- | --- |
| `System Volume Information` | Holds restore points, shadow copies and indexing data. Changing it by hand can break System Restore, backups and search |
| The newest restore point | It is how you undo a bad driver or update |
| A restore point while something is broken | You may need it to fix the problem |
| Shadow copies used by backup software | Removing them with `vssadmin delete shadows` can break those backups |

## Where FreeMyDisk fits in

[FreeMyDisk](https://github.com/fzihak/FreeMyDisk) is a free, open-source disk cleaner for Windows 10 and 11. It doesn't delete restore points or change System Restore's settings. The Windows tools in this guide are the right place for that, because they know which shadow copies belong to System Restore.

What FreeMyDisk does is the rest of the cleanup: Windows temporary files and update leftovers, crash dumps, and caches from browsers, apps, games, developer tools and AI apps, each with a risk label, sent to the **Recycle Bin first**. It has **no telemetry, no ads and no account**.

For the other big system files, see our guides to [hiberfil.sys and pagefile.sys](/blog/hiberfil-sys-and-pagefile-sys-explained), [the WinSxS folder](/blog/what-is-the-winsxs-folder-and-how-to-shrink-it-safely) and [Windows.old](/blog/how-to-delete-the-windows-old-folder).

## Summary

- Restore points live in the hidden `System Volume Information` folder and often use 5–10% of the drive.
- See their size with `vssadmin list shadowstorage` in an administrator terminal.
- Delete all but the newest with Disk Cleanup › **Clean up system files** › **More Options** › **System Restore and Shadow Copies**.
- Cap them with **System Protection › Configure › Max Usage** at 3–5%, or `vssadmin resize shadowstorage`.
- Keep System Restore on and keep one recent restore point. Never touch `System Volume Information` by hand.
