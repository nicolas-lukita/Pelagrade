# Pelagrade app

Flutter app for macOS, Linux, iPhone and Android. The color work happens in the Rust engine in
[`../engine`](../engine); this folder is the interface, plus Swift and Kotlin code for clips.

## Run it

Needs Flutter 3.50 or newer, Rust (`rustup`), and Xcode for macOS and iPhone or Android Studio for Android.
Clips on Linux also need FFmpeg. macOS and phones use the system's own video tools.

    rustup target add aarch64-apple-ios aarch64-apple-ios-sim aarch64-linux-android   # phones only
    cd app
    flutter run -d macos        # or linux, or a connected phone
    flutter test                                   # logic, screens and engine bindings
    flutter test integration_test -d <device>      # clips and screens on a real device or simulator

`flutter build` and `flutter run` compile the engine themselves (`hook/build.dart`).

## Layout

- `lib/src/engine/`: the engine interface, its C bindings, and a mock for tests
- `lib/src/state/`: the grid, Auto queue, undo, saving and export
- `lib/src/ui/`: screens. `library_screen.dart` is the grid, `editor_screen.dart` is Auto, Adjust and Crop or Trim
- `packages/pelagrade_media/`: decodes and encodes clips on macOS, iPhone and Android, and opens the phone photo picker

Edits are saved in the app's support folder. Original files are never written to.
