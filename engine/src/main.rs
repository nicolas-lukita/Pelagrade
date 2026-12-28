//! pelagrade fix ./dive-folder -o ./corrected
use pelagrade::{edits::Edits, engine, tuning};
use serde_json::json;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

const HELP: &str = "Pelagrade: automatic underwater color correction

  pelagrade fix <file or folder>... -o <output folder> [options]

  --look auto|natural|vivid|deep_blue|macro   default auto
  --strength 0..100                           default 80
  --photo jpeg|tiff|png                       default jpeg
  --video hevc|prores                         default hevc
  --edits <folder>    use edit files (name.pelagrade.json) from here instead of Auto
  --tuning <file>     try other Auto values, same layout as src/tuning.json
  --again             redo files that already have a result (default: skip them)

Originals are never changed. Run the same command again to continue after a stop.";

fn main() {
    let mut inputs: Vec<PathBuf> = vec![];
    let (mut out, mut edits_dir, mut again) = (None::<PathBuf>, None::<PathBuf>, false);
    let (mut look, mut strength, mut photo, mut video) = ("auto".to_string(), 80.0, "jpeg".to_string(), "hevc".to_string());
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("fix") {
        println!("{HELP}");
        return;
    }
    while let Some(a) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| quit(&format!("{a} needs a value")));
        match a.as_str() {
            "-o" | "--out" => out = Some(value().into()),
            "--look" => look = value(),
            "--strength" => strength = value().parse().unwrap_or_else(|_| quit("--strength must be a number")),
            "--photo" => photo = value(),
            "--video" => video = value(),
            "--edits" => edits_dir = Some(value().into()),
            "--tuning" => {
                let s = std::fs::read_to_string(value()).unwrap_or_else(|e| quit(&e.to_string()));
                let v = serde_json::from_str(&s).unwrap_or_else(|e| quit(&e.to_string()));
                tuning::set(&v).unwrap_or_else(|e| quit(&e.to_string()));
            }
            "--again" => again = true,
            _ if a.starts_with('-') => quit(&format!("unknown option {a}")),
            _ => inputs.push(a.into()),
        }
    }
    let Some(out) = out else { quit("choose an output folder with -o") };
    let ext = match photo.as_str() {
        "jpeg" => "jpg",
        "tiff" => "tif",
        "png" => "png",
        _ => quit("--photo must be jpeg, tiff or png"),
    };
    let video_ext = match video.as_str() {
        "hevc" => "mp4",
        "prores" => "mov",
        _ => quit("--video must be hevc or prores"),
    };
    let mut files = vec![];
    for i in &inputs {
        if i.is_dir() {
            let d = std::fs::read_dir(i).unwrap_or_else(|e| quit(&format!("{}: {e}", i.display())));
            files.extend(d.flatten().map(|f| f.path()).filter(|p| known(p)));
        } else {
            files.push(i.clone());
        }
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        quit("no photos or clips found");
    }
    if let Err(e) = std::fs::create_dir_all(&out) {
        quit(&e.to_string());
    }

    let mut failed = 0;
    let mut used = std::collections::HashSet::new();
    for (n, f) in files.iter().enumerate() {
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let kind = if engine::is_clip(f) { video_ext } else { ext };
        let mut stem = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        // A photo and a clip, or files from two folders, can share a name.
        while !used.insert(stem.to_lowercase()) {
            stem.push_str("-2");
        }
        let target = out.join(format!("{stem}.{kind}"));
        let head = format!("[{}/{}] {name}", n + 1, files.len());
        if target.exists() && !again {
            println!("{head}: already done");
            continue;
        }
        let side = |d: &Path| d.join(format!("{stem}.pelagrade.json"));
        let show = |what: &str, p: f32| {
            if std::io::stderr().is_terminal() {
                eprint!("\r{head}: {what} {:3.0}%  ", p * 100.0);
                let _ = std::io::stderr().flush();
            }
            true
        };
        let work = || -> pelagrade::error::Result<Edits> {
            let m = engine::open(f)?;
            let id = m.info()["media"].as_u64().unwrap_or(0);
            let r = (|| {
                let saved = edits_dir.as_ref().map(|d| side(d)).filter(|p| p.exists());
                let e = match saved {
                    Some(p) => Edits::parse(&std::fs::read_to_string(p)?)?,
                    None => m.auto(&json!({"look": look, "strength": strength}), &|p| show("reading", p))?,
                };
                let format = if engine::is_clip(f) { &video } else { &photo };
                let o = json!({"path": target.to_string_lossy(), "format": format, "overwrite": again});
                engine::export(&m, &e, &o, &|p| show("saving", p))?;
                std::fs::write(side(&out), serde_json::to_string_pretty(&e.json())?)?;
                Ok(e)
            })();
            engine::close(id);
            r
        };
        let result = work();
        if std::io::stderr().is_terminal() {
            eprint!("\r");
        }
        match result {
            Ok(e) if e.check => println!("{head}: {}  CHECK THIS ONE: {}", e.look, e.reasons.join(", ")),
            Ok(e) => println!("{head}: {}", e.look),
            Err(e) => {
                failed += 1;
                println!("{head}: failed: {e}");
            }
        }
    }
    if failed > 0 {
        quit(&format!("{failed} of {} files failed", files.len()));
    }
}

fn known(p: &Path) -> bool {
    let e = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let hidden = p.file_name().and_then(|n| n.to_str()).map_or(true, |n| n.starts_with('.'));
    !hidden && (["jpg", "jpeg", "png", "tif", "tiff"].contains(&e.as_str()) || engine::is_clip(p))
}

fn quit(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}
