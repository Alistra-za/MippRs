# DDS mip editing

MippRs only re-exports the API. The mip code and tests live in Tessalith at `5132b8bcd`.
Change `texcore::mip_edit` and `engine::mip_edit` there.

## Choosing an edit

Each edit takes DDS bytes and returns new bytes or a `Refused` error.
Use `read_dds_header` to get a `DdsFile` for previews.

- `resize(bytes, max_side)` drops the largest mips until both sides fit.
  `levels_to_drop` counts them. The file must already contain a suitable level.
  Resize also handles cube maps. Both sides of a new block-compressed top mip must be multiples of four.
- `add(bytes, content)` keeps every level and builds from the smallest one down to 1×1.
  `levels_to_add` counts the missing levels.
- `replace(bytes, content)` keeps only level 0 and rebuilds the rest down to 1×1.
  It works even on a full chain.

`Refused::NothingToDo` means the texture already fits, the chain is full for `add`, or the input is 1×1 for `replace`.

Every edit preserves kept mips byte for byte in every format. DXT3 stays DXT3.
`add` and `replace` require a single 2D texture. They refuse signed BC6H, A8L8 and RGBA32F.
Only `resize` accepts DXT2 and DXT4. Their colour is already multiplied by alpha.
Filtering it again as straight colour would apply alpha twice.
Both `add` and `replace` return `Refused::Premultiplied` for these files.
The library detects premultiplied alpha only from the DXT2 and DXT4 tags.
Do not pass other premultiplied files to `add` or `replace` as colour.
This includes DX10 files with alpha mode 2 in `misc_flags2`.

## Colour and transparency

`Content::Colour` averages colour in linear light on purpose.
New mips can look slightly brighter than those made by authors’ tools.
`Normal` and `ModelSpaceNormal` renormalise vectors. `Linear` averages stored values.

`Content::Colour` treats alpha as opacity. `Opaque` discards alpha in new mips.
If alpha stores a mask or gloss, `Blend` uses it to weight RGB. `Cutout` changes it.
Kept mips retain their alpha.

BC1 keeps holes in new mips only with `Blend` or `Cutout`.
The top mip must also contain a fully transparent texel.
Otherwise the new BC1 mips are opaque.

The library never asks before losing transparency. Your app must ask the user.
Tessalith’s `crates/cli/src/mip.rs` requires an explicit `--alpha` choice for colour
if any alpha is below 1.0 or NaN at level 0. For `add` it also checks the smallest existing level.
The choices are `opaque`, `blend` and `cutout`. Cutout aims to preserve the fraction
of top-level pixels above the threshold.

## Examples

Both examples scan DDS files recursively. They infer content from names when building mips.
`_n` means normal, `_msn` means model-space normal, and mask suffixes such as `_m` mean linear data.
Other names mean colour. Both skip building mips under `interface`.

`check <folder> [--max 2048] [--seconds 55] [--add] [--replace]`

`check` runs `resize` in memory. Each optional edit runs on the original file.
It compares the header, format, kept bytes and output length. It checks that new chains reach 1×1.
It does not inspect the pixels of rebuilt mips.
It prints counts, byte totals, refusals and paths for failed checks.
It counts BC2 builds separately and writes nothing.

`quality <folder> [--seconds 55] [--below 64] [--dump <folder> <n>]`

`quality` uses full 2D chains with a long side of at least 256 pixels.
It skips float formats and files that `levels_to_add` refuses.
It removes levels below the size limit in memory and calls `add` to rebuild them.
It compares each rebuilt mip with the author’s original.
It reports median and 95th percentile errors by size, including normal angles and cutout coverage.
Optional TGA comparisons show the author’s mip on the left and the rebuilt mip on the right.
Choose a dump folder outside the scanned tree.
