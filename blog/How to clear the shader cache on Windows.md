---
title: "How to clear the shader cache on Windows: DirectX, NVIDIA, AMD, Intel and Steam"
description: "Games and graphics drivers keep compiled shaders on your C: drive, and the cache can grow to several gigabytes. Here is what the DirectX, NVIDIA, AMD, Intel and Steam shader caches are, where they live, when clearing them helps, and how to do it safely."
date: 2026-12-02
author: "FreeMyDisk Team"
tags: ["guide", "gaming", "windows"]
keywords: ["clear shader cache windows 11", "delete directx shader cache", "nvidia dxcache", "is it safe to delete shader cache", "amd reset shader cache", "steam shader cache delete", "d3dscache folder", "shader cache size nvidia"]
cover: "/blog/media/shader-cache-cover.jpg"
coverAlt: "Tiles for the DirectX, NVIDIA, AMD, Intel and Steam shader cache folders next to the headline Clear the shader cache on Windows"
faq:
  - q: "Is it safe to delete the shader cache?"
    a: "Yes. A shader cache only holds compiled copies of graphics shaders that the driver or game can build again. Deleting it doesn't touch your games, saves or settings. The only cost is longer loading and some stutter the first time you play each game afterwards."
  - q: "Where is the DirectX shader cache on Windows?"
    a: "Windows keeps it in %LOCALAPPDATA%\\D3DSCache. NVIDIA drivers add their own cache in %LOCALAPPDATA%\\NVIDIA\\DXCache and GLCache, and AMD drivers in %LOCALAPPDATA%\\AMD\\DxCache and the folders next to it."
  - q: "Will clearing the shader cache increase FPS?"
    a: "No. A healthy shader cache makes games load and run more smoothly, so clearing it usually makes the next session slightly worse, not better. Clear it to fix glitches or crashes after a driver or game update, or to get disk space back."
  - q: "Why does the shader cache come back after I delete it?"
    a: "Because it is meant to. Each time a game needs a shader that isn't cached, the driver compiles it and saves the result. The folder grows again as you play, which is normal and is what keeps games smooth."
  - q: "Can I limit the size of the NVIDIA shader cache?"
    a: "Yes. Open NVIDIA Control Panel › Manage 3D settings › Global Settings and set Shader Cache Size. Leave it on Driver Default unless the cache is taking more space than your drive can spare."
  - q: "Is the Steam shadercache folder safe to delete?"
    a: "Yes. steamapps\\shadercache holds shaders Steam downloaded or compiled for each game. Delete the folder of a game you no longer play, or all of them with Steam closed. Steam downloads or builds them again when you next play."
---

Every time a game draws something new on screen, your graphics driver has to compile the small GPU programs called **shaders**. Compiling them is slow, so Windows, your graphics driver and launchers such as Steam keep the compiled results in a **shader cache**. On a gaming PC, these caches quietly grow to several gigabytes, mostly on the C: drive.

This guide explains what each shader cache is, where it lives on Windows 10 and 11, when clearing it helps and when it only makes things worse, and how to clear each one safely.

> **The short answer** Shader caches are **safe to delete**. They only hold compiled shaders that will be built again. Use Disk Cleanup's **DirectX Shader Cache** option for the Windows cache, AMD Software's **Reset Shader Cache** for AMD, and empty the NVIDIA, Intel and Steam folders with games closed. Expect longer loading and some stutter the first time you play each game afterwards.

![Where the DirectX, NVIDIA, AMD, Intel and Steam shader caches live and how to clear each one](media/shader-cache-locations.webp)

> **Before you start** Close every game and launcher, including Steam, Epic Games, Battle.net and the Xbox app. Files in a cache that a running game is using can't be deleted, and a half-cleared cache is more likely to cause trouble than a full one.

## What a shader cache is, and why it matters

A shader is a short program that runs on your graphics card and decides how pixels, light and surfaces look. Games ship shaders in a portable form. Before your GPU can run them, the driver must compile them for your exact card and driver version.

Compiling a few thousand shaders takes seconds to minutes. If it happens in the middle of a game, you see a hitch or stutter. A shader cache avoids that: the first time a shader is compiled, the result is saved to disk, and next time it is loaded straight from the cache.

That is why a shader cache is **useful data, not junk**. It grows as you play more games, and it is rebuilt every time a driver or game update makes the old shaders invalid.

## When clearing the shader cache helps

Clear it when you have a real reason:

- **Glitches or crashes after a driver or game update.** A corrupted or outdated cache entry can cause flickering textures, black screens or crashes during "compiling shaders". Clearing the cache forces a clean rebuild. Game support pages often suggest this as a first step.
- **Your C: drive is nearly full.** The caches are often 1–10 GB together on a gaming PC, and more if you play many recent games or set the NVIDIA cache to Unlimited.
- **Games you uninstalled long ago.** Their compiled shaders stay behind until something removes them.

Don't clear it as a routine weekly cleanup, and don't expect a higher frame rate. A full cache is what makes games load fast and run smoothly. Clearing it only means your PC has to do the same work again.

![When to clear the shader cache, what to expect afterwards and what to leave alone](media/shader-cache-when-to-clear.webp)

## Find out how much space the caches use

Run this in PowerShell to see the size of each cache folder that exists on your PC:

```powershell
$paths = @(
  "$env:LOCALAPPDATA\D3DSCache",
  "$env:LOCALAPPDATA\NVIDIA\DXCache",
  "$env:LOCALAPPDATA\NVIDIA\GLCache",
  "$env:LOCALAPPDATA\AMD\DxCache",
  "$env:LOCALAPPDATA\AMD\DxcCache",
  "$env:LOCALAPPDATA\AMD\VkCache",
  "$env:LOCALAPPDATA\AMD\GLCache",
  "$env:USERPROFILE\AppData\LocalLow\Intel\ShaderCache"
)
foreach ($p in $paths) {
  if (Test-Path $p) {
    $gb = (Get-ChildItem $p -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum / 1GB
    "{0,8:N2} GB  {1}" -f $gb, $p
  }
}
```

Folders that don't exist on your PC are skipped. You only have the caches for the graphics hardware you use, and some drivers use different folder names in older versions. The Steam cache lives in your Steam library and is covered below.

## The Windows DirectX shader cache

Windows keeps its own DirectX shader cache in `%LOCALAPPDATA%\D3DSCache`. You don't need to open that folder to clear it, because Windows has the option built in.

### With Disk Cleanup

1. Press **Start**, type `Disk Cleanup` and open it.
2. Choose the **C:** drive.
3. Tick **DirectX Shader Cache** and untick anything you don't want to remove.
4. Click **OK**, then **Delete Files**.

If you are unsure about the other options in that list, our guide to [what is safe to delete in Disk Cleanup](/blog/what-is-safe-to-delete-in-disk-cleanup) explains every one of them.

### With Settings

On Windows 11, open **Settings › System › Storage › Temporary files**. On Windows 10, open **Settings › System › Storage** and click **Temporary files**. Tick **DirectX Shader Cache**, untick the rest, and click **Remove files**.

> **Good to know** Windows rebuilds `D3DSCache` on its own. If you clear it often with cleanup tools and your games stutter every time, that is why: leave it alone unless you need the space.

## The NVIDIA shader cache

NVIDIA drivers keep their own cache, separate from the Windows one:

- `%LOCALAPPDATA%\NVIDIA\DXCache` for DirectX games
- `%LOCALAPPDATA%\NVIDIA\GLCache` for OpenGL and Vulkan games

Disk Cleanup's DirectX Shader Cache option doesn't empty these folders. To clear them:

1. Close all games and launchers.
2. Press **Win + R**, type `%LOCALAPPDATA%\NVIDIA\DXCache` and press **Enter**.
3. Select everything inside the folder (**Ctrl + A**) and delete it. Keep the `DXCache` folder itself.
4. Do the same for `%LOCALAPPDATA%\NVIDIA\GLCache`.

If Windows says a file is in use, a game or the NVIDIA overlay still has it open. Skip that file, or restart the PC and try again before opening any game.

Older NVIDIA drivers used an `NV_Cache` folder in `%LOCALAPPDATA%\Temp\NVIDIA Corporation` and in `%PROGRAMDATA%\NVIDIA Corporation`. If you find one on a PC with a current driver, its contents are leftovers and are safe to delete the same way.

### Limit the size instead of clearing it

If the cache keeps getting too large, cap it rather than deleting it again and again. Open **NVIDIA Control Panel › Manage 3D settings › Global Settings** and change **Shader Cache Size**. **Driver Default** suits most PCs. Choose a fixed size if C: is small, and avoid **Disabled**, which makes games compile shaders every time.

## The AMD shader cache

AMD drivers keep their caches in several folders under `%LOCALAPPDATA%\AMD`, such as `DxCache`, `DxcCache`, `VkCache` and `GLCache`. The cleanest way to clear them is in AMD's own app:

1. Open **AMD Software: Adrenalin Edition**.
2. Click the **gear icon** (Settings) and open the **Graphics** tab.
3. Expand **Advanced** and click **Reset Shader Cache**, then confirm.

You can also empty those folders by hand with games closed, the same way as for NVIDIA. Don't delete other folders under `%LOCALAPPDATA%\AMD`, because some of them hold driver and app settings.

## The Intel shader cache

Intel graphics, both integrated and Arc cards, usually keep their cache in `%USERPROFILE%\AppData\LocalLow\Intel\ShaderCache`. Close your games, open that folder and delete its contents. The folder is rebuilt as you play.

## The Steam shader cache

Steam has a cache of its own, separate from the driver caches. With **Shader Pre-Caching** turned on, Steam downloads shaders that other players with the same hardware have already compiled, and keeps them per game in your Steam library:

```text
<Steam library>\steamapps\shadercache\<app id>
```

The default library is `C:\Program Files (x86)\Steam`, and each other library you added has its own `steamapps` folder. Each subfolder is named after a game's numeric **app ID**, which you can see in the game's Steam store URL.

- To free space from games you no longer play, close Steam and delete their `shadercache\<app id>` folders.
- To clear everything, close Steam and delete the contents of `shadercache`.
- To stop the cache from building up, open **Steam › Settings › Downloads** and turn off **Enable Shader Pre-caching**. Your games still work, but they compile shaders locally instead, which can mean more stutter early in a game.

Folders for games that are no longer installed, for example ones you removed by deleting their folder or from a library drive you stopped using, are safe to delete.

## Clear them all with PowerShell

If you prefer one command, this empties the driver caches listed above. It deletes the **contents** of each folder and keeps the folders themselves.

> **Careful** `Remove-Item` deletes permanently and bypasses the Recycle Bin. That is fine for a shader cache, but check the paths before you run it, and close every game and launcher first.

```powershell
$paths = @(
  "$env:LOCALAPPDATA\D3DSCache",
  "$env:LOCALAPPDATA\NVIDIA\DXCache",
  "$env:LOCALAPPDATA\NVIDIA\GLCache",
  "$env:LOCALAPPDATA\AMD\DxCache",
  "$env:LOCALAPPDATA\AMD\DxcCache",
  "$env:LOCALAPPDATA\AMD\VkCache",
  "$env:LOCALAPPDATA\AMD\GLCache",
  "$env:USERPROFILE\AppData\LocalLow\Intel\ShaderCache"
)
foreach ($p in $paths) {
  if (Test-Path $p) {
    Get-ChildItem $p -Force | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    "Cleared $p"
  }
}
```

Files that are in use are skipped silently. Run it again after a restart if a folder isn't empty.

## What to expect after clearing

- **The first launch of each game takes longer.** Many recent games show a "compiling shaders" screen. Let it finish.
- **Some stutter in the first minutes of play**, while shaders that weren't precompiled are built for the first time. It fades as the cache fills.
- **The folders grow back.** That is normal and wanted. If they grow faster than your drive can handle, cap the NVIDIA cache size or move games to another drive.

## What not to delete

| Folder | Why |
| --- | --- |
| The cache folders themselves | Empty them and keep the folders. Deleting the empty folder gains nothing |
| Other folders under `%LOCALAPPDATA%\NVIDIA` and `%LOCALAPPDATA%\AMD` | Some of them hold driver and app settings, not caches |
| Game save folders in `Documents\My Games` or `Saved Games` | These are your progress, not a cache |
| Game install folders in `steamapps\common` | Deleting them breaks the game. Uninstall from the launcher instead |

## Clear shader caches with FreeMyDisk

[FreeMyDisk](https://github.com/fzihak/FreeMyDisk) is a free, open-source disk cleaner for Windows 10 and 11.

- Its **DirectX & Graphics Shader Cache** rule covers the Windows `D3DSCache`, NVIDIA's `DXCache` and AMD's `DxCache` folders in one place. It shows how much space they use and labels them **safe**, because the driver rebuilds them.
- It also has a rule for Steam's built-in web browser cache (`htmlcache` and `appcache`), which is separate from the shader cache.
- Files in use and anything changed in the last 24 hours are left alone, so a cache that a running game is writing to isn't touched.
- **No telemetry, no ads and no account.**

FreeMyDisk doesn't clean NVIDIA's `GLCache`, the Intel cache or Steam's `shadercache` folders, so clear those by hand as shown above.

## Summary

- A shader cache holds compiled graphics shaders. Deleting it is **safe**, and everything is rebuilt as you play.
- Clear it to fix glitches or crashes after a driver or game update, or to get space back. Don't clear it on a schedule, and don't expect more FPS.
- **Windows**: Disk Cleanup › DirectX Shader Cache. **AMD**: AMD Software › Graphics › Advanced › Reset Shader Cache. **NVIDIA**, **Intel** and **Steam**: empty the cache folders with games closed.
- If a cache keeps growing too large, cap NVIDIA's **Shader Cache Size** or turn off Steam's shader pre-caching instead of clearing it again and again.
