use mipprs::facts::{Place, Probe};
use mipprs::files::{head, Files, Heads};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::Duration;
use tempfile::tempdir;
use texcore::dds::{
    dds_bytes, dds_bytes_cube, level_size, resolve_header, DdsDesc, Format, HeaderForm,
};
use vfs::bsa_write::{write_archive, Body, Entry, Layout, Tally};

fn desc(format: Format, width: u32, height: u32) -> DdsDesc {
    let srgb = format == Format::Bc7;
    DdsDesc {
        width,
        height,
        format,
        srgb,
        header: resolve_header(format, srgb, HeaderForm::Auto),
    }
}

fn texture(format: Format) -> Vec<u8> {
    dds_bytes(
        &desc(format, 8, 4),
        &[
            vec![0; level_size(format, 8, 4)],
            vec![0; level_size(format, 4, 2)],
        ],
    )
    .unwrap()
}

fn loose(root: &Path) -> Place {
    Place {
        root: root.into(),
        in_archive: false,
    }
}

fn archive(root: &Path, bytes: &[u8]) -> Place {
    let path = root.join("mod.bsa");
    let mut tally = Tally::new(Layout {
        embed_names: false,
        ..Layout::TEXTURES
    });
    tally
        .add(Entry {
            name: r"Textures\Rock.DDS".into(),
            body: Body::Stored {
                len: bytes.len() as u32,
            },
        })
        .unwrap();
    write_archive(&mut File::create(&path).unwrap(), &tally, |_, out| {
        out.write_all(bytes)
    })
    .unwrap();
    Place {
        root: path,
        in_archive: true,
    }
}

#[test]
fn loose_and_archived_files_read_the_same() {
    let dir = tempdir().unwrap();
    let bytes = texture(Format::Bc1);
    let packed = archive(dir.path(), &bytes);
    let name = "textures/rock.dds";
    fs::create_dir(dir.path().join("textures")).unwrap();
    fs::write(dir.path().join(name), &bytes).unwrap();
    let files = Files::new();
    let a = files.read(&loose(dir.path()), name).unwrap();
    let b = files.read(&packed, name).unwrap();
    assert_eq!(a.bytes, bytes);
    assert_eq!(b.bytes, bytes);
    assert_eq!(a.stamp.size, bytes.len() as u64);
    assert_eq!(b.stamp.size, fs::metadata(&packed.root).unwrap().len());
    assert!(files.read(&packed, "textures/other.dds").is_err());
}

#[test]
fn names_in_an_archive_ignore_case() {
    let dir = tempdir().unwrap();
    let bytes = texture(Format::Rgba8);
    let packed = archive(dir.path(), &bytes);
    let files = Files::new();
    for name in [r"TEXTURES\rOcK.dds", "textures/ROCK.DDS"] {
        assert_eq!(files.read(&packed, name).unwrap().bytes, bytes);
    }
}

#[test]
fn loose_headers_match_whole_files_even_with_a_cut_off_tail() {
    use Format::*;
    let dir = tempdir().unwrap();
    let place = loose(dir.path());
    let files = Files::new();
    let compare = |bytes: &[u8]| {
        for len in [bytes.len(), bytes.len() - 1] {
            let data = &bytes[..len];
            fs::write(dir.path().join("a.dds"), data).unwrap();
            let heads = Heads::open(&dir.path().join("heads.json"));
            for probe in [Probe::None, Probe::Complex, Probe::Grass] {
                let expected = head(data, probe);
                assert_eq!(
                    expected.is_ok(),
                    len == bytes.len(),
                    "{probe:?} {expected:?}"
                );
                assert_eq!(heads.get(&files, &place, "a.dds", probe), expected);
            }
        }
    };
    for format in [Bc1, Bc3, Bc4, Bc7, Rgba8, Rgb8, R8, Rg8, L16, Rgba16f] {
        compare(&texture(format));
    }
    let mut rgba = texture(Rgba8);
    rgba.swap(92, 94);
    rgba.swap(100, 102);
    compare(&rgba);
    let mut dxt4 = texture(Bc3);
    dxt4[84..88].copy_from_slice(b"DXT4");
    compare(&dxt4);
    let mut faces = vec![vec![255; 64]; 6];
    faces[0] = [90, 60, 30, 100].repeat(16);
    compare(&dds_bytes_cube(&desc(Rgba8, 4, 4), &faces).unwrap());
    let grass = [[20, 90, 10, 0].repeat(16), [128, 128, 255, 255].repeat(16)].concat();
    compare(&dds_bytes(&desc(Rgba8, 4, 8), &[grass]).unwrap());
    compare(&dds_bytes(&desc(Rgba8, 1, 1), &[vec![0, 0, 0, 100]]).unwrap());
}

#[cfg(windows)]
#[test]
fn loose_probes_skip_the_middle_of_the_file() {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use texcore::dds::DDS_HEADER_MAX;

    let dir = tempdir().unwrap();
    let path = dir.path().join("mask.dds");
    let bytes = dds_bytes(
        &desc(Format::Rgba8, 8, 4),
        &[vec![255; 128], [90, 60, 30, 100].repeat(8)],
    )
    .unwrap();
    fs::write(&path, &bytes).unwrap();
    // Keep the header and last level readable. Closing stdin releases the lock.
    let mut child = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"$ErrorActionPreference = 'Stop'
            $f = [IO.File]::Open($env:DDS, 'Open', 'ReadWrite', 'ReadWrite')
            $f.Lock([long]$env:START_AT, 256 - [long]$env:START_AT)
            [Console]::Write('!')
            [void][Console]::ReadLine()
            $f.Dispose()"#,
        ])
        .env("DDS", &path)
        .env("START_AT", DDS_HEADER_MAX.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = [0];
    child.stdout.take().unwrap().read_exact(&mut ready).unwrap();
    assert_eq!(ready, *b"!");
    assert!(fs::read(&path).is_err());
    let heads = Heads::open(&dir.path().join("heads.json"));
    for probe in [Probe::None, Probe::Grass, Probe::Complex] {
        let result = heads.get(&Files::new(), &loose(dir.path()), "mask.dds", probe);
        assert_eq!(result, head(&bytes, probe), "{probe:?}");
    }
    assert!(child.wait().unwrap().success());
}

#[test]
fn an_archive_is_indexed_once_per_stamp() {
    let dir = tempdir().unwrap();
    let bytes = texture(Format::Bc1);
    let packed = archive(dir.path(), &bytes);
    let files = Files::new();
    let name = "textures/rock.dds";
    let first = files.read(&packed, name).unwrap();
    let time = fs::metadata(&packed.root).unwrap().modified().unwrap();
    // Only a second open would parse the damaged magic number.
    let mut file = File::options().write(true).open(&packed.root).unwrap();
    file.write_all(b"oops").unwrap();
    file.set_modified(time).unwrap();
    drop(file);
    assert_eq!(files.read(&packed, name).unwrap(), first);
    let changed = texture(Format::Rgb8);
    archive(dir.path(), &changed);
    assert_eq!(files.read(&packed, name).unwrap().bytes, changed);
    fs::write(&packed.root, b"broken").unwrap();
    assert!(files.read(&packed, name).unwrap_err().contains("BSA"));
}

#[test]
fn heads_say_what_the_rules_need() {
    use Format::*;
    for (format, name, block, compressible) in [
        (Bc1, "Bc1 { srgb: false }", true, false),
        (Bc7, "Bc7 { srgb: true }", true, false),
        (Rgba8, "Bgra8 { srgb: false }", false, true),
        (Rgb8, "Rgb8", false, true),
        (R8, "R8", false, true),
        (Rg8, "Rg8", false, true),
        (L16, "R16", false, false),
        (Rgba16f, "Rgba16f", false, false),
    ] {
        let h = head(&texture(format), Probe::None).unwrap();
        assert_eq!(h.levels, [(8, 4), (4, 2)]);
        assert_eq!(h.format, name);
        assert_eq!((h.block, h.compressible), (block, compressible), "{name}");
        assert!(
            h.mips_possible && !h.cube && !h.grass && !h.complex,
            "{name}"
        );
    }
    // Tessalith writes Format::Rgba8 with BGRA masks. Swap red and blue for RGBA.
    let mut rgba = texture(Rgba8);
    rgba.swap(92, 94);
    rgba.swap(100, 102);
    let h = head(&rgba, Probe::None).unwrap();
    assert_eq!(h.format, "Rgba8 { srgb: false }");
    assert!(h.compressible && h.mips_possible && !h.block);
    let cube = dds_bytes_cube(&desc(Rgba8, 4, 4), &vec![vec![0; 64]; 6]).unwrap();
    let h = head(&cube, Probe::None).unwrap();
    assert_eq!(h.levels, [(4, 4)]);
    assert!(h.cube && h.compressible && h.mips_possible);
    let mut bc2 = dds_bytes_cube(&desc(Bc3, 4, 4), &vec![vec![0; 16]; 6]).unwrap();
    bc2[84..88].copy_from_slice(b"DXT3");
    assert!(!head(&bc2, Probe::None).unwrap().mips_possible);
    let mut array = dds_bytes_cube(&desc(Bc7, 4, 4), &vec![vec![0; 16]; 6]).unwrap();
    array.extend_from_within(148..);
    array[140] = 2;
    assert_eq!(
        head(&array, Probe::None).unwrap_err(),
        "not an ordinary texture"
    );
    let mut dxt4 = texture(Bc3);
    dxt4[84..88].copy_from_slice(b"DXT4");
    let h = head(&dxt4, Probe::None).unwrap();
    assert!(h.block && !h.compressible && !h.mips_possible);
    let full = dds_bytes(&desc(Rgba8, 1, 1), &[vec![0; 4]]).unwrap();
    assert!(head(&full, Probe::None).unwrap().mips_possible);
}

#[test]
fn complex_material_by_the_smallest_level() {
    for (pixel, expected) in [
        ([90, 60, 30, 250], true),
        ([90, 60, 30, 251], false),
        ([90, 93, 91, 100], false),
        ([90, 94, 91, 100], true),
        ([0, 0, 0, 100], true),
        ([0, 0, 0, 4], false),
    ] {
        let bytes = dds_bytes(
            &desc(Format::Rgba8, 4, 2),
            &[vec![255; 32], pixel.repeat(2)],
        )
        .unwrap();
        assert_eq!(
            head(&bytes, Probe::Complex).unwrap().complex,
            expected,
            "{pixel:?}"
        );
        assert!(!head(&bytes, Probe::None).unwrap().complex);
    }
    for (pixels, expected) in [
        ([90, 60, 30, 255, 90, 60, 30, 246], true),
        ([90, 60, 30, 247, 90, 60, 30, 255], false),
        ([90, 60, 30, 100, 30, 60, 90, 100], false),
    ] {
        let bytes = dds_bytes(&desc(Format::Rgba8, 2, 1), &[pixels.to_vec()]).unwrap();
        assert_eq!(head(&bytes, Probe::Complex).unwrap().complex, expected);
    }
    assert!(!head(&texture(Format::Bc4), Probe::Complex).unwrap().complex);
    let mut bc3 = texture(Format::Bc3);
    let last = bc3.len() - 16;
    bc3[last] = 100;
    assert!(head(&bc3, Probe::Complex).unwrap().complex);
}

#[test]
fn complex_grass_only_when_both_halves_say_so() {
    let mut pixels = [20, 90, 10, 0].repeat(16);
    pixels.extend([128, 128, 255, 255].repeat(16));
    let grass = |px: &[u8]| dds_bytes(&desc(Format::Rgba8, 4, 8), &[px.to_vec()]).unwrap();
    assert!(head(&grass(&pixels), Probe::Grass).unwrap().grass);
    assert!(!head(&grass(&pixels), Probe::None).unwrap().grass);
    pixels[64..68].fill(0);
    assert!(!head(&grass(&pixels), Probe::Grass).unwrap().grass);
    pixels[64..68].copy_from_slice(&[128, 128, 255, 255]);
    pixels[112..116].fill(0);
    assert!(!head(&grass(&pixels), Probe::Grass).unwrap().grass);
}

#[test]
fn a_changed_file_is_read_again_and_an_unchanged_one_is_not() {
    let dir = tempdir().unwrap();
    let place = loose(dir.path());
    let file = dir.path().join("a.dds");
    let cache = dir.path().join("heads.json");
    let files = Files::new();
    let get = |heads: &Heads| heads.get(&files, &place, "a.dds", Probe::None);
    let bytes = texture(Format::Rgba8);
    fs::write(&file, &bytes).unwrap();
    let time = fs::metadata(&file).unwrap().modified().unwrap();
    let heads = Heads::open(&cache);
    let original = get(&heads).unwrap();
    heads.save().unwrap();
    // A second read with the same stamp would see a broken file.
    fs::write(&file, vec![0; bytes.len()]).unwrap();
    let set_time = |t| {
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(t)
            .unwrap()
    };
    set_time(time);
    assert_eq!(get(&heads).unwrap(), original);
    let heads = Heads::open(&cache);
    assert_eq!(get(&heads).unwrap(), original);
    assert!(heads.get(&files, &place, "a.dds", Probe::Complex).is_err());
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    saved["version"] = 999.into();
    fs::write(&cache, saved.to_string()).unwrap();
    assert!(get(&Heads::open(&cache)).is_err());
    set_time(time + Duration::from_secs(2));
    assert!(get(&heads).is_err());
    fs::write(&file, texture(Format::Rgb8)).unwrap();
    set_time(time);
    assert_eq!(get(&heads).unwrap().format, "Rgb8");
    fs::remove_file(&file).unwrap();
    assert!(get(&heads).is_err());
}

#[test]
fn version_one_refreshes_only_cubes_and_complex_grass() {
    let dir = tempdir().unwrap();
    let place = loose(dir.path());
    let cache = dir.path().join("heads.json");
    let files = Files::new();
    let cube = dds_bytes_cube(&desc(Format::Rgba8, 4, 4), &vec![vec![0; 64]; 6]).unwrap();
    let pixels = [[20, 90, 10, 0].repeat(16), [128, 128, 255, 255].repeat(16)].concat();
    let grass = dds_bytes(&desc(Format::Rgba8, 4, 8), &[pixels]).unwrap();
    let mut probes = serde_json::json!([{}, {}, {}]);
    for (path, bytes, probe, index) in [
        ("flat.dds", texture(Format::Rgba8), Probe::Grass, 2),
        ("cube.dds", cube, Probe::None, 0),
        ("grass.dds", grass, Probe::Grass, 2),
    ] {
        fs::write(dir.path().join(path), &bytes).unwrap();
        let stamp = files.read(&place, path).unwrap().stamp;
        let mut h = head(&bytes, probe).unwrap();
        h.mips_possible = false;
        h.format = "cached".into();
        probes[index][path] = serde_json::json!({"stamp": stamp, "head": h});
    }
    let old =
        serde_json::json!({"version": 1, "roots": { (dir.path().to_str().unwrap()): probes }});
    fs::write(&cache, old.to_string()).unwrap();
    let heads = Heads::open(&cache);
    let get = |path, probe| heads.get(&files, &place, path, probe).unwrap();
    assert_eq!(get("flat.dds", Probe::Grass).format, "cached");
    let cube = get("cube.dds", Probe::None);
    let grass = get("grass.dds", Probe::Grass);
    assert!(cube.cube && cube.mips_possible && cube.format != "cached");
    assert!(grass.grass && grass.mips_possible && grass.format != "cached");
    heads.save().unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(cache).unwrap()).unwrap();
    assert_eq!(saved["version"], 2);
}

#[test]
fn simultaneous_reads_keep_roots_and_probes_separate() {
    let dir = tempdir().unwrap();
    let files = Files::new();
    let heads = Heads::open(&dir.path().join("heads.json"));
    let time = std::time::SystemTime::now();
    let places = [0, 100].map(|alpha| {
        let place = loose(&dir.path().join(alpha.to_string()));
        fs::create_dir(&place.root).unwrap();
        let mut file = File::create(place.root.join("mask.dds")).unwrap();
        let bytes = dds_bytes(&desc(Format::Rgba8, 1, 1), &[vec![0, 0, 0, alpha]]).unwrap();
        file.write_all(&bytes).unwrap();
        file.set_modified(time).unwrap();
        place
    });
    let get = |i: usize, probe| {
        heads
            .get(&files, &places[i], "mask.dds", probe)
            .unwrap()
            .complex
    };
    std::thread::scope(|scope| {
        for i in 0..2 {
            for probe in [Probe::None, Probe::Complex] {
                scope.spawn(move || get(i, probe));
            }
        }
    });
    assert!(get(1, Probe::Complex));
    assert!(!get(1, Probe::None));
    assert!(!get(0, Probe::Complex));
}

#[test]
fn only_used_entries_survive_a_save() {
    let dir = tempdir().unwrap();
    let cache = dir.path().join("heads.json");
    let place = loose(dir.path());
    let files = Files::new();
    let get = |h: &Heads, path| h.get(&files, &place, path, Probe::None).unwrap();
    let heads = Heads::open(&cache);
    for name in ["keep.dds", "old.dds"] {
        fs::write(dir.path().join(name), texture(Format::Bc1)).unwrap();
        get(&heads, name);
    }
    heads.save().unwrap();
    let heads = Heads::open(&cache);
    get(&heads, "keep.dds");
    heads.save().unwrap();
    let saved = fs::read_to_string(cache).unwrap();
    assert!(saved.contains("keep.dds") && !saved.contains("old.dds"));
}

#[test]
fn broken_files_are_errors() {
    let mut bytes = texture(Format::Rgba8);
    for len in [0, 100, 128 + 8 * 4 * 4 - 1, bytes.len() - 1] {
        assert!(head(&bytes[..len], Probe::Complex).is_err());
    }
    bytes[16..20].copy_from_slice(&4_000_000_000u32.to_le_bytes());
    assert!(head(&bytes, Probe::Grass).is_err());
    let mut array = texture(Format::Bc7);
    array.extend_from_within(148..);
    array[140..144].copy_from_slice(&2u32.to_le_bytes());
    let mut volume = texture(Format::Bc7);
    volume[132..136].copy_from_slice(&4u32.to_le_bytes());
    for bytes in [array, volume] {
        assert_eq!(
            head(&bytes, Probe::None).unwrap_err(),
            "not an ordinary texture"
        );
    }
}

#[test]
fn a_damaged_cache_is_ignored() {
    let dir = tempdir().unwrap();
    let cache = dir.path().join("heads.json");
    fs::write(&cache, b"{").unwrap();
    fs::write(dir.path().join("a.dds"), texture(Format::L16)).unwrap();
    let heads = Heads::open(&cache);
    assert_eq!(
        heads
            .get(&Files::new(), &loose(dir.path()), "a.dds", Probe::None)
            .unwrap()
            .format,
        "R16"
    );
    heads.save().unwrap();
    serde_json::from_slice::<serde_json::Value>(&fs::read(cache).unwrap()).unwrap();
}

#[test]
fn grey_candidates_are_flat_linear_colour_formats() {
    use Format::*;
    let candidate = |bytes: &[u8]| head(bytes, Probe::None).unwrap().can_optimise();
    for format in [Bc1, Bc4, Bc5, Bc7, R8, Rg8, L16, Rgba16f] {
        assert!(!candidate(&texture(format)), "{format:?}");
    }
    for format in [Bc3, Rgb8, Rgba8] {
        assert!(candidate(&texture(format)));
    }
    let mut bc2 = texture(Bc3);
    bc2[84..88].copy_from_slice(b"DXT3");
    assert!(candidate(&bc2));
    let mut bc7 = texture(Bc7);
    bc7[128] = 98;
    assert!(candidate(&bc7));
    let cube = dds_bytes_cube(&desc(Rgba8, 4, 4), &vec![vec![0; 64]; 6]).unwrap();
    assert!(!candidate(&cube));
}

#[test]
fn grey_counts_only_top_level_colour_noise() {
    let check = |count: usize, odd, n| {
        let mut pixels = vec![[100, 116, 102, 255]; count];
        pixels[count - n..].fill(odd);
        let bytes = dds_bytes(
            &desc(Format::Rgba8, count as u32, 1),
            &[pixels.concat(), [0, 255, 0, 255].repeat(count / 2)],
        )
        .unwrap();
        mipprs::files::plain_grey(&bytes).unwrap()
    };
    assert!(check(1000, [100, 112, 104, 255], 1000));
    assert!(!check(1000, [100, 120, 104, 255], 1000));
    assert!(check(1000, [120, 100, 140, 255], 1));
    assert!(!check(999, [100, 117, 103, 255], 1));
    assert!(!check(2000, [141, 118, 100, 255], 1));
    let mut pixels = vec![[99, 99, 99, 255]; 512 * 512];
    pixels[..262].fill([99, 116, 103, 255]);
    for (green, ok) in [(115, true), (116, false)] {
        pixels.last_mut().unwrap()[1] = green;
        let bytes = dds_bytes(&desc(Format::Rgba8, 512, 512), &[pixels.concat()]).unwrap();
        assert_eq!(mipprs::files::plain_grey(&bytes).unwrap(), ok);
    }
}

#[test]
fn grey_allows_a_thin_border_with_lower_alpha() {
    let mut pixels = vec![[90, 90, 90, 255]; 512 * 512];
    for (i, p) in pixels.iter_mut().enumerate() {
        if matches!(i % 512, 0 | 511) || matches!(i / 512, 0 | 511) {
            p[3] = 220;
        }
    }
    let bytes = dds_bytes(&desc(Format::Rgba8, 512, 512), &[pixels.concat()]).unwrap();
    assert!(mipprs::files::plain_grey(&bytes).unwrap());
}

#[test]
fn grey_requires_average_alpha_of_at_least_251_in_the_top_level() {
    for (alpha, ok) in [(0, false), (238, false), (239, true)] {
        let mut pixels = [[70, 70, 70, 255]; 4];
        pixels[0][3] = alpha;
        let bytes = dds_bytes(
            &desc(Format::Rgba8, 2, 2),
            &[pixels.concat(), vec![70, 70, 70, 0]],
        )
        .unwrap();
        assert_eq!(mipprs::files::plain_grey(&bytes).unwrap(), ok, "{alpha}");
    }
}
