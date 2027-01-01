mod common;

use engine::{config::Effort, mip_edit::Options};
use mipprs::{add, levels_to_add, read_dds_header, Alpha, Content, DdsFile};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use texcore::{
    dds::{write_atomic, DdsPixelFormat},
    decode::decode_level_rgba,
    image::code8,
};

type Error = Box<dyn std::error::Error>;
type Pixel = [f32; 4];

fn decode(bytes: &[u8], dds: &DdsFile, i: usize) -> Result<Vec<Pixel>, Error> {
    let (w, h, ref range) = dds.levels[i];
    Ok(decode_level_rgba(
        dds.format,
        w,
        h,
        &bytes[dds.payload_offset()..][range.clone()],
    )?)
}

fn coverage(px: &[Pixel]) -> f64 {
    100. * px.iter().filter(|p| code8(p[3]) >= 128).count() as f64 / px.len() as f64
}

fn difference(author: &[Pixel], ours: &[Pixel], channels: usize) -> [f64; 2] {
    let mut abs = 0.;
    let mut signed = 0.;
    for (a, b) in author.iter().zip(ours) {
        for i in 0..channels {
            let delta = f64::from(code8(b[i])) - f64::from(code8(a[i]));
            abs += delta.abs();
            signed += delta;
        }
    }
    [abs, signed].map(|sum| sum / (channels * ours.len()) as f64)
}

fn angle(a: Pixel, b: Pixel, rebuild_z: bool) -> f64 {
    let direction = |p: Pixel| {
        let [x, y, mut z, _] = p.map(|v| 2. * f64::from(v) - 1.);
        if rebuild_z {
            z = (1. - x * x - y * y).max(0.).sqrt();
        }
        let len = (x * x + y * y + z * z).sqrt();
        if len.is_finite() && len > 0. {
            [x / len, y / len, z / len]
        } else {
            [0., 0., 1.]
        }
    };
    let [x, y, z] = direction(a);
    let [u, v, w] = direction(b);
    (x * u + y * v + z * w).clamp(-1., 1.).acos().to_degrees()
}

fn tga(w: u32, h: u32, author: &[Pixel], ours: &[Pixel], grey: bool) -> Result<Vec<u8>, Error> {
    let mut data = vec![0; 18];
    data[2] = 2;
    data[12..14].copy_from_slice(&u16::try_from(w * 8)?.to_le_bytes());
    data[14..16].copy_from_slice(&u16::try_from(h * 4)?.to_le_bytes());
    data[16] = 24;
    data[17] = 0x20;
    for y in 0..h as usize {
        let start = data.len();
        for side in [author, ours] {
            for p in &side[y * w as usize..(y + 1) * w as usize] {
                let alpha = if grey { p[3].clamp(0., 1.) } else { 1. };
                let bgr = [p[2], p[1], p[0]].map(|c| code8(c * alpha + 0.5 * (1. - alpha)));
                for _ in 0..4 {
                    data.extend_from_slice(&bgr);
                }
            }
        }
        let end = data.len();
        for _ in 0..3 {
            data.extend_from_within(start..end);
        }
    }
    Ok(data)
}

struct Worst {
    score: f64,
    line: String,
    image: Vec<u8>,
}

#[derive(Default)]
struct Group {
    levels: BTreeMap<(u32, u32), Vec<Vec<f64>>>,
    worst: Vec<Worst>,
}

fn compare(
    path: &Path,
    bytes: &[u8],
    below: u32,
    dumps: usize,
    groups: &Mutex<BTreeMap<&str, Group>>,
    skipped_float: &AtomicUsize,
) -> Result<(), Error> {
    use Content::*;
    let Some(content) = common::content(path) else {
        return Ok(());
    };
    let dds = read_dds_header(bytes, bytes.len() as u64)?;
    if matches!(
        dds.format,
        DdsPixelFormat::Bc6hUf16 | DdsPixelFormat::Rgba16f
    ) {
        skipped_float.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    if dds.width.max(dds.height) < 256 || !matches!(levels_to_add(&dds), Ok(0)) {
        return Ok(());
    }
    let keep = dds
        .levels
        .partition_point(|(w, h, _)| (*w).max(*h) >= below);
    if keep == 0 || keep == dds.levels.len() {
        return Ok(());
    }
    let mut prefix = bytes[..dds.payload_offset() + dds.levels[keep].2.start].to_vec();
    prefix[28..32].copy_from_slice(&(keep as u32).to_le_bytes());

    let mut top = 0.;
    let mut runs = Vec::new();
    match content {
        Colour(_) => {
            let px = decode(bytes, &dds, 0)?;
            top = coverage(&px);
            if px.iter().all(|p| code8(p[3]) == 255) {
                runs.push(("colour opaque", Colour(Alpha::Opaque)));
            } else {
                runs.push(("colour with alpha", content));
                if (5.0..=95.0).contains(&top) {
                    runs.push(("cutout", Colour(Alpha::Cutout { threshold: 127 })));
                }
            }
        }
        Normal => runs.push(("normal", content)),
        ModelSpaceNormal => runs.push(("model-space normal", content)),
        Linear => runs.push(("linear", content)),
    }
    let baseline = if matches!(content, Colour(_)) {
        let b = add(&prefix, Linear, Options::new(Effort::Max))?;
        Some((read_dds_header(&b, b.len() as u64)?, b))
    } else {
        None
    };
    let normal = matches!(content, Normal | ModelSpaceNormal);
    let two = matches!(dds.format, DdsPixelFormat::Bc5 | DdsPixelFormat::Rg8);
    let channels = if two { 2 } else { 3 };
    let rebuild_z = two && matches!(content, Normal);
    for (name, mode) in runs {
        let out = add(&prefix, mode, Options::new(Effort::Max))?;
        let new = read_dds_header(&out, out.len() as u64)?;
        for i in keep..dds.levels.len() {
            let (w, h, _) = dds.levels[i];
            let author = decode(bytes, &dds, i)?;
            let ours = decode(&out, &new, i)?;
            let mut values = difference(&author, &ours, channels).to_vec();
            if normal {
                values.push(
                    author
                        .iter()
                        .zip(&ours)
                        .map(|(&a, &b)| angle(a, b, rebuild_z))
                        .sum::<f64>()
                        / ours.len() as f64,
                );
            }
            if let Some((header, b)) = &baseline {
                values.extend(difference(&author, &decode(b, header, i)?, channels));
            }
            if matches!(mode, Colour(Alpha::Cutout { .. })) {
                values.extend([coverage(&ours) - top, coverage(&author) - top]);
            }
            let mut groups = groups.lock().unwrap();
            let group = groups.entry(name).or_default();
            if i == keep {
                let score = if normal { values[2] } else { values[0] };
                let line = format!(
                    "{}x{} -> {w}x{h} {:?}  {values:.2?}  {}",
                    dds.width,
                    dds.height,
                    dds.format,
                    path.display()
                );
                let rank = group
                    .worst
                    .partition_point(|f| f.score > score || (f.score == score && f.line < line));
                if rank < 10.max(dumps) {
                    let image = if rank < dumps {
                        tga(
                            w,
                            h,
                            &author,
                            &ours,
                            matches!(mode, Colour(Alpha::Blend | Alpha::Cutout { .. })),
                        )?
                    } else {
                        Vec::new()
                    };
                    group.worst.insert(rank, Worst { score, line, image });
                    group.worst.truncate(10.max(dumps));
                }
            }
            let columns = group
                .levels
                .entry((w, h))
                .or_insert_with(|| vec![Vec::new(); values.len()]);
            for (column, value) in columns.iter_mut().zip(values) {
                column.push(value);
            }
        }
    }
    Ok(())
}

fn report(name: &str, group: Group, dump: Option<&Path>, n: usize) -> Result<(), Error> {
    let extra: &[&str] = match name {
        "normal" | "model-space normal" => &["angle deg"],
        "cutout" => &["linear MAE", "linear bias", "ours pp", "author pp"],
        "linear" => &[],
        _ => &["linear MAE", "linear bias"],
    };
    print!("\n{name}\n{:<11}{:>6}", "level", "files");
    for label in ["MAE", "bias"].iter().chain(extra) {
        print!("  {label:^15}");
    }
    println!();
    for ((w, h), columns) in group.levels.into_iter().rev() {
        let count = columns[0].len();
        print!("{:<11}{count:6}", format!("{w}x{h}"));
        for mut col in columns {
            col.sort_unstable_by(f64::total_cmp);
            let median = (col[(count - 1) / 2] + col[count / 2]) / 2.;
            let p95 = col[(95 * count).div_ceil(100) - 1];
            print!("  {median:7.2}/{p95:<7.2}");
        }
        println!();
    }
    println!("Worst files at the largest dropped level");
    for (i, file) in group.worst.iter().enumerate() {
        if i < 10 {
            println!("{:2}  {}", i + 1, file.line);
        }
        if let Some(dir) = dump.filter(|_| i < n) {
            write_atomic(
                &dir.join(format!("{}-{:02}.tga", name.replace(' ', "-"), i + 1)),
                &file.image,
            )?;
        }
    }
    Ok(())
}

fn dump_folder(root: &Path, path: &Path) -> Result<PathBuf, Error> {
    let root = root.canonicalize()?;
    let path = std::path::absolute(path)?;
    let ancestor = path
        .ancestors()
        .find(|p| p.exists())
        .ok_or("missing dump parent")?;
    if ancestor.canonicalize()?.starts_with(&root) {
        return Err("dump folder must be outside the scanned folder".into());
    }
    fs::create_dir_all(&path)?;
    let path = path.canonicalize()?;
    if path.starts_with(root) {
        return Err("dump folder must be outside the scanned folder".into());
    }
    Ok(path)
}

fn main() -> Result<(), Error> {
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(
        args.next()
            .ok_or("quality <folder> [--seconds 55] [--below 64] [--dump <folder> <n>]")?,
    );
    let (mut seconds, mut below) = (55, 64);
    let (mut dump, mut n) = (None, 0);
    while let Some(arg) = args.next() {
        let value = args.next().ok_or("missing option value")?;
        match arg.to_str() {
            Some("--seconds") => seconds = value.to_string_lossy().parse()?,
            Some("--below") => below = value.to_string_lossy().parse()?,
            Some("--dump") => {
                dump = Some(PathBuf::from(value));
                n = args
                    .next()
                    .ok_or("missing dump count")?
                    .to_string_lossy()
                    .parse()?;
            }
            _ => return Err(format!("unknown option {arg:?}").into()),
        }
    }
    let dump = dump.map(|d| dump_folder(&root, &d)).transpose()?;
    let groups = Mutex::new(BTreeMap::new());
    let skipped_float = AtomicUsize::new(0);
    let start = Instant::now();
    common::walk(
        root,
        || start.elapsed() >= Duration::from_secs(seconds),
        |_| {},
        |path, bytes| {
            if let Err(e) = compare(path, bytes, below, n, &groups, &skipped_float) {
                eprintln!("{}  {e}", path.display());
            }
        },
    )?;
    println!("skipped float files: {}", skipped_float.into_inner());
    println!("Median/p95 across files. RGB error and signed bias (ours - author) in 8-bit codes.");
    println!("Coverage relative to top in percentage points. Worst by MAE or normal angle.");
    for (name, group) in groups.into_inner().unwrap() {
        report(name, group, dump.as_deref(), n)?;
    }
    Ok(())
}
