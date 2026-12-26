//! Pictures for the desktop in 4K and 8K, from the public search of wallhaven.cc.
//!
//! Only the category or the words that were typed are sent. Every address is built here from a
//! checked id, so an answer cannot point the download anywhere else.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde::Deserialize;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;

use crate::style::Rgb;
use crate::{backup, exec};

pub struct Category {
    pub name: &'static str,
    /// Results of several searches are mixed.
    queries: &'static [&'static str],
}

macro_rules! photos {
    ($q:literal) => { concat!($q, " -digital -artwork -drawing -painting -comics -cartoon -anime -women -\"video games\"") };
}
macro_rules! mixed {
    ($q:literal) => { concat!($q, " -cartoon -comics -meme -memes -Pepe -anime -women") };
}

pub static CATEGORIES: &[Category] = &[
    Category { name: "Cars", queries: &[photos!("\"sports car\""), photos!("supercars")] },
    Category { name: "Motorcycles", queries: &[photos!("+motorcycle +vehicle")] },
    Category { name: "Weapons", queries: &[photos!("rifle"), photos!("pistol")] },
    Category { name: "Aircraft", queries: &[photos!("jet fighter"), photos!("aircraft")] },
    Category { name: "Nature", queries: &[photos!("+nature +landscape")] },
    Category { name: "Forest", queries: &[photos!("+forest +nature")] },
    Category { name: "Sea", queries: &[photos!("+beach"), photos!("+sea")] },
    Category { name: "Space", queries: &[photos!("NASA"), photos!("+galaxy")] },
    Category { name: "Cities", queries: &[photos!("+city +night"), photos!("+cityscape")] },
    Category { name: "Animals", queries: &[photos!("wildlife"), photos!("+animals")] },
    Category { name: "Coding", queries: &[mixed!("programming"), mixed!("coding")] },
    Category { name: "Hackers", queries: &[mixed!("hacker"), mixed!("matrix")] },
    Category { name: "Hardware", queries: &[photos!("hardware"), photos!("keyboard")] },
    Category { name: "Cyberpunk", queries: &[mixed!("cyberpunk")] },
    Category { name: "Abstract", queries: &[mixed!("+abstract")] },
    Category { name: "Games", queries: &[mixed!("+\"video games\"")] },
];

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Find {
    /// Index in `CATEGORIES`.
    Category(usize),
    Words(String),
}

#[derive(Clone, Debug)]
pub struct Photo {
    /// Six or so letters and digits; checked.
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    png: bool,
}

impl Photo {
    pub fn page(&self) -> String {
        format!("https://wallhaven.cc/w/{}", self.id)
    }

    fn name(&self) -> String {
        format!("wallhaven-{}.{}", self.id, if self.png { "png" } else { "jpg" })
    }

    fn url(&self) -> String {
        format!("https://w.wallhaven.cc/full/{}/{}", &self.id[..2], self.name())
    }

    fn small(&self) -> String {
        format!("https://th.wallhaven.cc/lg/{}/{}.jpg", &self.id[..2], self.id)
    }

    /// Whether this path is the picture saved by WinForge.
    pub fn is_at(&self, path: &str) -> bool {
        path.ends_with(&self.name())
    }

    pub fn is_8k(&self) -> bool {
        self.width >= 7680
    }

    #[cfg(test)]
    pub fn sample(id: &str, width: u32, height: u32) -> Self {
        Self { id: id.into(), width, height, bytes: 9_000_000, png: false }
    }
}

/// A small picture, and an accent colour that goes with it.
pub struct Small {
    pub size: [usize; 2],
    pub rgb: Vec<u8>,
    pub accent: Rgb,
}

fn curl() -> Result<PathBuf, String> {
    let exe = exec::sys32("curl.exe");
    if exe.is_file() { Ok(exe) } else { Err("This Windows version has no curl.exe, which is needed for downloads. Update Windows and try again.".into()) }
}

fn get(url: &str, query: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    let mut args: Vec<String> = ["-sS", "--proto", "=https", "--max-time", "25", "--max-filesize", "4000000", "-A", "WinForge", "-w", "%{stderr}%{http_code}", "-G"].map(String::from).into();
    for (k, v) in query {
        args.extend(["--data-urlencode".into(), format!("{k}={v}")]);
    }
    args.push(url.into());
    let (code, out, err) = exec::capture(&curl()?, &args).map_err(|e| format!("cannot start curl.exe: {e}"))?;
    match (code, err.trim().rsplit(|c: char| !c.is_ascii_digit()).next().unwrap_or_default()) {
        (0, "200") => Ok(out),
        (0, "429") => Err("Too many searches in one minute. Wait a little and try again.".into()),
        (0, http) => Err(format!("The picture service answered with error {http}. Try again later.")),
        _ => Err("The picture service cannot be reached. Check your internet connection.".into()),
    }
}

#[derive(Deserialize)]
struct Answer {
    data: Vec<Item>,
    meta: Meta,
}
#[derive(Deserialize)]
struct Item {
    id: String,
    purity: String,
    dimension_x: u32,
    dimension_y: u32,
    file_size: u64,
    file_type: String,
}
#[derive(Deserialize)]
struct Meta {
    current_page: u32,
    last_page: u32,
}

fn parse(json: &[u8]) -> Result<(Vec<Photo>, bool), String> {
    let a: Answer = serde_json::from_slice(json).map_err(|_| "The picture service sent an answer that WinForge does not understand.".to_owned())?;
    let list = a.data.into_iter().filter(|i| {
        i.purity == "sfw"
            && (4..=12).contains(&i.id.len())
            && i.id.bytes().all(|b| b.is_ascii_alphanumeric())
            && matches!(i.file_type.as_str(), "image/jpeg" | "image/png")
            && i.file_size <= MAX_BYTES
    }).map(|i| Photo { png: i.file_type == "image/png", id: i.id, width: i.dimension_x, height: i.dimension_y, bytes: i.file_size }).collect();
    Ok((list, a.meta.current_page < a.meta.last_page))
}

/// One page of pictures, most liked first, and whether there are more.
pub fn search(find: &Find, only_8k: bool, page: u32) -> Result<(Vec<Photo>, bool), String> {
    let words;
    let queries: &[&str] = match find {
        Find::Category(i) => CATEGORIES.get(*i).ok_or("unknown category")?.queries,
        Find::Words(w) => {
            words = [w.as_str()];
            &words
        }
    };
    let page = page.to_string();
    let answers: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = queries.iter().map(|q| s.spawn(|| {
            parse(&get("https://wallhaven.cc/api/v1/search", &[
                ("q", q),
                // General pictures only, no anime or people, and nothing unsafe.
                ("categories", "100"),
                ("purity", "100"),
                ("atleast", if only_8k { "7680x4320" } else { "3840x2160" }),
                ("ratios", "landscape"),
                ("sorting", "favorites"),
                ("page", &page),
            ])?)
        })).collect();
        runs.into_iter().map(|r| r.join().unwrap_or_else(|_| Err("internal error".into()))).collect()
    });
    if let Some(e) = answers.iter().find_map(|a| a.as_ref().err())
        && answers.iter().all(Result::is_err)
    {
        return Err(e.clone());
    }
    let lists: Vec<_> = answers.into_iter().flatten().collect();
    let more = lists.iter().any(|l| l.1);
    // Take turns, so that both searches show at the top.
    let mut seen = std::collections::HashSet::new();
    let longest = lists.iter().map(|l| l.0.len()).max().unwrap_or(0);
    let mixed = (0..longest).flat_map(|i| lists.iter().filter_map(move |l| l.0.get(i))).filter(|p| seen.insert(p.id.clone())).cloned().collect();
    Ok((mixed, more))
}

/// Load small versions, six at a time. Stops when `done` returns false.
pub fn small(list: &[Photo], done: &(dyn Fn(&Photo, Small) -> bool + Sync)) {
    let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                while let Some(p) = list.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    // A picture that fails stays an empty card; the full one may still work.
                    if let Some(s) = get(&p.small(), &[]).ok().and_then(|b| decode(&b))
                        && !done(p, s)
                    {
                        stop.store(true, Ordering::Relaxed);
                    }
                }
            });
        }
    });
}

fn decode(bytes: &[u8]) -> Option<Small> {
    let mut d = JpegDecoder::new(ZCursor::new(bytes));
    d.decode_headers().ok()?;
    let i = d.info()?;
    let (w, h) = (usize::from(i.width), usize::from(i.height));
    if w * h == 0 || w * h > 1_000_000 {
        return None;
    }
    let px = d.decode().ok()?;
    let rgb = match px.len() / (w * h) {
        3 => px,
        1 => px.iter().flat_map(|&v| [v; 3]).collect(),
        _ => return None,
    };
    (rgb.len() == w * h * 3).then(|| Small { size: [w, h], accent: accent(&rgb), rgb })
}

/// The strongest colour of a picture, dark enough for white text.
fn accent(rgb: &[u8]) -> Rgb {
    const HUES: usize = 24;
    let mut bins = [[0.0f32; 4]; HUES];
    for p in rgb.as_chunks::<3>().0.iter().step_by(7) {
        let c = p.map(|v| f32::from(v) / 255.0);
        let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        let span = max - min;
        if span < 0.12 {
            continue;
        }
        let hue = if max == c[0] { ((c[1] - c[2]) / span).rem_euclid(6.0) } else if max == c[1] { (c[2] - c[0]) / span + 2.0 } else { (c[0] - c[1]) / span + 4.0 };
        let b = &mut bins[(hue / 6.0 * HUES as f32) as usize % HUES];
        let w = span * span;
        for i in 0..3 {
            b[i] += c[i] * w;
        }
        b[3] += w;
    }
    let best = bins.iter().max_by(|a, b| a[3].total_cmp(&b[3])).filter(|b| b[3] > 0.5);
    // Grey pictures get a calm blue-grey.
    let Some(b) = best else { return [0x5F, 0x6B, 0x7A] };
    let mut c: [f32; 3] = std::array::from_fn(|i| b[i] / b[3]);
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    // Stretch towards full colour, then set the brightness by how bright it looks.
    c = c.map(|v| ((v - min * 0.7) / (max - min * 0.7)).clamp(0.0, 1.0));
    let light = |c: [f32; 3]| 0.2126 * c[0].powf(2.2) + 0.7152 * c[1].powf(2.2) + 0.0722 * c[2].powf(2.2);
    let k = (0.17 / light(c)).powf(1.0 / 2.2).min(0.88);
    c.map(|v| (v * k * 255.0).round() as u8)
}

const MAX_BYTES: u64 = 90_000_000;

/// Fetch the full picture, unless it is already here.
pub fn download(p: &Photo, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<PathBuf, String> {
    let dir = backup::data_dir().join("wallpapers");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let file = dir.join(p.name());
    fetch(p, &file, cancel, progress)?;
    Ok(file)
}

fn fetch(p: &Photo, file: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<(), String> {
    if check(p, file).is_ok() {
        return Ok(());
    }
    let tmp = file.with_extension("tmp");
    let args = ["--proto", "=https", "--fail", "--connect-timeout", "20", "--max-time", "600", "--max-filesize", &MAX_BYTES.to_string(), "-A", "WinForge", "-o", &tmp.to_string_lossy(), &p.url()].map(str::to_owned);
    // The first column of curl's progress lines is the percentage.
    let code = exec::stream_until(&curl()?, &args, cancel, &mut |l| {
        if let Some(n) = l.split_whitespace().next().and_then(|n| n.parse::<f32>().ok()) {
            progress((n / 100.0).clamp(0.0, 1.0));
        }
    });
    let result = match code {
        Ok(0) => check(p, &tmp).and_then(|()| std::fs::rename(&tmp, file).map_err(|e| format!("cannot write {}: {e}", file.display()))),
        Ok(c) => Err(format!("Nothing was changed: the picture could not be downloaded (curl code {c}). Check your internet connection and the free space.")),
        Err(e) => Err(format!("Nothing was changed: the download was stopped ({e})")),
    };
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// The file must be the picture that was promised, not an error page or half a download.
fn check(p: &Photo, file: &Path) -> Result<(), String> {
    let bad = |e: io::Error| format!("cannot read {}: {e}", file.display());
    let bytes = std::fs::read(file).map_err(bad)?;
    let size = if p.png {
        png::Decoder::new(io::Cursor::new(&bytes)).read_info().ok().map(|r| (r.info().width, r.info().height))
    } else {
        let mut d = JpegDecoder::new(ZCursor::new(&bytes));
        d.decode_headers().ok().and_then(|()| d.info()).map(|i| (u32::from(i.width), u32::from(i.height)))
    };
    if bytes.len() as u64 == p.bytes && size == Some((p.width, p.height)) {
        Ok(())
    } else {
        Err("Nothing was changed: the downloaded file is not the expected picture. Try again or choose another one.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_checked() {
        let item = |id: &str, purity: &str, kind: &str| format!(r#"{{"id":"{id}","purity":"{purity}","dimension_x":7680,"dimension_y":4320,"file_size":5,"file_type":"{kind}","path":"https://evil.example/x.exe"}}"#);
        let json = format!(r#"{{"data":[{},{},{},{},{}],"meta":{{"current_page":1,"last_page":3}}}}"#,
            item("abc123", "sfw", "image/png"), item("../../x", "sfw", "image/png"), item("abc124", "nsfw", "image/png"), item("abc125", "sfw", "text/html"), item("a", "sfw", "image/jpeg"));
        let (list, more) = parse(json.as_bytes()).unwrap();
        assert!(more && list.len() == 1);
        assert_eq!(list[0].url(), "https://w.wallhaven.cc/full/ab/wallhaven-abc123.png");
        assert!(list[0].is_8k() && list[0].is_at(r"C:\ProgramData\WinForge\wallpapers\wallhaven-abc123.png"));
        assert!(parse(b"<html>").is_err());
    }

    #[test]
    fn accent_carries_white_text() {
        for c in [[250, 40, 30], [40, 250, 60], [30, 60, 250], [250, 240, 60], [128, 128, 128], [20, 60, 70]] {
            let a = accent(&c.repeat(4000)).map(|v| (f32::from(v) / 255.0).powf(2.2));
            let white = 1.05 / (0.2126 * a[0] + 0.7152 * a[1] + 0.0722 * a[2] + 0.05);
            assert!(white >= 4.0, "{c:?}: {white}");
        }
        let red = accent(&[250, 40, 30].repeat(4000));
        assert!(red[0] > 150 && red[1] < 60, "{red:?}");
    }

    /// Uses the internet: one search, one small picture and one full download to a temporary folder.
    #[test]
    fn live_search_and_download() {
        let (list, _) = search(&Find::Category(7), true, 1).unwrap();
        assert!(!list.is_empty() && list.iter().all(|p| p.is_8k()));
        let p = list.iter().min_by_key(|p| p.bytes).unwrap();
        let got = std::sync::Mutex::new(Vec::new());
        small(std::slice::from_ref(p), &|_, s| {
            got.lock().unwrap().push(s.size);
            true
        });
        assert_eq!(got.into_inner().unwrap().len(), 1);
        let file = std::env::temp_dir().join(format!("winforge-test-{}", p.name()));
        let _ = std::fs::remove_file(&file);
        let mut last = 0.0;
        fetch(p, &file, &AtomicBool::new(false), &mut |f| last = f).unwrap();
        println!("{} {}x{} {} bytes, progress {last}", p.id, p.width, p.height, p.bytes);
        assert!(last > 0.0 && check(p, &file).is_ok());
        std::fs::write(&file, b"<html>").unwrap();
        assert!(check(p, &file).is_err());
        std::fs::remove_file(&file).unwrap();
        let stop = fetch(p, &file, &AtomicBool::new(true), &mut |_| {});
        assert!(stop.is_err() && !file.exists() && !file.with_extension("tmp").exists());
    }
}
