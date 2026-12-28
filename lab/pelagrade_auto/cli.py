"""pelagrade fix ./dive-folder -o ./corrected"""
import argparse
import json
import sys
from pathlib import Path

from . import LOOKS, analyze, auto_edits, render
from .files import load, save
from .video import fix_clip

PHOTOS = {".jpg", ".jpeg"}
CLIPS = {".mp4", ".mov"}


def fix(src, out_dir, look="auto", strength=80, tiff=False):
    lin, meta = load(src)
    e = auto_edits(analyze(lin), look, strength)
    out = Path(out_dir) / (src.stem + (".tif" if tiff else ".jpg"))
    if out.exists() and out.resolve() == src.resolve():
        raise ValueError("output folder must differ from the source folder")
    save(out, render(lin, e), meta, src, e)
    (Path(out_dir) / (src.stem + ".pelagrade.json")).write_text(e.to_json())
    return e


def fix_video(src, out_dir, look="auto", strength=80):
    out = Path(out_dir) / (src.stem + ".mp4")
    if out.exists() and out.resolve() == src.resolve():
        raise ValueError("output folder must differ from the source folder")
    show = lambda n, total: print(f"\r{src.name}: frame {n}/{total}", end="", file=sys.stderr)
    _, summary = fix_clip(src, out, look, strength, progress=show if sys.stderr.isatty() else None)
    out.with_suffix(".pelagrade.json").write_text(json.dumps(summary, indent=2))
    return summary


def main(argv=None):
    p = argparse.ArgumentParser(prog="pelagrade", description=__doc__)
    sub = p.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("fix", help="correct photos and clips automatically")
    f.add_argument("input", type=Path)
    f.add_argument("-o", "--out", type=Path, required=True)
    f.add_argument("--look", choices=["auto", *LOOKS], default="auto")
    f.add_argument("--strength", type=float, default=80)
    f.add_argument("--tiff", action="store_true", help="16-bit TIFF instead of JPEG")
    a = p.parse_args(argv)
    files = [a.input] if a.input.is_file() else sorted(
        x for x in a.input.iterdir() if x.suffix.lower() in PHOTOS | CLIPS)
    if not files:
        sys.exit("no photos or clips found")
    a.out.mkdir(parents=True, exist_ok=True)
    failed = 0
    for x in files:
        try:
            if x.suffix.lower() in CLIPS:
                scenes = fix_video(x, a.out, a.look, a.strength)["scenes"]
                bad = sum(c["check_this_one"] for c in scenes)
                print(f"{x.name}: {len(scenes)} scene(s)" + (f"  CHECK: {bad} unsure" if bad else ""))
                continue
            e = fix(x, a.out, a.look, a.strength, a.tiff)
            flag = f"  CHECK THIS ONE: {', '.join(e.reasons)}" if e.check_this_one else ""
            print(f"{x.name}: {e.look}{flag}")
        except Exception as err:  # one bad file must not stop a dive folder
            failed += 1
            print(f"{x.name}: failed: {err}", file=sys.stderr)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
