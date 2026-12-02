---
title: "How to free up disk space used by Android Studio, Gradle and the Android emulator"
description: "Android Studio can take 30–100 GB on a Windows PC once you count the SDK, emulators, Gradle caches and old IDE versions. Here is where that space goes, what is safe to delete, the right tool for each part, and how to move it all off C:."
date: 2026-12-02
author: "FreeMyDisk Team"
tags: ["guide", "developers", "windows"]
keywords: ["android studio taking too much space", "clear gradle cache windows", "delete .gradle folder", "android emulator taking too much space", "android sdk folder size", "is it safe to delete .gradle folder", "move android sdk to another drive", "gradle user home windows"]
cover: "/blog/media/android-studio-cover.jpg"
coverAlt: "A treemap of Android Studio disk use split into SDK system images, emulators, Gradle caches, old IDE versions and project builds"
faq:
  - q: "Why is Android Studio taking so much space?"
    a: "The IDE itself is only a few gigabytes. The space goes to the Android SDK, especially emulator system images, to the emulators you created (AVDs), to Gradle's dependency caches and old Gradle versions, to caches left by older Android Studio versions, and to build folders in your projects."
  - q: "Is it safe to delete the .gradle folder?"
    a: "The caches inside it are safe to delete: stop Gradle first, then empty %USERPROFILE%\\.gradle\\caches. The next build downloads its dependencies again, so it is slower and needs the internet. Keep gradle.properties and init.d, because they can hold your settings and signing configuration."
  - q: "How do I clear the Gradle cache on Windows?"
    a: "Close Android Studio, run gradlew --stop in a project to stop the Gradle daemons, then delete the contents of %USERPROFILE%\\.gradle\\caches. You can also delete old Gradle versions from %USERPROFILE%\\.gradle\\wrapper\\dists that none of your projects use."
  - q: "How do I delete an Android emulator?"
    a: "Open Device Manager in Android Studio, click the three-dot menu next to the virtual device and choose Delete. To keep the emulator but get most of its space back, choose Wipe Data instead, which resets it to a fresh state."
  - q: "Can I move the Android SDK to another drive?"
    a: "Yes. Move the Sdk folder, then point Android Studio to the new location in Settings › Languages & Frameworks › Android SDK. Update ANDROID_HOME if you set it. Emulators can be moved by setting ANDROID_AVD_HOME, and Gradle's caches by setting GRADLE_USER_HOME."
  - q: "Does Invalidate Caches free disk space?"
    a: "A little. File › Invalidate Caches clears the current IDE's indexes and caches, which Android Studio rebuilds when it restarts. It doesn't touch the SDK, emulators or Gradle, which is where most of the space is."
---

Android Studio itself is only a few gigabytes. Everything around it is not. Once you count the Android SDK, a couple of emulators, Gradle's caches and the leftovers of every Android Studio version you upgraded from, it is common to find **30–100 GB** used on the C: drive of a Windows PC.

This guide shows where that space goes, how to measure each part, which parts are safe to delete and which tool removes each one cleanly. It is written for Windows 10 and 11 with a current Android Studio.

> **The short answer** The biggest wins are usually **emulator system images and AVDs** (remove them in SDK Manager and Device Manager), **Gradle's caches** (`%USERPROFILE%\.gradle\caches`, safe to empty with Gradle stopped), **old Gradle versions** in `.gradle\wrapper\dists`, and **folders from old Android Studio versions**. Keep your keystores, `gradle.properties` and the SDK packages your projects build with.

![Where Android Studio uses disk space on Windows and how to shrink each part](media/android-studio-space-map.webp)

> **Before you start** Close Android Studio and every running emulator. Then run `gradlew --stop` in any project folder, so no Gradle daemon is holding files open. If you sign apps for release, make sure your release keystore is backed up somewhere other than this PC.

## Find out where the space goes

Run this in PowerShell to see how big each part is on your PC:

```powershell
$paths = @(
  "$env:LOCALAPPDATA\Android\Sdk\system-images",
  "$env:LOCALAPPDATA\Android\Sdk\ndk",
  "$env:LOCALAPPDATA\Android\Sdk",
  "$env:USERPROFILE\.android\avd",
  "$env:USERPROFILE\.gradle\caches",
  "$env:USERPROFILE\.gradle\wrapper\dists",
  "$env:USERPROFILE\.gradle"
)
foreach ($p in $paths) {
  if (Test-Path $p) {
    $gb = (Get-ChildItem $p -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum / 1GB
    "{0,8:N2} GB  {1}" -f $gb, $p
  }
}
Get-ChildItem "$env:LOCALAPPDATA\Google", "$env:APPDATA\Google" -Directory -Filter "AndroidStudio*" -ErrorAction SilentlyContinue |
  Select-Object FullName, LastWriteTime
```

The `Sdk` and `.gradle` lines are totals that include the lines above them. The last command lists the settings and cache folders of every Android Studio version that has run on this PC.

These are the default locations. If you installed the SDK somewhere else, Android Studio shows the path in **Settings › Languages & Frameworks › Android SDK**.

## Emulators and system images

On most PCs, this is where most of the space goes.

### System images

Every emulator runs on a **system image**: a full copy of Android for one API level, one ABI and one flavour, such as *Google APIs* or *Google Play*. Each is often over 1 GB on disk, and it is easy to collect a dozen while testing different Android versions.

To remove the ones you don't use:

1. Open **Settings › Languages & Frameworks › Android SDK**, or **Tools › SDK Manager**.
2. On the **SDK Platforms** tab, tick **Show Package Details** at the bottom right.
3. Untick the system images you no longer need. Keep the ones your emulators use.
4. Click **Apply** and confirm.

> **Careful** An emulator stops working if you remove the system image it was created with. Check each emulator's API level in Device Manager before you remove images.

### Emulators (AVDs)

Each emulator you create, called an **Android Virtual Device** or AVD, lives in `%USERPROFILE%\.android\avd` and grows as you install apps on it and save snapshots. A few GB per emulator is normal, and some reach 10 GB or more.

In Android Studio, open **Device Manager**, then click the three-dot menu next to an emulator:

- **Wipe Data** resets the emulator to a fresh state. It keeps the emulator but deletes the apps, data and snapshots inside it, which is usually most of its size.
- **Delete** removes the emulator completely.

Don't delete `.avd` folders by hand while Android Studio knows about them, because Device Manager then shows broken entries. Use Device Manager instead.

### Quick Boot snapshots

By default, the emulator saves a snapshot of its running state when you close it, so the next start is fast. Each snapshot can be as large as the emulator's memory. If you don't need fast starts, open the emulator's settings in Device Manager and set **Boot option** to **Cold Boot**. You can delete individual snapshots in the running emulator under **Extended controls › Snapshots**.

## The rest of the Android SDK

On the **SDK Tools** tab of SDK Manager, tick **Show Package Details** again. Look for:

- **NDK (Side by side)**: every NDK version is installed next to the others, and each takes a few gigabytes. Keep only the versions your projects use. Projects that set `ndkVersion` in their build file need exactly that version.
- **Android SDK Build-Tools**: old versions are small but add up. Keep the versions your projects use.
- **CMake**: like the NDK, several versions can sit side by side.

Leave **Android SDK Platform-Tools** (`adb`) and the **Android Emulator** installed if you use them.

If you prefer the command line, the SDK's own `sdkmanager` tool lists and removes packages. It is in the SDK under `cmdline-tools\latest\bin` when you have installed the command-line tools:

```powershell
sdkmanager --list_installed
sdkmanager --uninstall "system-images;android-30;google_apis;x86_64"
```

## Gradle's caches

Gradle keeps everything it downloads and builds in `%USERPROFILE%\.gradle`, shared by every project on your PC. Over a few years of updates, this folder often grows past 10 GB.

| Folder | What it holds | Safe to delete? |
| --- | --- | --- |
| `.gradle\caches` | Downloaded dependencies, transformed libraries and the build cache | Yes, with Gradle stopped. The next build downloads what it needs again |
| `.gradle\wrapper\dists` | A full copy of each Gradle version your projects have used | Yes, for versions no project uses any more |
| `.gradle\daemon` | Gradle daemon logs and state | Yes, with Gradle stopped |
| `.gradle\jdks` | JDKs Gradle downloaded for toolchains | Check first. Gradle downloads them again only if auto-download is turned on |
| `.gradle\gradle.properties` and `.gradle\init.d` | Your settings, and sometimes signing passwords | **No** |

Gradle removes some cache entries it hasn't used for a while on its own, but only while a recent Gradle version runs. Caches and distributions from Gradle versions you stopped using usually stay behind.

### Clear the Gradle cache

1. Close Android Studio.
2. Open a terminal in any Android project and stop every Gradle daemon:

   ```powershell
   .\gradlew --stop
   ```

3. Empty the caches folder:

   ```powershell
   Remove-Item "$env:USERPROFILE\.gradle\caches\*" -Recurse -Force
   ```

> **Careful** `Remove-Item` deletes permanently and bypasses the Recycle Bin. Copy the path exactly, so the command only empties `caches`. If it reports files in use, a Gradle or Kotlin daemon is still running: end the `java.exe` processes in Task Manager, or restart the PC, and run it again.

The next build of each project takes longer and needs an internet connection, because Gradle downloads its dependencies again. Builds in offline mode fail until that has happened.

### Remove old Gradle versions

Each folder in `.gradle\wrapper\dists`, such as `gradle-7.5-bin` or `gradle-8.7-all`, is one Gradle version, often a few hundred MB. To see which version a project uses, open its `gradle\wrapper\gradle-wrapper.properties` and look at `distributionUrl`. Delete the folders of versions none of your projects use. If you are wrong, the wrapper simply downloads that version again.

## Old Android Studio versions

Every Android Studio version keeps its own folders:

- `%LOCALAPPDATA%\Google\AndroidStudio<version>` holds caches, indexes and logs, often 1–3 GB.
- `%APPDATA%\Google\AndroidStudio<version>` holds settings and plugins, usually much smaller.

When you upgrade, Android Studio imports your settings into a new folder and leaves the old ones behind. Once the new version runs well, delete the folders of the versions you upgraded from. Never delete the folder of the version you are running. Recent versions may also offer to remove old folders themselves when they notice them.

For the version you use, **File › Invalidate Caches** clears its indexes and caches. It frees some space, but its main job is to fix a confused IDE.

If you also installed older Android Studio versions side by side, uninstall the ones you don't use in **Settings › Apps › Installed apps**.

## Project build folders

Every Android project you build has a `build` folder at the root and in each module, such as `app\build`, plus a project-level `.gradle` folder and, for projects with native code, a `.cxx` folder. Together they easily reach 1 GB per project. React Native projects also have a `node_modules` folder: see [clearing the npm, pnpm and Yarn cache](/blog/how-to-clear-the-npm-pnpm-and-yarn-cache-on-windows).

- In a project you are working on, use **Build › Clean Project**, or `.\gradlew clean` in a terminal.
- In projects you finished months ago, you can delete those folders. They are rebuilt by the next build.

Never delete the `gradle\wrapper` folder of a project (with `gradle-wrapper.jar` and `gradle-wrapper.properties`). It is part of the source code, not a build output.

## Move it all off C:

If C: is small, moving these folders to a second drive is often better than cleaning them every few weeks.

| What | How to move it |
| --- | --- |
| Android SDK | Close Android Studio, move the `Sdk` folder, then set the new path in **Settings › Languages & Frameworks › Android SDK**. Update `ANDROID_HOME` if you set it |
| Emulators | Move the contents of `%USERPROFILE%\.android\avd` and set the user environment variable `ANDROID_AVD_HOME` to the new folder. Each emulator's `<name>.ini` file stores the full path to its `.avd` folder, so update its `path=` line too |
| Gradle caches | Set the user environment variable `GRADLE_USER_HOME`, for example to `D:\gradle-home`, or set **Gradle user home** in **Settings › Build, Execution, Deployment › Build Tools › Gradle** |
| Projects | Clone new projects to the other drive. Their build folders follow them |

After you change an environment variable, sign out and in again, or at least restart Android Studio and every terminal, so they see the new value. Keep the SDK and emulators on an SSD, because a slow drive makes emulators painfully slow.

## What not to delete

![Android Studio disk space: what is safe to clear, what to check first and what to leave alone](media/android-studio-safety.webp)

| Item | Why |
| --- | --- |
| Your release keystores (`.jks` or `.keystore`) | Without them you can't publish updates to an app you already released, unless you use Play App Signing and request a reset |
| `%USERPROFILE%\.android\debug.keystore` | Android Studio creates a new one, but your debug signature changes, which breaks API keys registered for the old one, such as Maps or Firebase keys |
| `.gradle\gradle.properties` and `.gradle\init.d` | They hold your Gradle settings and sometimes signing passwords |
| Platform-Tools and the SDK platform you build with | Your projects can't build or deploy without them |
| `gradle\wrapper` inside a project | It is part of the project's source code |

## Clean Android and Gradle caches with FreeMyDisk

[FreeMyDisk](https://github.com/fzihak/FreeMyDisk) is a free, open-source disk cleaner for Windows 10 and 11, built with developers in mind.

- A **Gradle Build Cache** rule shows the size of `%USERPROFILE%\.gradle\caches` and can empty it, labelled **safe** because Gradle downloads everything again.
- An **Android SDK & Emulator Caches** rule covers the `.android` cache folders, emulator `cache.img` files and the SDK's temporary download folder. It is labelled **moderate**, so read what it selects before you clean.
- **Developer Projects** in Deep Cleanup finds the `build`, `app\build`, `.gradle` and `.cxx` folders of Gradle and Android projects across your drives, shows how long since you last touched each project, and can select only **dormant** projects for you.
- Everything goes to the **Recycle Bin first**, with a **crash-safe journal**, so you can undo a cleanup.
- **No telemetry, no ads and no account.**

FreeMyDisk doesn't remove system images, emulators, old Gradle versions or old Android Studio folders. Use SDK Manager, Device Manager and the steps above for those.

## Summary

- Android Studio's space is mostly **system images, emulators, Gradle caches, old Gradle versions and old IDE folders**, not the IDE itself.
- Remove system images and emulators with **SDK Manager** and **Device Manager**, not by deleting folders.
- Stop Gradle with `gradlew --stop`, then empty `%USERPROFILE%\.gradle\caches` and delete Gradle versions no project uses.
- Delete the `AndroidStudio<version>` folders of versions you upgraded from, and the build folders of finished projects.
- Keep your keystores, `gradle.properties` and the SDK packages you build with. If C: is small, move the SDK, emulators and Gradle home to another drive instead.
