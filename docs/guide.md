# Guide

Everything Clean Recorder can do, in detail. For a quick start, see the [README](../README.md).

- [Your first recording](#your-first-recording)
- [Set up the desktop](#set-up-the-desktop): [places](#places), [blur areas](#blur-areas)
- [While recording](#while-recording)
- [Several displays](#several-displays)
- [Format](#format)
- [Webcam](#webcam)
- [Sound](#sound): [volume and sound check](#volume-and-sound-check), [separate audio tracks](#separate-audio-tracks)
- [Wallpaper and taskbar](#wallpaper-and-taskbar)
- [Notifications](#notifications)
- [Templates](#templates)
- [Settings](#settings): [graphics card](#graphics-card), [look](#look)
- [Shortcuts](#shortcuts)
- [File size](#file-size)
- [What happens to your desktop](#what-happens-to-your-desktop)
- [Known limits](#known-limits)

## Your first recording

The preview in the middle shows your video. On the right are your displays, **Apps** and **Desktop**; at the bottom are format, file name, microphone, PC sound, webcam and the red button.

1. For each app you want to show, choose a **Window** setting under **Apps**. Its icon is then on the desktop and in the taskbar of the video.
   - **On launch**: opens by itself when the recording starts
   - **Open**: appears once you open the app in the video
   - **Hidden**: never visible, neither its window nor its icon

   The eye next to an app hides it with one click. One more click brings back what you had chosen.
2. Click **Set up desktop** to [place your apps and cover private areas](#set-up-the-desktop) without recording, and **Done** when you are finished.
3. Click the red button, **Start recording**. Recording begins after three seconds.
4. Press **Ctrl+Shift+F8** to pause and to continue, **Ctrl+Shift+F9** to finish. You can [change the shortcuts](#shortcuts).

Afterwards the preview shows the name of your video and **Show in folder**. The folder button next to the file name opens all recordings at any time.

## Set up the desktop

**Set up desktop** shows your desktop as it will be in the video. The small window on the screen says **Not recording**.

1. Move and resize your apps as you like, also onto another display you record.
2. Open **Blur** in the small window, click **Add area** and drag over whatever nobody should see.
3. Click **Done**. The places and the areas are saved, and the preview shows them.

![Desktop with two covered parts of the browser, next to the small window with the list of blur areas](blur.png)

### Places

- In your next recordings every app appears where it was, with the same size, also maximized or in full screen. This applies to **On launch**, **Open** and apps that were already open. Afterwards you can move it freely; what you move while recording does not change the saved place.
- If an app had several windows, each gets its place in the order in which they open.
- With another resolution or scale, places are converted so that the whole window stays visible. If the display is missing, the place is kept until it is back.
- An app with a saved place has a small mark in the list. **Forget place** in its menu removes it.
- Apps that were open before the recording are back at their old place afterwards.

### Blur areas

- **Blur** turns the area into a few large, soft spots of color. What was there cannot be restored from the video. **Solid** fills it with one color. Use **Solid** for passwords and account numbers, because **Blur** still shows roughly how bright and colorful the area is.
- An area over an app belongs to that app: it follows every main window of the app, also onto another display, and keeps its distance to the nearer edges when the window is resized. An area over the free desktop stays where it is.
- Drag an area to move it, drag a corner to resize it. **Esc** cancels drawing. With the keyboard, choose an area in the small window and use the arrow keys, with **Shift** to resize it and **Delete** to remove it.
- You can add, change and remove areas while recording as well. They count at once, and are saved.
- On your screen you see a thin frame that is not in the video. Clicks go through it to the app.

If in doubt, the video covers more than necessary, or keeps its last clean picture for a moment: while a window opens, is minimized, maximized or snapped, and as long as Alt+Tab or the task view is open. While you drag a window, its areas are larger than usual.

**An area follows the window, not what is in it.** If you scroll, zoom, switch tabs or open a sidebar, the private part moves out from under the area. Leave some space around what you cover, or cover the whole part of the window. This also helps with apps that lay out their text differently on a display with another scale. Menus, tooltips and dialogs are windows of their own and are not covered.

Places and areas are part of your settings and of templates. Titles of windows and what is in them are never saved.

## While recording

The main window turns into a small control window. It is not visible in the video. It opens on a display you do not record if there is one, otherwise in a corner of a recorded one; you can drag it anywhere.

- **Top**: duration, **Pause** and **Stop**. The X of the window asks first, and the recording goes on until you choose **Stop and save**.
- **Apps**: add or remove apps. **On launch** starts the app right away or brings its window to the front, **Open** lets you open it yourself, **Hidden** removes it from the video.
- **Sound**: microphone and PC sound with volume, mute and live level, also for every app in the video. An app you add gets its row by itself.
- **Blur**: add, change and remove [blur areas](#blur-areas)
- **Settings**: webcam with its shape, wallpaper, taskbar and its color, mouse pointer and notifications

Press **Ctrl+Shift+F6** to hide the control window and to show it again. The recording continues.

Changes apply to the current recording only. Afterwards your setup is as it was before, except for the place and size of the webcam and the blur areas. Displays and their arrangement, format, resolution, frames per second, quality, graphics card, separate audio tracks and shortcuts cannot change during a recording.

With **Every app**, an app you add gets its own audio file once it is heard, filled up with silence from the start of the video. The file of an app you remove or close goes on silently, and continues if the app comes back.

![Finished video next to the control window with the volumes](control.png)

## Several displays

At the top right, choose as many displays as you like, or **All displays**. The chosen ones are pressed in and have a red dot. Each gets the wallpaper and, if you like, the taskbar; the icons are only on one of them: your main display if it is chosen, otherwise the first one. Displays that are not chosen stay as they are.

The menu below the preview decides what you get.

### One video

All displays are in one picture. They are arranged automatically, as large as possible, and you can change that in the preview. This never touches the display settings of Windows.

- **Mouse**: drag a display to move it, drag a corner to resize it. It snaps to the edges and the middle of the video and to other displays; hold **Alt** to place it freely. Displays may overlap.
- **Keyboard**: **Tab** chooses a display, the arrow keys move it, **+** and **-** resize it, **Ctrl+Z** takes back the last step.
- **Layout** has ready-made arrangements (**Side by side**, **Stacked**, **Like in Windows**, **Large and small**), brings the chosen display to the front or to the back, and returns to the automatic arrangement with **Reset layout**.

With **Same as displays**, the video adapts to the arrangement, so there is no empty border. Every other shape has its own size and remembers its own arrangement.

![A display is moved in the preview and snaps to the one next to it](arrange.png)

### One video per display

You get one file for each display: `Name.display-1.mp4`, `Name.display-2.mp4` and so on. They are equally long, in sync and have the same sound. The menu below chooses which one the preview shows.

Before the first recording the program tries out for a few seconds whether your graphics card can write that many videos at once. If not, it tells you so. A lower resolution, 30 frames per second, fewer displays or **One video** help then.

![Menu with the videos of three displays](per-display.png)

### If a display is missing

If you unplug a display while recording, the video goes on with its last picture and the control window tells you so. If a display of a template is not connected, the others keep their place and the template stays unchanged. If none of them is connected, your main display is used.

## Format

The first button at the bottom left has format and resolution. Choose the platform, and the video gets the right size:

| Shape | Size | Platforms |
| --- | --- | --- |
| Vertical 9:16 | 1080 × 1920 | TikTok, Instagram Reel and Story, YouTube Shorts, Facebook Reel and Story, Snapchat, Pinterest, Threads, WhatsApp Status |
| Portrait 4:5 | 1080 × 1350 | Instagram, Facebook and LinkedIn feed |
| Square 1:1 | 1080 × 1080 | Square posts |
| Landscape 16:9 | 1920 × 1080 | YouTube, X, LinkedIn, Facebook, Twitch, Reddit, Bluesky, Vimeo |

**Whole display** shows everything with a soft background around it. **Fill video** cuts off the sides; drag the preview to choose the visible part. It is available with a single display and with **One video per display**. Length limits differ per platform and change often, so check them before you upload.

![Main window with the menu of formats, dark look](formats.png)

## Webcam

- **Webcam** adds your camera to the video. Drag it in the preview to move it, drag its round handle to resize it. With several displays it belongs to the one it lies on and moves with it; drag it to any other chosen display. With **One video per display** it is only in the video of its display.
- The menu of the webcam also has its shape: **Rectangle**, **Rounded** or **Circle**, which shows the middle of the camera picture. **Mirror** flips the picture as in a mirror, in the preview, on the screen and in the video; writing in it is then the wrong way round.

While recording, you see the webcam on your screen and can change it at any time; the video follows immediately:

- Drag it to move it, also to another recorded display, and drag a corner, or the edge of a circle, to resize it.
- Change its shape and mirror it in the control window. Its middle stays where it is.
- Press **Ctrl+Shift+F7** or use the switch in the control window to hide it and to show it again. The camera stays on while hidden.

The webcam stays where you put it for the next recording. If the video has a background around the display, the edges of your screen stand for the edges of the video.

## Sound

- A click on **Microphone**, **PC sound** or **Webcam** at the bottom switches it on or off; what is off is crossed out. The arrow next to it has the device and more options.
- Microphone and PC sound end up in one audio track, which is silent if both are off, unless you choose separate tracks. Use headphones, otherwise the microphone picks up the PC sound again.
- If the chosen microphone is not connected, the default one of Windows is used, and a line below the preview tells you so. As soon as you plug yours in again, it is back.
- For PC sound, choose what is recorded:
  - **Only apps in the video**: apps set to **On launch** or **Open**, even while their window is closed. Apps set to **Hidden**, File Explorer and the sounds of Windows itself stay silent. Apps you add or remove while recording are heard or silent from then on.
  - **All sound**: everything Windows plays.

### Good to know about **Only apps in the video**

- Web apps installed from a browser play their sound through the browser, so the setting of the browser counts.
- If an app in the video starts a hidden app, for example a launcher and its game, the first one may be silent until the hidden app is closed.
- It needs Windows build 20348 or later, which includes every Windows 11. Otherwise all PC sound is recorded and the control window tells you so.

### Volume and sound check

Choose **Sound check** in the menu of the microphone or the PC sound to set the volumes before you record. Every source has a slider from 0 to 150 %, a mute button and a live level that warns you when it is too loud.

- The sliders change only the video, not what you hear on your PC.
- The slider for all PC sound also applies to every app: an app at 50 % is at 25 % in the video if PC sound is at 50 % as well.
- Apps have their own sliders only with **Only apps in the video**. With **All sound**, Windows delivers everything as one sound.
- **Test sound** records ten seconds and then plays them in a loop. Move the sliders to hear the difference right away. Pause the sound in your apps meanwhile, so that you hear only the test. It is kept in memory only and is gone when you close the sound check.

The microphone and the apps are recorded only while the sound check is open.

### Separate audio tracks

Choose in **Settings** under **Audio** what you get for editing the sound later:

- **Off**: one audio track with everything
- **Mic and apps**: microphone and apps as tracks of their own in the video
- **Every app**: a folder next to the video with an audio file for the microphone and one for each app

#### Mic and apps

The video has these tracks:

| Track | Content |
| --- | --- |
| 1 | Everything, with all volumes |
| 2 | Microphone at its original level |
| 3 | Apps with their own volumes, but without the slider for all PC sound. With **All sound**, everything Windows plays |
| 4 | The same as track 1, because Windows players choose the last track |

**When you edit with tracks 2 and 3, mute tracks 1 and 4 in your editing program.** Otherwise you hear everything several times.

All tracks have the same length. What is switched off or muted is silent in every track. If your PC cannot put several tracks into one video, microphone and apps are saved next to it as `Name.microphone.m4a` and `Name.apps.m4a`, and the control window tells you so. They start together with the video.

#### Every app

The video has one track with everything. Next to `Name.mp4` is the folder `Name.audio`, for example with `Microphone.m4a`, `Discord.m4a` and `Firefox.m4a`. With **One video per display** there is one folder for all videos.

**Put the video and the files at the start of the timeline, and mute the sound of the video in your editing program.** Everything is then in sync, and you do not hear it twice.

- All files start with the video and are as long as its sound.
- An app gets a file once it is heard. Apps that play nothing have none, and there is never a file or a name of a hidden app.
- The files have the original level. The sliders change only the video, but what is muted is silent in its file as well.
- A browser with all its tabs is one file, and so are all windows of any other app.
- If two apps have the same name, the second file gets a "(2)".
- With **All sound**, Windows delivers everything as one sound. You then get `Microphone.m4a` and `PC sound.m4a`, which also has the sound of hidden apps in it, like the video.

## Wallpaper and taskbar

**Desktop** on the right has what is behind your windows in the video:

- **Wallpaper**: four with light and depth, four plain ones, or **Your image**. The wallpaper of Windows stays as it is.
- **Show taskbar** and **Taskbar color**: a taskbar with only the icons of your apps, **Light** or **Dark**
- **Show mouse pointer**
- **Hide notifications**, see below

All of this can be changed while recording too, and templates remember it.

![Desktop page with wallpapers and the color of the taskbar, dark look](desktop.png)

## Notifications

With **Hide notifications** under **Desktop**, which is on at first, no banner of a Windows notification gets into the video:

- While you record or set up the desktop, **Do not disturb** of Windows is on. Notifications wait in the notification center, and nothing is lost. Afterwards it is as it was before: if you had it on, it stays on.
- If a banner appears nevertheless, for example because your organization does not allow the change, the video keeps its last clean picture until the banner is gone. The control window tells you so. The sound of the notification can then be in the video with **All sound**.

Notifications that programs draw themselves are ordinary windows and are kept out like any other window that is not allowed.

## Templates

Save a setup as a **template** to load it again later, with **Templates** at the top left or **Ctrl+S**. A template has your apps, displays and their arrangement, format, sound, webcam, wallpaper, places and blur areas. Shortcuts and the graphics card belong to your PC and are not part of it.

## Settings

**Settings** at the top right, or **Ctrl+,**, has what you rarely change. Everything counts at once, and **Esc** closes it.

- **General**: light or dark look, save location
- **Video**: resolution, frames per second, quality, [graphics card](#graphics-card)
- **Audio**: [separate audio tracks](#separate-audio-tracks), [sound check](#volume-and-sound-check)
- **Shortcuts**: [the keys while recording](#shortcuts)

### Graphics card

If your PC has more than one graphics card, as many laptops do, choose in **Settings** under **Video** which one records. **Automatic** leaves it to Windows; the menu shows which one that is. A faster card manages more and larger videos at once.

### Look

The program follows the Windows setting. To choose for yourself, use **Look** in **Settings** under **General**. If **Animation effects** are off in Windows, nothing moves here either.

## Shortcuts

| Shortcut | While recording |
| --- | --- |
| **Ctrl+Shift+F6** | Hide or show the control window |
| **Ctrl+Shift+F7** | Hide or show the webcam |
| **Ctrl+Shift+F8** | Pause and resume |
| **Ctrl+Shift+F9** | Stop |

Change them in **Settings** under **Shortcuts**: click one, press the new keys, done. **Esc** cancels, **Remove** leaves one without keys, and **Reset** brings all four back.

![Settings with the four shortcuts, each with a button to remove it](shortcuts.png)

- A shortcut is a key together with **Ctrl** or **Alt**, with **Shift** as well if you like, or one of **F1** to **F24** alone. Keys that Windows needs itself, such as **Alt+F4**, and the Windows key are not possible.
- If another program already uses the keys, you see that right away.
- **Stop** or the control window always keeps a shortcut. Otherwise you could not get back to a hidden control window.
- While recording, the keys do only this. A shortcut such as **Ctrl+C** would no longer copy.

The shortcuts belong to your PC and are not part of templates.

In the main window these keys work, as in most programs:

| Keys | What they do |
| --- | --- |
| **Ctrl+F** | Search the apps |
| **Ctrl+S** | Save as a template, or save the changes to the loaded one |
| **Ctrl+,** | Open the settings |
| **Ctrl+Z** | Take back the last step in the arrangement |
| **Esc** | Close what was opened last |
| **Tab**, **Space**, arrow keys | Reach and use everything without a mouse |

## File size

Below the preview you see roughly how large the video gets per minute. The estimate is for a lot of motion; recordings with little motion are much smaller. With **One video per display** it is the sum of all files.

The sound takes about 1.4 MB per minute, with **Mic and apps** about 4.3 MB. Track 4 needs no extra space. With **Every app**, each audio file takes another 1.4 MB per minute, even while it is silent. The estimate counts the microphone and all apps in the video, although only those that are heard get a file.

## What happens to your desktop

- The Windows taskbar is hidden on every recorded display. Displays you do not record stay untouched.
- Allowed windows with a [saved place](#places) go there. All others stay on their display if it is recorded. Otherwise they are moved to a recorded one.
- Windows that are not allowed are minimized. Until they are gone, the displays they are on keep their last clean picture in the video.
- At the end, also after **Set up desktop**, the apps opened by Clean Recorder or from its desktop and taskbar are closed, like with the X. What was open before stays open, and so does an app that asks whether to save. Apps that keep running in the notification area do so here as well.
- Everything else comes back at the end. After a crash, start the program once to restore the taskbar and the notifications.

## Known limits

- If the webcam covers an open window in the preview, that window is shown as a placeholder.
- Blur areas follow windows, not scrolling, and do not cover menus and dialogs. See [Blur areas](#blur-areas).
- An app that takes longer than about 0.2 seconds to draw itself again after its window was resized can show a covered part for a moment.
- With **Every app**, an app that was started by another one, for example a game by its launcher, gets its own file. The launcher itself cannot be separated from it: while the game runs, its sound is only in the video. When an app starts or ends inside of another one, up to about half a second is missing in the file of the outer one.
- The audio files end early if less than 1 GB is free, so that the video has the rest. The control window tells you so.
- If an app is heard for the first time right before the end of a long recording, saving takes a few seconds longer.
- Programs running as administrator cannot be minimized. The video then freezes and the control window shows a message.
- Videos are at most 4096 pixels wide and high, and very large pictures with several displays may have to be smaller still, because graphics cards refuse them. Everything is then scaled down evenly.
- Very large recordings, for example several displays in 4K at 60 frames per second, need a fast graphics card.

---

Settings and templates are stored in `%APPDATA%\Clean Recorder\settings.json`.
