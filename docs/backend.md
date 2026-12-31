# MippRs backend: what it must do

A Rust library that changes the mip chain of a finished DDS. Mips that stay are copied byte for byte with **one exception**.
Adding mips to BC2 converts the entire file to BC3. Only the alpha of existing blocks is re-encoded.
The library takes bytes in and returns bytes. The caller decides which files, and what each one holds.

## API (`src/lib.rs`, with `src/cut.rs` and `src/append.rs`)
```rust
/// How many top mips must go so the longer side is at most `max_side`. Header only, so a preview is cheap.
pub fn mips_to_cut(dds: &DdsFile, max_side: u32) -> Result<usize, Refused>;
/// The file with its top mips gone. `Refused::NothingToDo` when it already fits.
pub fn cut(bytes: &[u8], max_side: u32) -> Result<Vec<u8>, Refused>;

pub enum Content { Colour(Alpha), Normal, ModelSpaceNormal, Linear }
pub enum Alpha { Opaque, Blend, Cutout { threshold: u8 } }
/// How many mips are missing down to 1x1. Header only. Adding mips to BC2 converts the file to BC3.
pub fn mips_to_append(dds: &DdsFile) -> Result<usize, Refused>;
/// The file with its missing smaller mips added, converting BC2 to BC3. `Refused::NothingToDo` when the chain is full.
#[cfg(feature = "append")]
pub fn append(bytes: &[u8], content: Content) -> Result<Vec<u8>, Refused>;
```
`Refused` is a `thiserror` enum whose messages a mod user understands. `texcore::dds::{DdsFile, read_dds_header}` are
re-exported. The `append` feature (on by default) is the only part that needs `engine` and `bcenc`.

## Header
- Take the original header bytes (128, or 148 with DX10) and patch fields. Never build a new header, never change the
  form (legacy or DX10), the sRGB tag or reserved bytes. The format and DX10 fields stay the same except for
  BC2 append. Change DXT3 to DXT5, DXT2 to DXT4, DXGI 74 to 77 or 75 to 78. Block sizes and offsets stay the same.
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
- New mips are made from the smallest original mip. Only 2D files are supported. Cubes and arrays are refused.
- BC2 append copies bytes 8..16 of every old block and expands each alpha nibble by multiplying by 17.
  Encode the alpha with `bcenc::bc4_encode_alpha_max`. The first passing code is threshold + 1 for cutout,
  otherwise 128. At threshold 255 nothing passes. If any decoded texel crosses the cut, choose the least
  squared error among 4-bit endpoint pairs with same-side selectors and at most 17 codes of error.
  New mips use exact original BC2 alpha and the normal BC3 pipeline. A full chain returns `NothingToDo`.
  Cutting BC2 always leaves it BC2.
- Use `engine`: decode with `decode_input_level_rgba`, build a `Profile` from `PresetRegistry::builtin()`, then
  `preprocess`, `mips::build_chain`, `quantize::to_encoder_input`, `encode::encode_level`. Throw level 0 of that chain away.
  Do not write a mip filter or an encoder here.
- `Colour` mips in linear light whatever the DDS tag says (Skyrim colour maps are sRGB content tagged UNORM). `Normal`
  and `ModelSpaceNormal` renormalise. `Linear` averages the stored values.
- Only `Cutout` fits coverage, using the pass fraction of the original **top** mip. Keep the highest positive
  alphas up to the rounded target, scattering ties. Never raise zero. At a zero target or an already correct
  count, keep filtered alpha. Push values near the threshold two codes clear on their own side. At threshold
  255 leave alpha alone.
- BC1 writes transparent texels only when content is `Cutout` or `Blend` and the
  top mip has some; otherwise its blocks must decode opaque. Normal alpha (specular, height) is kept when the
  format has alpha. RGBA8 and BGRX8 are packed from the BGRA8 path by reordering bytes. Formats the encoders do not have
  (signed BC6H, A8L8, RGBA32F) are refused by name.
- Best quality setting of the encoders: these mips are tiny.

## Tests (fixtures are built in the test; no game or mod files in the repo)
1. Cut, every readable format, legacy and DX10 where both exist, 2D and cube: each kept mip equals the original's bytes;
   every header byte outside the patched fields is equal; texcore reads the result back.
2. Cut: size field right / pitch / 0 / garbage; a header claiming too many mips; trailing bytes; non-power-of-two sizes
   that work and that do not; 1xN and Nx1; one mip only; `max_side` 0; truncated and random bytes never panic.
3. Append: old mip data unchanged except BC2 alpha, count and flags right, chain ends at 1x1, for every
   supported format; a file with one mip, and one that stops early; non-power-of-two.
4. Append colour: a black and white checkerboard gives the linear-light grey (about 188), as `Linear` gives about 128.
   Normals: unit length after decoding. Cutout: coverage of the new mips near the top mip's. BC1 opaque stays opaque.
5. cut(append(x)) and append(cut(x)) keep the shared mips identical when the format stays the same.

## `examples/check.rs` (writes nothing)
`check <folder> [--max 2048] [--seconds 55] [--append]`: walks the folder in a seeded random order of its subfolders,
cuts each `.dds` in memory, checks kept mips and header as test 1 does, and prints counts per outcome, per refusal, bytes
before and after, and every failed check with its path. `--append` also appends (content by name: `_n` normal, `_msn` model
space, `_m _s _p _g _rmaos` and similar linear, else colour; under `interface` skipped). std threads or rayon if in the lock.
For BC2 append, check the format patch, unchanged colour halves, alpha error (26-code test limit) and
that no old texel crosses 128. Count successes under `append BC2 to BC3 verified`.

## `examples/quality.rs`

`quality <folder> [--seconds 55] [--below 64] [--dump <folder> <n>]` uses the same walk and names as check.
For supported full 2D chains starting at 256 pixels or more on the long side, remove levels below the
specified size in memory, append, and compare against the originals. Include every eligible author mip.
Colour with alpha also gets a cutout run at threshold 127 when at least 5% of the top is on each side.

Report median and nearest-rank p95 per group and level dimensions. MAE and signed brightness difference
(ours minus author) use RGB codes. Colour includes a linear comparison. Normals include mean angle in
degrees with Z rebuilt for two-channel maps. Cutout coverage differences are percentage points from the top.
Rank the worst ten by MAE at the largest dropped level, or by mean angle for normals. Optional 4x TGA dumps
show the author on the left and ours on the right, with alpha composited over grey for blend and cutout.
The dump directory must be outside the scanned folder.
