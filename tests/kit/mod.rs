//! Builders adapted from Tessalith's nif/tests/builder, esp/tests/common and modscan/tests/common (same owner and licence).
use mipprs::run::{Host, Worker};
use mipprs::settings::{Max, Settings, Sizes};
use mipprs::window::{Runner, Status};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use texcore::dds::{dds_bytes, resolve_header, DdsDesc, Format, HeaderForm};
use vfs::bsa_write::{write_archive, Body, Entry, Layout, Tally};

pub const A: &str = "textures/a.dds";
pub const B: &str = "textures/b.dds";
pub const C: &str = "textures/c.dds";
pub const FACE: &str = "textures/actors/character/facegendata/tint/one.dds";
pub const LIST: &str = "profiles/Default/modlist.txt";

pub fn mesh(slots: &[&str]) -> Vec<u8> {
    lighting_mesh(slots, 0, 0, &[])
}

pub fn lighting_mesh(slots: &[&str], ty: i32, flags: i32, strings: &[&str]) -> Vec<u8> {
    fn words(nums: &[i32]) -> Vec<u8> {
        nums.iter().flat_map(|n| n.to_le_bytes()).collect()
    }
    fn sized(s: &str) -> Vec<u8> {
        [words(&[s.len() as i32]), s.as_bytes().to_vec()].concat()
    }
    let one = 1f32.to_bits() as i32;
    let shape = words(&[
        -1, 0, -1, 14, 0, 0, 0, one, 0, 0, 0, one, 0, 0, 0, one, one, -1, 0, 0, 0, 0, -1, 1, -1, 0,
        0, 0, 0, 0,
    ]);
    let mut shader = words(&[
        ty,
        -1,
        0,
        -1,
        i32::MIN,
        33 | flags,
        0,
        0,
        one,
        one,
        2,
        0,
        0,
        0,
        one,
        3,
        one,
        0,
        0,
        one,
        one,
        one,
        one,
        0,
        0,
    ]);
    if ty == 6 {
        shader.extend(words(&[one; 3]));
    } else if ty == 11 {
        shader.extend(words(&[one; 5]));
    }
    let mut set = words(&[slots.len() as i32]);
    for s in slots {
        set.extend(sized(s));
    }
    let mut out = b"Gamebryo File Format, Version 20.2.0.7\n".to_vec();
    out.extend(words(&[0x14020007]));
    out.push(1);
    out.extend(words(&[12, 3, 100]));
    out.extend([1, 0, 1, 0, 1, 0, 3, 0]);
    for name in [
        "BSTriShape",
        "BSLightingShaderProperty",
        "BSShaderTextureSet",
    ] {
        out.extend(sized(name));
    }
    out.extend([0, 0, 1, 0, 2, 0]);
    out.extend(words(&[
        shape.len() as i32,
        shader.len() as i32,
        set.len() as i32,
        strings.len() as i32,
        strings.iter().map(|s| s.len()).max().unwrap_or(0) as i32,
    ]));
    for s in strings {
        out.extend(sized(s));
    }
    out.extend(words(&[0]));
    out.extend(shape);
    out.extend(shader);
    out.extend(set);
    out.extend(words(&[1, 0]));
    out
}

pub fn plugin(reference: Option<(&[u8; 4], &[u8; 4], &str)>) -> Vec<u8> {
    fn record(name: &[u8; 4], id: u32, sub: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut v = name.to_vec();
        v.extend((data.len() as u32 + 6).to_le_bytes());
        v.extend([0; 4]);
        v.extend(id.to_le_bytes());
        v.extend([0; 4]);
        v.extend([44, 0, 0, 0]);
        v.extend(sub);
        v.extend((data.len() as u16).to_le_bytes());
        v.extend(data);
        v
    }
    let mut v = record(b"TES4", 0, b"HEDR", &[0; 12]);
    if let Some((kind, field, path)) = reference {
        let item = record(kind, 0x812, field, format!("{path}\0").as_bytes());
        v.extend(b"GRUP");
        v.extend((24 + item.len() as u32).to_le_bytes());
        v.extend(kind);
        v.extend([0; 12]);
        v.extend(item);
    }
    v
}

pub fn dds(side: u32) -> Vec<u8> {
    let format = Format::Rgba8;
    dds_bytes(
        &DdsDesc {
            width: side,
            height: side,
            format,
            srgb: false,
            header: resolve_header(format, false, HeaderForm::Auto),
        },
        &[vec![42; (side * side * 4) as usize]],
    )
    .unwrap()
}
pub fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
pub fn archive(path: &Path, name: &str, side: u32) {
    archive_file(path, name, &dds(side));
}

pub fn archive_file(path: &Path, name: &str, bytes: &[u8]) {
    let mut tally = Tally::new(Layout {
        embed_names: false,
        ..Layout::TEXTURES
    });
    tally
        .add(Entry {
            name: name.replace('/', "\\"),
            body: Body::Stored {
                len: bytes.len() as u32,
            },
        })
        .unwrap();
    write_archive(&mut File::create(path).unwrap(), &tally, |_, out| {
        out.write_all(bytes)
    })
    .unwrap();
}

pub struct Game {
    pub dir: tempfile::TempDir,
    pub s: Settings,
    pub host: Host,
}
impl Game {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let instance = root.join("MO");
        let mut s = Settings {
            instance: instance.clone(),
            profile: "Default".into(),
            output: instance.join("mods/Result"),
            ..Default::default()
        };
        s.advanced.threads = 2;
        write(
            instance.join("ModOrganizer.ini"),
            format!(
                "[General]\ngamePath={}\n",
                instance
                    .join("Game")
                    .display()
                    .to_string()
                    .replace('\\', "/")
            ),
        );
        for m in ["skyrim", "update", "dawnguard", "hearthfires", "dragonborn"] {
            write(instance.join(format!("Game/Data/{m}.esm")), plugin(None));
        }
        fs::create_dir(instance.join("overwrite")).unwrap();
        write(instance.join(LIST), "+High\n+Low\n");
        write(
            instance.join("profiles/Default/settings.ini"),
            "[General]\nLocalSettings=true\n",
        );
        write(instance.join("profiles/Default/plugins.txt"), "*Art.esp\n");
        write(
            instance.join("mods/Low/Art.esp"),
            plugin(Some((b"TXST", b"TX00", C))),
        );
        for (name, path) in [("a", A), ("b", B), ("other", "textures/other.dds")] {
            write(
                instance.join(format!("mods/Low/meshes/{name}.nif")),
                mesh(&[path]),
            );
        }
        write(instance.join("mods/High").join(A), dds(32));
        write(instance.join("mods/Low").join(B), dds(16));
        archive(&instance.join("mods/Low/Art.bsa"), C, 64);
        let host = Host {
            data: root.join("data"),
            report: root.join("mippr-report.txt"),
            free_space: |_| Some(u64::MAX),
            processes: Vec::new,
        };
        Game { dir, s, host }
    }
    pub fn resize(&mut self) {
        self.s.rules.clear();
        self.s.resize = true;
        for size in self.s.sizes.values_mut() {
            *size = Sizes {
                max: Max::HalfOwn,
                min: 1,
            };
        }
    }
    pub fn high(&self) -> PathBuf {
        self.s.instance.join("mods/High")
    }
    pub fn low(&self) -> PathBuf {
        self.s.instance.join("mods/Low")
    }
    pub fn bsa(&self) -> PathBuf {
        self.low().join("Art.bsa")
    }
    pub fn out(&self, name: &str) -> PathBuf {
        self.s.output.join(name)
    }
    pub fn report(&self) -> String {
        fs::read_to_string(&self.host.report).unwrap()
    }
    pub fn start(&self) -> Worker {
        let mut w = Worker::new(self.host.clone());
        w.start(&self.s).unwrap();
        w
    }
    pub fn run(&self) -> String {
        done(&self.start())
    }
    pub fn answer(&self, expected: &str, answer: usize) -> String {
        let mut w = self.start();
        ask(&mut w, expected, answer);
        done(&w)
    }
}
pub fn wait(w: &Worker) -> Status {
    loop {
        match w.status() {
            Status::Running { .. } => std::thread::yield_now(),
            other => return other,
        }
    }
}
pub fn ask(w: &mut Worker, expected: &str, answer: usize) {
    let status = wait(w);
    let Status::Ask { text, answers } = status else {
        panic!("{status:?}")
    };
    assert!(text.contains(expected), "{text}");
    assert!(answer < answers.len());
    w.answer(answer);
}
pub fn done(w: &Worker) -> String {
    match wait(w) {
        Status::Done(text) => text,
        other => panic!("{other:?}"),
    }
}
pub fn dimensions(path: impl AsRef<Path>) -> (u32, u32) {
    let b = fs::read(path).unwrap();
    let h = mipprs::read_dds_header(&b, b.len() as u64).unwrap();
    (h.width, h.mip_count)
}
