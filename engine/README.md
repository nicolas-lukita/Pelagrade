# Pelagrade engine

Rust core for photo and video correction. The app calls it through the C interface in
[include/pelagrade.h](include/pelagrade.h). It has no user interface.

## Build

    cd engine
    cargo build --release        # target/release/libpelagrade.{so,dylib} and the pelagrade command
    cargo test

The library is called `pelagrade` (`libpelagrade.so`, `libpelagrade.dylib`, `libpelagrade.a`).
It has no C dependencies, so phone targets only need `rustup target add` (and the NDK linker for
Android). Desktop video uses the `ffmpeg` and `ffprobe` programs. The engine looks at
`pg_configure`, then PATH, then the usual Homebrew and Linux folders.

## The edits object

    {
      "format": 1,
      "engine": "0.2",
      "kind": "photo",
      "look": "natural",            what is applied; Auto may have chosen it
      "strength": 80,               0..100, how much of Auto to use
      "values": {"exposure": 12},   what each slider shows now: Auto's value plus manual change
      "auto": {"exposure": 8},      Auto's own values (for a clip, the typical value)
      "manual": {"exposure": 4},    changes made by hand
      "geometry": {"crop": [0,0,1,1], "turns": 0, "straighten": 0, "flip": false},
      "trim": null,                 clips: [start, end] in seconds
      "check": false,               Auto was unsure: show "check this one"
      "reasons": [],                why, as short English text
      "measured": { ... }           engine data, do not touch
    }

`values` has an entry for every slider in `pg_info`, so it can drive the interface directly.
On clips Auto's values follow the water over time, and a manual change is added on top of that.

## Usual call order

1. `pg_info` once, to build the sliders and the look picker.
2. For each file: `pg_open`, `pg_auto_start`, poll `pg_job`, `pg_preview` for the grid.
3. While editing: `pg_update` (instant), then `pg_preview`. Drop stale previews: start a new one only
   when the last one is back, always with the newest edits.
4. `pg_export_start`, poll `pg_job`, then `pg_close`.

Undo is a list of edits objects kept by the app.
