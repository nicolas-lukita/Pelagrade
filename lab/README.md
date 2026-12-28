# Pelagrade lab

Python prototype of Auto for photos (milestone 1) and video (milestone 2).
It proves the color math before it is ported to the Rust engine.

## Run it

Needs Python 3.10+ and, for video, FFmpeg with libx265.

    cd lab
    python3 -m venv .venv && . .venv/bin/activate
    pip install -e '.[test]'
    pelagrade fix ./dive-folder -o ./corrected
    pelagrade fix ./dive-folder -o ./corrected --look vivid --strength 60
    pytest

Originals are never changed. Each result gets a `.pelagrade.json` edit file beside it.
Looks: natural, vivid, deep_blue, macro (`auto` picks natural or macro).

## Files

- `analyze.py` measures the water on a 512 px copy: open water, strobe light, cast, haze, confidence
- `edits.py` turns the measurements into slider values
- `render.py` applies the sliders at full size
- `video.py` measures a whole clip, finds cuts, smooths over about 5 seconds, renders 10-bit HEVC
- `files.py`, `cli.py`, `color.py` handle files, the command line and color conversion

## Known gaps

- Values are not tuned on camera originals yet, and there is no comparison with other apps yet.
- Video has only been tested on generated clips, not on Osmo footage.
- The TIFF export has no EXIF or color profile yet. JPEG export keeps EXIF.
- Video quality is set by CRF 16, not matched to the source bitrate.
- Variable frame rate clips are converted to a constant rate.
- D-Log M is not supported.
