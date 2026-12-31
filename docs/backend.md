# MippRs backend: what it must do

A Rust library that changes the mip chain of a finished DDS. Mips that stay are copied byte for byte. No window, no
command line, no file writing: bytes in, bytes out. The caller decides which files, and what each one holds.

## API (`src/lib.rs`, with `src/cut.rs` and `src/append.rs`)
```rust
/// How many top mips must go so the longer side is at most `max_side`. Header only, so a preview is cheap.
pub fn mips_to_cut(dds: &DdsFile, max_side: u32) -> Result<usize, Refused>;
/// The file with its top mips gone. `Refused::NothingToDo` when it already fits.
pub fn cut(bytes: &[u8], max_side: u32) -> Result<Vec<u8>, Refused>;

pub enum Content { Colour(Alpha), Normal, ModelSpaceNormal, Linear }
pub enum Alpha { Opaque, Blend, Cutout { threshold: u8 } }
/// How many mips are missing down to 1x1. Header only.
pub fn mips_to_append(dds: &DdsFile) -> Result<usize, Refused>;
/// The file with its missing smaller mips added. `Refused::NothingToDo` when the chain is full.
#[cfg(feature = "append")]
pub fn append(bytes: &[u8], content: Content) -> Result<Vec<u8>, Refused>;
```
`Refused` is a `thiserror` enum whose messages a mod user understands. `texcore::dds::{DdsFile, read_dds_header}` are
re-exported. The `append` feature (on by default) is the only part that needs `engine`.

## Header
- Take the original header bytes (128, or 148 with DX10) and patch fields. Never build a new header, never change the
  form (legacy or DX10), the format, the sRGB tag, reserved bytes or DX10 fields.
- Cut: height (12), width (16), mip count (28), and the size field (20). The size field changes only when it was right:
  equal to the old top mip's byte size -> the new top mip's; equal to the old row pitch -> the new row pitch; anything
  else (0 or garbage) stays.
- Append: mip count, `DDSD_MIPMAPCOUNT` (0x20000) in the flags (8), `DDSCAPS_COMPLEX | DDSCAPS_MIPMAP` (0x400008) in caps
  (108).
- The mip count written is the number of mips really in the file, also when the old header claimed more.
- Bytes after the last mip are not part of the picture and are dropped.

## Cut
- Every format texcore reads, 2D and cube. A cube keeps its six faces, each cut the same way (face-major order).
- Refused: arrays (DX10 `array_size` > 1), volumes, unknown or damaged files, not enough mips to reach `max_side`, and for
  block formats a new top whose width or height is not a multiple of 4. `max_side` 0 is refused.

## Append
- New mips are made from the smallest mip in the file, so the old ones are never decoded for anything but that and the
  cutout coverage. 2D only at first; cubes and arrays are refused.
- Use `engine`: decode with `decode_input_level_rgba`, build a `Profile` from `PresetRegistry::builtin()`, then
  `preprocess`, `mips::build_chain`, `quantize::to_encoder_input`, `encode::encode_level`. Throw level 0 of that chain away.
  Do not write a mip filter or an encoder here.
- `Colour` mips in linear light whatever the DDS tag says (Skyrim colour maps are sRGB content tagged UNORM). `Normal`
  and `ModelSpaceNormal` renormalise. `Linear` averages the stored values.
- `Cutout`: the pass fraction to keep is that of the file's **top** mip (`Work::source_coverage`, or
  `preserve_coverage_to`), not of the smallest one.
- The format stays exactly the file's. BC1 writes transparent texels only when content is `Cutout` or `Blend` and the
  top mip has some; otherwise its blocks must decode opaque. Normal alpha (specular, height) is kept when the
  format has alpha. RGBA8 and BGRX8 are packed from the BGRA8 path by reordering bytes. Formats the encoders do not have
  (BC2, signed BC6H, A8L8, RGBA32F) are refused by name.
- Best quality setting of the encoders: these mips are tiny.

## Tests (fixtures are built in the test; no game or mod files in the repo)
1. Cut, every readable format, legacy and DX10 where both exist, 2D and cube: each kept mip equals the original's bytes;
   every header byte outside the patched fields is equal; texcore reads the result back.
2. Cut: size field right / pitch / 0 / garbage; a header claiming too many mips; trailing bytes; non-power-of-two sizes
   that work and that do not; 1xN and Nx1; one mip only; `max_side` 0; truncated and random bytes never panic.
3. Append: old mip data byte for byte equal at its old offset, count and flags right, chain ends at 1x1, for every
   supported format; a file with one mip, and one that stops early; non-power-of-two.
4. Append colour: a black and white checkerboard gives the linear-light grey (about 188), as `Linear` gives about 128.
   Normals: unit length after decoding. Cutout: coverage of the new mips near the top mip's. BC1 opaque stays opaque.
5. cut(append(x)) and append(cut(x)) keep the shared mips identical.

## `examples/check.rs` (writes nothing)
`check <folder> [--max 2048] [--seconds 55] [--append]`: walks the folder in a seeded random order of its subfolders,
cuts each `.dds` in memory, checks kept mips and header as test 1 does, and prints counts per outcome, per refusal, bytes
before and after, and every failed check with its path. `--append` also appends (content by name: `_n` normal, `_msn` model
space, `_m _s _p _g _rmaos` and similar linear, else colour; under `interface` skipped). std threads or rayon if in the lock.
