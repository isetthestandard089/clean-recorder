# Development

## Build

You need [Rust](https://rustup.rs) and the [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with "Desktop development with C++".

```
cargo build --release
cargo test
cargo test -- --ignored
```

The last command checks video and PC sound on your graphics card and audio output. It shows small windows for a moment.

The program is then in `target\release\clean-recorder.exe`.

## Structure

| File | Content |
| --- | --- |
| `src/ui.rs` | User interface |
| `src/theme.rs` | Colors, distances, fonts and controls of the user interface |
| `src/background.rs` | Slow work in the background, so that the user interface never waits |
| `src/model.rs` | Settings, templates, arrangement of displays, app name (`APP_NAME`) |
| `src/wallpaper.rs` | Wallpapers, with the pictures in `assets/wallpapers` |
| `src/platform/windows/display.rs` | Connected displays |
| `src/platform/windows/apps.rs` | Reads and starts installed apps |
| `src/platform/windows/filter.rs` | Decides which windows are visible and which apps are heard |
| `src/platform/windows/stage.rs` | The clean desktop |
| `src/platform/windows/session.rs` | Course of a recording |
| `src/platform/windows/places.rs` | Puts windows at their saved place and back |
| `src/platform/windows/guard.rs` | Decides what must be covered in every picture |
| `src/platform/windows/areas.rs` | Draws and shows blur areas on the screen |
| `src/platform/windows/notifications.rs` | Do not disturb while recording, finds banners |
| `src/platform/windows/shortcuts.rs` | Reads new shortcuts, names of keys |
| `src/platform/windows/opened.rs` | Closes the apps a recording has opened |
| `src/platform/windows/capture.rs` | Captures the displays, writes the MP4 files |
| `src/platform/windows/audio.rs` | Microphone, PC sound, volumes, mixing |
| `src/platform/windows/app_files.rs` | Audio files for the microphone and every app |
| `src/platform/windows/soundcheck.rs` | Sound check before a recording |
| `src/platform/windows/clock.rs` | Time in the video, leaves out pauses |
| `src/platform/windows/webcam.rs` | Webcam |
| `src/platform/windows/overlay.rs` | The webcam on the screen while recording |
| `src/platform/windows/thumbs.rs` | Live thumbnails in the preview |
| `src/platform/stub.rs` | Sample data to view the user interface without Windows, or on Windows with `cargo run --features sample` |

## Publish

To publish a version, set it in `Cargo.toml` and push a matching tag such as `v2.0.0`. GitHub then builds the program and prepares a draft release, which you check and publish.
