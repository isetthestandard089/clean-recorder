<p align="center"><img src="assets/logo.svg" width="128" alt=""></p>

<h1 align="center">Clean Recorder</h1>

<p align="center">Record your screen. Not your private desktop.<br>A free screen recorder for Windows 11 that shows only the wallpaper, icons and apps you choose.</p>

<p align="center"><a href="https://github.com/isetthestandard089/clean-recorder/releases"><b>Download</b></a> · <a href="docs/guide.md">Guide</a> · <a href="docs/demo.mp4">Demo in full quality</a></p>

<p align="center"><img src="docs/demo.gif" width="100%" alt="Demo: choose apps and displays, arrange them, place the webcam, change wallpaper and taskbar, cover private areas, pick a platform, check the sound, record"></p>

## What it does

- **Clean desktop**: no private icons, unexpected windows or notifications in your video
- **Blur areas**: cover passwords and private parts of a window, before and while you record
- **Several displays**: arranged freely in one video, or one video for each
- **Sound only from your apps**: a chat in the background stays silent. Separate audio tracks for editing, if you like
- **Webcam**: rectangle, rounded or circle, moved with the mouse, also while recording
- **Made for every platform**: formats for YouTube, TikTok, Instagram and more
- **Change anything while recording**: a small window that is not in the video has pause, stop, apps, sound and more

| Set up | Cover private areas |
| --- | --- |
| ![Main window: preview, apps on the right, sources and the record button at the bottom](docs/screenshot.png) | ![Desktop with two covered parts of the browser, next to the small window with the list of blur areas](docs/blur.png) |
| **While recording** | **Your video** |
| ![Finished video next to the control window with the volumes](docs/control.png) | ![Frame of a finished video with the dark taskbar](docs/result.png) |

## Get started

1. Download the file ending in **`windows-x64.zip`** from [Releases](https://github.com/isetthestandard089/clean-recorder/releases), unpack it and start `clean-recorder.exe`. No installation needed. The program is not signed, so Windows may show a warning the first time.
2. Under **Apps**, choose what appears in your video: **On launch** opens an app by itself, **Open** lets you open it, **Hidden** keeps it out.
3. If you like, click **Set up desktop** to place your windows and cover private areas.
4. Click the red button, **Start recording**. **Ctrl+Shift+F8** pauses, **Ctrl+Shift+F9** stops.

Afterwards your desktop is as it was before. The [guide](docs/guide.md) explains everything else.

## Good to know

- Blur areas follow a window, not what you scroll in it. Leave some space around what you cover. [More](docs/guide.md#blur-areas)
- Programs running as administrator cannot be hidden. The video then freezes, and the program tells you so.
- Several displays in 4K at 60 frames per second need a fast graphics card.

All [known limits](docs/guide.md#known-limits)

## Ideas for later

- [ ] Zoom in on the mouse with a shortcut while recording; blur areas stay covered
- [ ] With **Fill video**, the visible part follows the mouse, for TikTok, Reels and Shorts
- [ ] Highlight mouse clicks with a ring around the pointer
- [ ] Show shortcuts such as **Ctrl+C** in the video, but never normal typing, so that no password appears
- [ ] Remember the position of the control window after closing the program
- [ ] Signed program and installation with winget
- [ ] User interface in more languages

Missing something? Open an [issue](https://github.com/isetthestandard089/clean-recorder/issues). To build it yourself, see [Development](docs/development.md).

## Support

Clean Recorder is free and open source, and I build it in my spare time. If it saves you some editing, you can buy me a coffee:

[![Support me on Ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/prefabwright)

No money? No problem. A star, a [bug report](https://github.com/isetthestandard089/clean-recorder/issues) or telling a friend helps just as much.

## License

[MIT](LICENSE)
