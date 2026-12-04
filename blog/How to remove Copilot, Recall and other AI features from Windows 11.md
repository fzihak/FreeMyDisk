---
title: "How to remove Copilot, Recall and other AI features from Windows 11"
description: "Windows 11 has no single switch for its AI features. Here is how to uninstall the Copilot app, turn off or remove Recall and delete its snapshots, turn off Click to Do, remove AI components such as Phi Silica, and how much disk space each one really uses."
date: 2026-12-04
author: "FreeMyDisk Team"
tags: ["guide", "ai", "windows", "storage"]
keywords: ["disable copilot windows 11", "uninstall copilot windows 11", "remove copilot windows 11", "windows recall disable", "remove recall windows 11", "delete recall snapshots", "recall storage", "windows 11 ai components remove", "uninstall ai components windows 11", "click to do windows 11 disable", "remove ai from windows 11", "phi silica uninstall"]
cover: "/blog/media/windows-ai-cover.jpg"
coverAlt: "Tiles for the Copilot app, Recall snapshots, Click to Do and AI components, next to the headline Remove Windows 11's AI features"
faq:
  - q: "How do I uninstall Copilot on Windows 11?"
    a: "Open Settings > Apps > Installed apps, find Copilot, select the three dots next to it and choose Uninstall. You can also run Get-AppxPackage -Name \"Microsoft.Copilot\" | Remove-AppxPackage in PowerShell. You can install it again from the Microsoft Store at any time."
  - q: "Can I remove Recall completely?"
    a: "Yes, on a Copilot+ PC. Open Turn Windows features on or off, clear the Recall box and restart, or run Disable-WindowsOptionalFeature -Online -FeatureName \"Recall\" -Remove in PowerShell as administrator. Delete your snapshots in Settings first if you want them gone."
  - q: "How much disk space does Recall use?"
    a: "As much as the Maximum storage for snapshots limit you set in Settings > Privacy & security > Recall & snapshots. When it is reached, Windows deletes the oldest snapshots. Recall is off until you turn it on, so if you never set it up, it uses no space for snapshots."
  - q: "What are AI components in Windows 11?"
    a: "They are AI models that Windows installs on Copilot+ PCs for features like Recall, Click to Do and writing tools. Newer builds list them in Settings > System > AI components. So far only Phi Silica, a small language model reported at about 2.5 GB, has an Uninstall button there."
  - q: "Do Windows 11 AI features slow down my PC or fill my drive?"
    a: "On a PC without an NPU, very little is installed. On a Windows 11 26H2 laptop without an NPU, the Windows AI system packages used about 40 MB. On Copilot+ PCs, Recall snapshots and AI models can use several gigabytes or more."
  - q: "Is there one setting that turns off all AI in Windows 11?"
    a: "No. Each feature has its own setting: the Copilot app, Recall, Click to Do, AI components and the AI tools inside apps such as Notepad and Paint. Turn off the ones you don't want one at a time."
---

Windows 11 now includes a lot of AI: the Copilot app, Recall, Click to Do, AI writing tools in Notepad and Paint, and AI models that Windows downloads on Copilot+ PCs. Some of them use real disk space. None of them can be turned off with a single switch.

This guide goes through each feature: what it does, whether your PC even has it, how much space it uses, and how to turn it off or remove it.

> **The short answer** Uninstall the **Copilot app** in Settings > Apps > Installed apps. On a Copilot+ PC, turn off and delete **Recall** snapshots in Settings > Privacy & security > Recall & snapshots, then remove Recall in **Turn Windows features on or off**. Turn off **Click to Do** in Settings > Privacy & security > Click to Do. Remove **Phi Silica** in Settings > System > AI components, if your build has that page. On a PC without an NPU, most of these features aren't installed at all.

## First, check what your PC actually has

Most of Windows 11's AI features only run on **Copilot+ PCs**, which have an NPU (a chip for AI). On other PCs they aren't installed, so there is nothing to remove and no space to win back.

To check, press **Ctrl + Shift + Esc** to open Task Manager and select **Performance**. If you see an **NPU** in the list next to CPU, Memory and GPU, you have one.

We checked a Windows 11 26H2 laptop without an NPU. Its Windows AI system packages (`MicrosoftWindows.Client.CoreAI`, `MicrosoftWindows.Client.AIX` and `Microsoft.AIFabric`) used about **40 MB** in total, and there was no Recall, Click to Do or AI components page.

![Which Windows 11 AI features each PC has, how much space each uses and where to turn it off](media/windows-ai-features.webp)

| Feature | Which PCs | Disk space | Turn off or remove in |
| --- | --- | --- | --- |
| Copilot app | All Windows 11 PCs | An ordinary app | Settings > Apps > Installed apps |
| Copilot key | Keyboards with a Copilot key | None | Settings > Personalization > Text input |
| Recall | Copilot+ PCs, off until you turn it on | Up to the limit you set | Settings > Privacy & security > Recall & snapshots |
| Click to Do | Copilot+ PCs | Part of the AI models | Settings > Privacy & security > Click to Do |
| AI components (Phi Silica and others) | Copilot+ PCs | Phi Silica about 2.5 GB | Settings > System > AI components |
| AI in Notepad and Paint | All Windows 11 PCs | Very little | Each app's own settings |

## Remove the Copilot app

The Copilot app is a normal Microsoft Store app, so you can uninstall it like any other app. You can install it again from the Store later.

1. Open **Settings > Apps > Installed apps**.
2. Search for **Copilot**.
3. Select the three dots next to it, then **Uninstall**.

To do the same in PowerShell for your own account:

```powershell
Get-AppxPackage -Name "Microsoft.Copilot" | Remove-AppxPackage
```

If the command finds nothing, run `Get-AppxPackage -Name "*Copilot*"` to see the exact package name on your PC.

> **Note** Microsoft 365 Copilot (in Word, Excel and Outlook) is a different app. Removing the Copilot app does not remove it, and removing it does not remove the Copilot app.

### Change what the Copilot key does

If your keyboard has a Copilot key, open **Settings > Personalization > Text input > Customize Copilot key on keyboard**. Choose **Search**, or **Custom** to open another app. The custom app must be a packaged (MSIX) app, such as most Microsoft Store apps.

### For IT admins

Windows 11 24H2 and later has a **Remove Microsoft Copilot App** policy (`RemoveMicrosoftCopilotApp` in Intune). It only removes the app under narrow conditions, for example when it hasn't been opened in 28 days, and users can install it again. To block it for good, Microsoft's documentation points to an AppLocker rule. The old **Turn off Windows Copilot** policy no longer controls the current Copilot app.

## Turn off or remove Recall

Recall saves snapshots of your screen so you can search for anything you have seen. It runs only on Copilot+ PCs, and it is **off until you turn it on** during setup or in Settings. If you never turned it on, it has no snapshots.

The snapshots are what use disk space. Recall keeps them up to a **maximum storage** limit, then deletes the oldest ones.

![Recall from least to most: limit the space, delete snapshots, stop saving, remove the feature](media/windows-ai-recall-steps.webp)

### Limit or delete Recall snapshots

1. Open **Settings > Privacy & security > Recall & snapshots**.
2. Under **Storage**, lower **Maximum storage for snapshots**. You can also set how many days to keep them: 30, 60, 90 or 180.
3. Under **Delete snapshots**, choose **Delete all**, or pick a time range and delete only that.

Don't delete Recall's files from File Explorer. They are encrypted and managed by Windows. Use the settings above.

### Stop saving snapshots

On the same page, turn off **Save snapshots**. Recall stays installed but records nothing new. Your existing snapshots stay until you delete them.

### Remove Recall completely

1. Delete your snapshots first, as shown above.
2. Press **Win + R**, type `optionalfeatures` and press Enter.
3. Clear the **Recall** box, select **OK** and restart.

Or, in PowerShell run as administrator:

```powershell
Disable-WindowsOptionalFeature -Online -FeatureName "Recall" -Remove
```

You can add Recall back later from the same **Turn Windows features on or off** window.

## Turn off Click to Do

Click to Do lets you press **Win + click** on text or an image to act on it with AI. It is also a Copilot+ PC feature.

Open **Settings > Privacy & security > Click to Do** and turn it off. To keep Click to Do but hide some of its actions, open **Settings > Apps > Actions** and turn off the ones you don't use.

If you also use Recall, its Click to Do button has a separate switch at the bottom of the Recall window.

## Remove AI components such as Phi Silica

On Copilot+ PCs, Windows downloads AI models that its features use. The biggest one reported so far is **Phi Silica**, a small language model of about 2.5 GB.

Newer Windows 11 builds list these models in **Settings > System > AI components**. If your build has the page:

1. Open **Settings > System > AI components**. You need to be signed in as an administrator.
2. Select **Phi Silica**, then **Uninstall**.
3. Restart.

So far Phi Silica is the only component with an Uninstall button. The others can't be removed yet. Features that use Phi Silica may stop working until Windows installs it again.

If you don't see the page, your PC either has no NPU or doesn't have the build with it yet. There is nothing to remove by hand.

## AI features inside apps

- **Notepad:** select the settings gear at the top right and turn off the Copilot or AI features switch. On newer versions it is under **Advanced features**.
- **Paint:** there is no single switch on current builds. Its cloud features, such as Cocreator and Image Creator, only work after you sign in with a Microsoft account, so they stay unused if you don't sign in.
- **Microsoft Edge:** Edge's Copilot button and sidebar are part of Edge, not Windows. Hide them in Edge's own settings.

## What not to do

| Don't | Why |
| --- | --- |
| Delete folders in `C:\Windows\SystemApps` | They are Windows parts. Deleting them can break Start, Settings or updates, and they are small anyway |
| Run "debloat" scripts that remove packages Windows marks as non-removable | They can break Windows Update and features you use. Uninstall what Settings lets you uninstall |
| Delete Recall's snapshot files by hand | Use **Delete snapshots** in Settings, so Recall's index stays consistent |
| Turn off Windows Update to keep AI features away | You lose security fixes. Turn off each feature instead |

## How much space you can get back

| What you remove | Space freed |
| --- | --- |
| Copilot app | The size of one Store app |
| Recall snapshots | Up to your **Maximum storage for snapshots** setting |
| Phi Silica | About 2.5 GB, as reported on Copilot+ PCs |
| Click to Do, Copilot key, AI in apps | Next to nothing: these are settings, not files |
| Any of the above on a PC without an NPU | Next to nothing: on our test laptop, all of Windows' own AI packages used about 40 MB |

If your drive is full and none of this applies, the AI using your space is probably the apps you installed yourself. Local models in Ollama, LM Studio or ComfyUI are often 5 to 40 GB each. See [how much disk space AI apps use](/blog/how-much-disk-space-ai-apps-use).

## Where FreeMyDisk helps, and where it doesn't

[FreeMyDisk](/download) is a free, open-source disk cleaner for Windows 10 and 11. It doesn't change Windows features or settings, so it won't turn off Recall, Click to Do or AI components. Use the steps above for those.

What it can do:

- **Apps & Leftovers** lists the Store apps that Windows allows you to remove, the Copilot app included, and uninstalls them. Apps that Windows marks as non-removable aren't offered.
- **Deep Cleanup** finds the caches of AI apps you installed yourself, such as the ChatGPT desktop app, Ollama, LM Studio, Hugging Face and Cursor, and shows each one's size, owner and risk level before anything is removed.

Removals go to the Recycle Bin by default, and FreeMyDisk sends no data anywhere: no accounts, no ads, no telemetry.

## Summary

- There is no single "turn off AI" switch. Each feature has its own setting.
- Uninstall the Copilot app in Settings > Apps > Installed apps.
- On Copilot+ PCs, Recall snapshots and Phi Silica use the most space. Delete the snapshots, then remove Recall in Turn Windows features on or off, and uninstall Phi Silica in Settings > System > AI components.
- On PCs without an NPU, Windows' own AI parts are tiny. Look at your own AI apps instead.
