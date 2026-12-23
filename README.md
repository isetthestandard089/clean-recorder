<p align="center"><img src="assets/logo.svg" width="128" alt=""></p>

<h1 align="center">Clean Recorder</h1>

<p align="center">Screen recorder for Windows 11. The video shows only the wallpaper, icons and apps you choose.</p>

![Demo: choose apps, switch on webcam and sound, pick a platform, record](docs/demo.gif)

[Watch the demo in full quality](docs/demo.mp4)

- Records a clean desktop: no private icons, no unexpected windows
- Microphone, PC sound and webcam, each with its own switch
- PC sound only from the apps in the video, so a chat in the background stays silent
- Ready-made formats for TikTok, Instagram, YouTube and other platforms
- Control window while recording: duration, pause, stop, add and remove apps, change settings
- Move, resize, hide and show the webcam while recording
- Pause and continue
- Light and dark look
- Templates for setups you use often

| Set up | Vertical for TikTok | Result |
| --- | --- | --- |
| ![Main window with webcam](docs/screenshot.png) | ![Main window with the TikTok format, dark look](docs/formats.png) | ![Frame of a finished video](docs/result.png) |

## Start

1. Open [Releases](https://github.com/isetthestandard089/clean-recorder/releases) and download the file ending in **`windows-x64.zip`**. "Source code" does not contain the program.
2. Unpack it and double-click `clean-recorder.exe`. No installation needed.

The program is not signed, so Windows may show a warning the first time.

## Your first recording

1. For each app you want to show, choose a **Window** setting. Its icon is then on the desktop and in the taskbar of the video.
   - **On launch**: opens by itself when the recording starts
   - **Open**: appears once you open the app in the video
   - **Hidden**: never visible, neither its window nor its icon
2. Use **Test run** to check everything without recording.
3. Click **Start recording**. Recording begins after three seconds.
4. Press **Ctrl+Shift+F8** to pause and to continue, **Ctrl+Shift+F9** to finish.

## While recording

The main window turns into a small control window. It is not visible in the video. With a second display it opens there, otherwise in a corner of the recorded one; you can drag it anywhere.

- **Top**: duration, **Pause** and **Stop**
- **Apps**: add or remove apps. **On launch** starts the app right away or brings its window to the front, **Open** lets you open it yourself, **Hidden** removes it from the video.
- **Settings**: webcam, microphone, PC sound, wallpaper, taskbar and mouse pointer

Press **Ctrl+Shift+F6** to hide the control window and to show it again. The recording continues.

Changes apply to the current recording only. Afterwards your setup is as it was before, except for the place and size of the webcam. Format, resolution, frames per second and quality cannot change during a recording.

Save a setup as a **template** to load it again later.

## Light and dark

The program follows the Windows setting. The switch with sun and moon at the top right changes the look, and your choice is kept. If **Animation effects** are off in Windows, nothing moves here either.

## Format

Choose the platform under **Format**, and the video gets the right size:

| Shape | Size | Platforms |
| --- | --- | --- |
| Vertical 9:16 | 1080 × 1920 | TikTok, Instagram Reel and Story, YouTube Shorts, Facebook Reel and Story, Snapchat, Pinterest, Threads, WhatsApp Status |
| Portrait 4:5 | 1080 × 1350 | Instagram, Facebook and LinkedIn feed |
| Square 1:1 | 1080 × 1080 | Square posts |
| Landscape 16:9 | 1920 × 1080 | YouTube, X, LinkedIn, Facebook, Twitch, Reddit, Bluesky, Vimeo |

**Whole display** shows everything with a soft background around it. **Fill video** cuts off the sides; drag the preview to choose the visible part. Length limits differ per platform and change often, so check them before you upload.

## Sound and webcam

- **Microphone** and **PC sound** have their own switches. Both end up in one audio track, which is silent if both are off. Use headphones, otherwise the microphone picks up the PC sound again.
- For PC sound, choose what is recorded:
  - **Only apps in the video**: apps set to **On launch** or **Open**, even while their window is closed. Apps set to **Hidden**, File Explorer and the sounds of Windows itself stay silent. Apps you add or remove while recording are heard or silent from then on.
  - **All sound**: everything Windows plays.
- **Webcam** adds your camera to the video. Drag it in the preview to move it, drag its round handle to resize it.

While recording, you see the webcam on your screen and can change it at any time; the video follows immediately:

- Drag it to move it, drag a corner to resize it.
- Press **Ctrl+Shift+F7** or use the switch in the control window to hide it and to show it again. The camera stays on while hidden.

The webcam stays where you put it for the next recording. If the video has a background around the display, the edges of your screen stand for the edges of the video.

Templates remember all of this.

Good to know about **Only apps in the video**:

- Web apps installed from a browser play their sound through the browser, so the setting of the browser counts.
- If an app in the video starts a hidden app, for example a launcher and its game, the first one may be silent until the hidden app is closed.
- It needs Windows build 20348 or later, which includes every Windows 11. Otherwise all PC sound is recorded and the control window tells you so.

## File size

Below the preview you see roughly how large the video gets per minute. The estimate is for a lot of motion; recordings with little motion are much smaller.

## What happens while recording

- The Windows taskbar on the recorded display is hidden.
- Windows that are not allowed are minimized. Until they are gone, the video holds the last clean frame.
- At the end, also of a test run, the apps opened by Clean Recorder or from its desktop and taskbar are closed, like with the X. What was open before stays open, and so does an app that asks whether to save. Apps that keep running in the notification area do so here as well.
- Everything else comes back at the end. After a crash, start the program once to restore the taskbar.

## Known limits

- If the webcam covers an open window in the preview, that window is shown as a placeholder.
- Windows notifications are not hidden. Turn on Do not disturb first.
- Programs running as administrator cannot be minimized. The video then freezes and the control window shows a message.
- Videos are at most 4096 pixels wide. Larger displays are scaled down.

## Roadmap

Version 1.0 has everything described above. These are ideas for later, without dates:

- [ ] Suppress Windows notifications while recording
- [ ] Separate volume for microphone and PC sound
- [ ] Round webcam picture, mirrored if you like
- [ ] Choose your own shortcuts
- [ ] Remember the position of the control window after closing the program
- [ ] Signed program and installation with winget
- [ ] User interface in more languages

Missing something? Open an [issue](https://github.com/isetthestandard089/clean-recorder/issues).

## Build it yourself

You need [Rust](https://rustup.rs) and the [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with "Desktop development with C++".

```
cargo build --release
cargo test
cargo test -- --ignored
```

The last command checks video and PC sound on your graphics card and audio output.

The program is then in `target\release\clean-recorder.exe`.

| File | Content |
| --- | --- |
| `src/ui.rs` | User interface |
| `src/theme.rs` | Colors, distances, fonts and controls of the user interface |
| `src/model.rs` | Settings, templates, app name (`APP_NAME`) |
| `src/wallpaper.rs` | Wallpapers |
| `src/platform/windows/apps.rs` | Reads and starts installed apps |
| `src/platform/windows/filter.rs` | Decides which windows are visible and which apps are heard |
| `src/platform/windows/stage.rs` | The clean desktop |
| `src/platform/windows/session.rs` | Course of a recording |
| `src/platform/windows/capture.rs` | Captures the display, writes the MP4 |
| `src/platform/windows/audio.rs` | Microphone, PC sound, mixing |
| `src/platform/windows/clock.rs` | Time in the video, leaves out pauses |
| `src/platform/windows/webcam.rs` | Webcam |
| `src/platform/windows/overlay.rs` | The webcam on the screen while recording |
| `src/platform/windows/thumbs.rs` | Live thumbnails in the preview |
| `src/platform/stub.rs` | Sample data to view the user interface without Windows |

To publish a version, set it in `Cargo.toml` and push a matching tag such as `v1.3.13`. GitHub then builds the program and prepares a draft release, which you check and publish.

Settings and templates are stored in `%APPDATA%\Clean Recorder\settings.json`.

## License

[MIT](LICENSE)
