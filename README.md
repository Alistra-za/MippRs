<p align="center"><img src="docs/assets/mipprs-logo.png" alt="MippRs" width="640"></p>

# MippRs

**Append-only DDS writing.** MippRs adds the missing mipmaps behind what is already in the file.
The full-size texture and the author's own mipmaps stay byte for byte, so adding mipmaps costs them no quality.
Resizing works the same way: it drops the largest levels and leaves the stored ones it keeps as they are.
Only **Rebuild all** replaces the smaller levels, and only **Compress** and **Optimise** encode the whole texture again.

MippRs is a Windows app for Skyrim SE and AE mods in Mod Organizer 2 (MO2).
It reads your profile, including textures in BSA archives, and makes missing mipmaps by default.
It can also rebuild mipmaps, shrink textures, compress uncompressed textures and optimise grey maps.
It writes changed textures to one output mod and leaves the originals alone.

1. Run PGPatcher and your other texture tools first. Enable their output in MO2.
2. Start `mipprs.exe` on its own, outside MO2. Choose the folder with
   `ModOrganizer.ini` and pick a profile. Use a separate output folder for each profile.
   MippRs starts reading in the background once the folders and profile are set.
3. Choose a preset and press **Start**. You can press it while MippRs is still reading.
   **Cancel** finishes the textures already in work.
   Press **Start** again to continue. **Open report** shows what changed and what was skipped.
4. Enable the output mod (normally `MippRs_Output`) and put it last in MO2's left pane.

If MippRs cannot read some files, it keeps going and lists them in the report.
It keeps earlier results when it cannot tell whether their sources are gone.
The summary and the final message say how many files could not be read.

To go back, disable or delete the output mod.

In **Edit rules**, each texture type can turn resizing, mipmaps and compression **On** or **Off**
even when the main window says the opposite. Single textures win over paths, then kinds.
**Default** follows **All textures**, then the main window. A type's own line replaces **All types**
in that rule. To compress only normal maps, leave compression off in the main window and
set **Compression** to **On** for **Normal maps** in **All textures**.
The Include switches still apply.

MippRs asks before dropping an earlier edit only if turning the main switch back on would
restore that edit for at least one affected texture. **Keep** turns the switch on for this run.
Rules still apply.

MippRs saves `mippr.toml` and `mippr-report.txt` beside the program.
Set `summary_first = true` in `mippr.toml` to see the plan and choose **Write** or **Cancel**.
You cannot yet untick individual textures in the summary. Use a single-texture rule instead.

Cubemap mipmaps sample across face edges and keep high dynamic range in float textures.
For complex grass with power-of-two sides, MippRs filters colour and normals separately down to 1×2 and writes the result only if Community Shaders can still recognise it.

Under **Mips**, choose **Fast**, **Default** or **Max** for encoding quality.
*Make mipmaps* starts at Fast. Resize presets keep your choice. Rules that make mipmaps or compress textures use that quality.

## Optimise grey maps (BC4)

This switch is separate from **Compress** and starts off in every preset. In **Edit rules**, set
**Optimise** under **Compression**. Every type that uses the texture must have it on.

BC4 keeps only red and takes half the space of BC7. MippRs checks three things first.

- Every use must read red alone. This can be a parallax height map (including landscape), an
  environment mask or a model-space specular map. Fuzz that can read green, complex material,
  hair specular maps and unclear uses rule it out. MippRs skips height maps from True PBR
  texture sets because it cannot rule out fuzz, even on a True PBR shape.
- The texture must be flat 2D, without an sRGB tag, in BC7, BC3, BC2 or uncompressed RGB or RGBA
  with 8 bits per channel.
- In the largest level, the highest and lowest of red, green and blue may differ by up to 16,
  or by up to 40 in at most one pixel per thousand. Average alpha in that level must be
  at least 251 out of 255 because other renderers may read it.

MippRs works out the sizes first. For the edit it decodes the needed levels once, keeps red,
makes any requested mipmaps, drops levels for resize and encodes BC4 once at the chosen quality.
It keeps the author's smaller levels unless you choose **Rebuild all**. The usual compression
size limits apply to the result. Optimise takes priority over Compress. If BC4 changes red too
much, MippRs skips the file and says why in the report.

## Texture types and starting sizes

| Type | Quality | Balanced | Performance |
|---|---|---|---|
| **Vanilla** | | | |
| Colour, Normal maps | 4096 | 2048 | 1024 |
| Shine and glow | 2048 | 1024 | 512 |
| Parallax | Quarter of colour | Quarter of colour | Quarter of colour |
| Cubemaps | 1024 | 512 | 256 |
| **Complex material** | | | |
| Complex material | 2048 | 1024 | 512 |
| **Community Shaders** | | | |
| PBR colour, PBR normal | 4096 | 2048 | 1024 |
| RMAOS, Feature 1, Feature 2 | 2048 | Half of colour | Half of colour |

Min is 256 everywhere, 128 for cubemaps.

When a texture has several types, MippRs keeps the largest size they call for.
It makes mipmaps only if every use needs the same filtering and every type has mipmaps on.
The lowest numbered slot decides **Build** and compression. MippRs skips **Bake normals** for these textures.

**Include complex material** covers the complex mask. The colour and normal beside it usually belong to Vanilla.
**Include Community Shaders** covers True PBR, Advanced Skin and hair flow.
These switches apply to rules too. The report groups files by the same families.

True PBR glow and height maps use the sizes for Shine and glow and Parallax.
Advanced Skin maps ending in `_rfaos` use RMAOS, wet skin maps use Feature 1 and hair maps ending in `_flow` use Feature 2.
Packed hair normal + flow uses the Normal maps size. MippRs averages all four channels separately and never uses this map to bake roughness.

**True PBR shapes**

- On True PBR shapes, slot 4 (counting from 0) gives no type because later versions may use this cubemap slot for something else.
- On True PBR shapes, normals get the same mipmaps with or without the model-space flag. Both kinds are averaged as X, Y and Z and brought to unit length.

## Rust library

The Rust library re-exports Tessalith’s DDS mip tools at `fdecb5a11`.
Resize a texture, add missing mips or rebuild everything below the top mip.
Kept mips stay byte for byte unless you compress the texture. DXT3 stays DXT3.

See [alpha handling and examples](docs/backend.md).
