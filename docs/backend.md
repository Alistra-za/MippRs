# DDS mip editing

MippRs re-exports the mip editing API. The mip code and tests live in Tessalith at `fdecb5a11`.
Change `texcore::mip_edit` and `engine::mip_edit` there.

## Choosing an edit

Each edit takes DDS bytes and returns new bytes or a `Refused` error.
Use `read_dds_header` to get a `DdsFile` for previews.

- `resize(bytes, max_side)` drops the largest mips until both sides fit.
  `levels_to_drop` counts them. The file must already contain a suitable level.
  Resize also handles cube maps. Both sides of a new block-compressed top mip must be multiples of four.
- `add(bytes, content, options)` keeps every level and builds from the smallest one down to 1×1.
  `levels_to_add` counts the missing levels.
- `replace(bytes, content, options)` keeps only level 0 and rebuilds the rest down to 1×1.
  It works even on a full chain.

Use `engine::mip_edit::Options::new(settings.quality.effort())` for the selected encoding quality.
The examples use `Options::new(Effort::Max)` to keep results comparable. Resize encodes nothing.

`Refused::NothingToDo` means the texture already fits, the chain is full for `add`, or the input is 1×1 for `replace`.

Every edit preserves kept mips byte for byte in every format. DXT3 stays DXT3.
`add` and `replace` require a single 2D texture. They refuse signed BC6H, A8L8 and RGBA32F.

`add`, `replace` and `levels_to_add` return `Refused::Premultiplied` for DXT2 and DXT4.
For DX10, alpha mode 2 marks premultiplied alpha.
The same calls return `Refused::Premultiplied("DX10")` if the mark is set and the format carries alpha.
They ignore the mark on formats without alpha.
`resize` accepts DXT2, DXT4 and marked DX10 files.
The library cannot detect unmarked premultiplied alpha.
Do not pass such files to `add` or `replace` as colour.

## Colour and transparency

`Content::Colour` averages colour in linear light on purpose.
New mips can look slightly brighter than those made by authors’ tools.
`Normal` and `ModelSpaceNormal` renormalise vectors. `Linear` averages stored values.

`Opaque` discards alpha in new mips. `Blend` weights RGB by alpha.
`Cutout` aims to preserve the fraction of top-level pixels above the alpha threshold.
Kept mips retain their alpha.

Use `Content::Colour(Alpha::Data)` for a mask or gloss in alpha.
It averages alpha separately and counts colour even at zero alpha.
BC1 rounds alpha to opaque at 128 or above and to transparent black below 128.
BC2 rounds alpha to the nearest of 16 values.

With `Blend` or `Cutout`, new BC1 mips can have holes only if level 0 has a fully transparent texel.
With `Data`, that texel must be in the smallest existing level for `add` or in level 0 for `replace`.

The library never asks before losing transparency. Your app must ask the user.
Tessalith’s `crates/cli/src/mip.rs` requires an explicit `--alpha` choice for colour
if any alpha is below 1.0 or NaN at level 0. For `add` it also checks the smallest existing level.
The choices are `opaque`, `blend`, `cutout` and `data`.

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
