//! Carry camera information over to exported files.
//!
//! JPEG and PNG get the original EXIF block with three fixes: upright orientation, the new
//! pixel size, and no embedded thumbnail (it would show the old colors). TIFF stores its
//! entries itself, so they are copied one by one in the original byte order.
use crate::error::Result;
use std::io::Write;
use std::path::Path;

#[derive(Clone)]
pub struct Exif {
    raw: Vec<u8>,
    big: bool,
}

struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    /// Position of the 12-byte record.
    at: usize,
}

const SIZES: [usize; 13] = [0, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8];
const ORIENTATION: u16 = 0x0112;
const EXIF_IFD: u16 = 0x8769;
const GPS_IFD: u16 = 0x8825;
const INTEROP: u16 = 0xA005;
const MAKER_NOTE: u16 = 0x927C;

impl Exif {
    pub fn parse(block: &[u8]) -> Option<Exif> {
        let raw = block.strip_prefix(b"Exif\0\0").unwrap_or(block).to_vec();
        let big = match raw.get(..4)? {
            [b'M', b'M', 0, 42] => true,
            [b'I', b'I', 42, 0] => false,
            _ => return None,
        };
        let e = Exif { raw, big };
        e.entries(e.u32(4)? as usize)?;
        Some(e)
    }
    pub fn big_endian(&self) -> bool {
        self.big
    }
    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.raw.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    }
    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.raw.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
    }
    fn entries(&self, ifd: usize) -> Option<Vec<Entry>> {
        let n = self.u16(ifd)? as usize;
        (0..n)
            .map(|i| {
                let at = ifd + 2 + 12 * i;
                self.raw.get(at..at + 12)?;
                Some(Entry { tag: self.u16(at)?, kind: self.u16(at + 2)?, count: self.u32(at + 4)?, at })
            })
            .collect()
    }
    fn main(&self) -> Vec<Entry> {
        self.u32(4).and_then(|o| self.entries(o as usize)).unwrap_or_default()
    }
    fn sub(&self, tag: u16) -> Vec<Entry> {
        let at = self.main().iter().find(|e| e.tag == tag).and_then(|e| self.u32(e.at + 8));
        at.and_then(|o| self.entries(o as usize)).unwrap_or_default()
    }
    pub fn orientation(&self) -> u16 {
        self.main().iter().find(|e| e.tag == ORIENTATION).and_then(|e| self.u16(e.at + 8)).unwrap_or(1)
    }
    fn data(&self, e: &Entry) -> Option<&[u8]> {
        let n = SIZES.get(e.kind as usize)?.checked_mul(e.count as usize)?;
        let at = if n <= 4 { e.at + 8 } else { self.u32(e.at + 8)? as usize };
        self.raw.get(at..at.checked_add(n)?)
    }
    fn b16(&self, v: u16) -> [u8; 2] {
        if self.big { v.to_be_bytes() } else { v.to_le_bytes() }
    }
    fn b32(&self, v: u32) -> [u8; 4] {
        if self.big { v.to_be_bytes() } else { v.to_le_bytes() }
    }

    pub fn for_export(&self, w: usize, h: usize) -> Vec<u8> {
        let mut out = self.raw.clone();
        let mut put = |e: &Entry, v: u32| {
            let at = e.at + 8;
            match e.kind {
                3 => out[at..at + 2].copy_from_slice(&self.b16(v.min(65535) as u16)),
                4 => out[at..at + 4].copy_from_slice(&self.b32(v)),
                _ => {}
            }
        };
        let main = self.main();
        for e in &main {
            match e.tag {
                ORIENTATION => put(e, 1),
                0x0100 => put(e, w as u32),
                0x0101 => put(e, h as u32),
                _ => {}
            }
        }
        for e in self.sub(EXIF_IFD) {
            match e.tag {
                0xA002 => put(&e, w as u32),
                0xA003 => put(&e, h as u32),
                _ => {}
            }
        }
        // The pointer after the first directory leads to the thumbnail.
        if let Some(o) = self.u32(4) {
            let next = o as usize + 2 + 12 * main.len();
            if next + 4 <= out.len() {
                out[next..next + 4].fill(0);
            }
        }
        out
    }
}

type Tag = (u16, u16, u32, Vec<u8>);

/// Uncompressed 16-bit RGB TIFF with camera information, GPS and color profile.
pub fn write_tiff(path: &Path, w: usize, h: usize, pixels: &[u8], icc: &[u8], exif: Option<&Exif>, big: bool) -> Result<()> {
    let b16 = |v: u16| if big { v.to_be_bytes() } else { v.to_le_bytes() }.to_vec();
    let b32 = |v: u32| if big { v.to_be_bytes() } else { v.to_le_bytes() }.to_vec();
    let short = |tag, v: u16| -> Tag { (tag, 3, 1, b16(v)) };
    let long = |tag, v: u32| -> Tag { (tag, 4, 1, b32(v)) };

    let data_at = 8u32;
    let mut extra: Vec<u8> = vec![];
    let base = data_at as usize + pixels.len() + pixels.len() % 2;
    // Lay out one directory with its long values, and return where it starts.
    let mut directory = |mut tags: Vec<Tag>| -> u32 {
        tags.sort_by_key(|t| t.0);
        tags.dedup_by_key(|t| t.0);
        let mut dir = b16(tags.len() as u16);
        let start = extra.len();
        let mut tail = start + 2 + 12 * tags.len() + 4;
        let mut long_values = vec![];
        for (tag, kind, count, v) in &tags {
            dir.extend(b16(*tag));
            dir.extend(b16(*kind));
            dir.extend(b32(*count));
            if v.len() <= 4 {
                let mut v = v.clone();
                v.resize(4, 0);
                dir.extend(v);
            } else {
                dir.extend(b32((base + tail) as u32));
                long_values.extend(v);
                tail += v.len();
                if v.len() % 2 == 1 {
                    long_values.push(0);
                    tail += 1;
                }
            }
        }
        dir.extend(b32(0));
        extra.extend(dir);
        extra.extend(long_values);
        (base + start) as u32
    };

    let mut main: Vec<Tag> = vec![
        long(0x0100, w as u32),
        long(0x0101, h as u32),
        (0x0102, 3, 3, [b16(16), b16(16), b16(16)].concat()),
        short(0x0103, 1),
        short(0x0106, 2),
        long(0x0111, data_at),
        short(ORIENTATION, 1),
        short(0x0115, 3),
        long(0x0116, h as u32),
        long(0x0117, pixels.len() as u32),
        short(0x011C, 1),
        (0x8773, 7, icc.len() as u32, icc.to_vec()),
    ];
    if let Some(x) = exif {
        let copy = |e: &Entry| x.data(e).map(|d| (e.tag, e.kind, e.count, d.to_vec()));
        // Description, maker, model, resolution, software, date, artist, copyright.
        let keep = [0x010E, 0x010F, 0x0110, 0x011A, 0x011B, 0x0128, 0x0131, 0x0132, 0x013B, 0x8298];
        main.extend(x.main().iter().filter(|e| keep.contains(&e.tag)).filter_map(copy));
        let mut sub: Vec<Tag> = x.sub(EXIF_IFD).iter().filter(|e| ![INTEROP, MAKER_NOTE].contains(&e.tag)).filter_map(copy).collect();
        for t in &mut sub {
            match t.0 {
                0xA002 => *t = long(0xA002, w as u32),
                0xA003 => *t = long(0xA003, h as u32),
                _ => {}
            }
        }
        if !sub.is_empty() {
            main.push(long(EXIF_IFD, directory(sub)));
        }
        let gps: Vec<Tag> = x.sub(GPS_IFD).iter().filter_map(copy).collect();
        if !gps.is_empty() {
            main.push(long(GPS_IFD, directory(gps)));
        }
    }
    let first = directory(main);

    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(if big { b"MM\0\x2a" } else { b"II\x2a\0" })?;
    f.write_all(&b32(first))?;
    f.write_all(pixels)?;
    if pixels.len() % 2 == 1 {
        f.write_all(&[0])?;
    }
    f.write_all(&extra)?;
    f.flush()?;
    Ok(())
}
