# MippRs, the app: design

Status: approved by the owner, 2026-12-31. Mockup to click through: [2026-12-31-mippr-window.html](2026-12-31-mippr-window.html).
"Call" marks a choice made by the designer; everything else was decided by the owner.

## What and why
A small Windows app for people who **use** Skyrim SE/AE mods. It makes missing mipmaps, can shrink textures, compress uncompressed textures and optimise grey maps, without re-encoding what it does not have to. Other tools re-encode whole textures to shrink them, or know a texture only by its file name.

Its users do not know what an RMAOS or a texture slot is. So the app never asks what a texture is: a mesh scan finds out. Making mipmaps is the main job and the default.

**Goals**
- Pick the mods, press Start, get one output mod.
- Right results without a question: a texture the app is unsure about is left alone in the way that could harm it.
- Few settings in the window; path, type and single-texture exceptions in one Rules window; technical settings in `mippr.toml`.

**Not in it:** larger top mips, AI upscaling, sharpening, other games, a command line, mod lists outside Mod Organizer 2 in the first version (Tessalith's folder scan reads no BSAs or plugins yet), encoding for one GPU brand (measured gain 0.02 dB on real textures).

**It has failed if** it changes an original file, breaks a texture silently, fills the disk with copies that bring nothing, or needs a manual.

## Approach
| Way | For | Against |
|---|---|---|
| **Texture work in Tessalith's crates, MippRs a window that calls them (chosen)** | one copy of the code, already the owner's ruling for resize, add and replace | waits for additions in Tessalith |
| The window runs `sdc.exe` | loose coupling | ships a second program, results through text, slow start per call |
| Texture code in MippRs | no waiting | two copies to keep right |

MippRs pins a Tessalith commit, as now. Changes in Tessalith are made by its own team from the list under "Needed from Tessalith".

## Parts of MippRs
| Part | Does | Uses |
|---|---|---|
| `settings` | reads, checks and writes `mippr.toml`; presets | |
| `facts` | type, kind and alpha use of every winning texture | `modscan`, `pgpsim`, `engine::shader` |
| `rules` | facts + settings → the edits for one texture. Pure, no files | |
| `work` | reads a texture (loose or BSA), runs the edits, writes, records | `vfs`, `engine`, `texcore` |
| `report` | counts, reasons, the report file | |
| `window` | the two windows; starts and cancels a run on a worker thread | `eframe` 0.37 |

`rules` and `facts` are libraries with tests and no window.

## A run
When the window opens with a valid MO2 folder, profile and output folder, MippRs starts reading the mods and texture headers in the background. Changing any of these settings or `include_bsa` replaces that read. The window stays usable and closing it stops the read without asking. Only the scan and header caches are updated. A busy run lock, PGPatcher or a read error ends preparation quietly.

Start checks the output folder and record. If the same list is still being read, the run keeps the lock and uses that read with the settings at Start. Cancel stops it. If the read has finished, Start scans again to pick up changes.

1. **Scan.** `modscan` reads the MO2 profile into MippRs' own database, `%LOCALAPPDATA%\MippRs\scan.db`. It is never Tessalith's file, because another schema version forces a rescan. Unchanged meshes are reused. The output mod is left out of the scan, so a second run always starts from the originals. Meshes count as the game loads them: PGPatcher's output, not its source meshes.
2. **Facts.** Every winning `.dds` gets a type, a kind and its alpha use. MippRs checks cached headers in parallel, using one size and date per archive. Only uncached archive entries and grass probes need the four-file groups and 1 GiB limit during this step. Writing checks the source size and date again.
3. **Plan.** `rules` decides per texture. Nothing to do means no file.
4. **Space check.** The run stops before writing if the output drive lacks the planned bytes plus 2 GB. (Call)
5. **Write.** Straight away. With `summary_first = true` the report shows the plan first and the window offers Write and Cancel.
6. **Report.** Start with status and sizes, then list planned or changed textures, removals, errors, gaps and files kept. Under “Left alone”, group skipped files by reason, with unused files last. List failed grey checks under “not plain grey, so not stored as BC4”. If some files could not be read, the run goes on without asking and lists them in the report. The summary question and final message give the count in the same sentence as any results that need a look, with one reference to `mippr-report.txt`.

Start becomes Cancel while it runs, with phase, count and a bar. Cancel finishes the files in work, keeps what is written and says so. The next run goes on from there.

MO2 or the game running is fine. Started from inside MO2, where the mods appear merged into the game folder, the app says to start it on its own and does nothing. (Call) If PGPatcher is running when Start is pressed the app waits and says so, because its output is half written. (Call)

## What a texture is
Types come from the winning meshes first, then winning plugin texture sets and other plugin records, then PBR JSON files (PGPatcher's `PBRNifPatcher` and Community Shaders' `PBRTextureSets` and `PBRMaterialObjects`). File endings help with the special slots below and with references that have no slot. Slots here start at 0, with texture set records mapped to mesh slots.

| Type | Textures | New mips made as |
|---|---|---|
| **Vanilla** | | |
| Colour | slot 0 diffuse, effect shader source, the `_i` inner layer of multilayer parallax | colour by alpha use, with the lower half of complex grass treated as a normal map |
| Normal maps | slot 1, tangent or model space | normal or model-space normal, hair normal + flow: stored data |
| Shine and glow | specular, environment mask, glow, `_sk` and other light-through maps, PBR glow | glow, `_sk` and light-through maps: colour with `Data`; specular and masks: stored data |
| Parallax | height maps, PBR displacement too | stored data |
| Cubemaps | environment cubes | colour in linear light across all six faces, alpha as data |
| **Complex material** | | |
| Complex material | an environment mask that Tessalith's rules recognise as complex material | stored data |
| **Community Shaders** | | |
| PBR colour, PBR normal | slots 0 and 1 of a True PBR shape | colour, normal |
| RMAOS | True PBR slot 5 or an Advanced Skin `_rfaos` map in slot 5 | stored data |
| Feature 1 | True PBR slot 6 (coat normal and roughness or fuzz), wet skin `_wet` in slot 6 | coat and wet skin use normal with alpha kept, fuzz uses colour with `Data` |
| Feature 2 | True PBR slot 7 (subsurface or coat colour), hair `_flow` in slot 7 | colour with `Data` for True PBR, stored data for flow |

**Owner rulings, 2027-01-02**

- On True PBR shapes, slot 4 (counting from 0) gives no type because later versions may use this cubemap slot for something else.
- On True PBR shapes, normals get the same mipmaps with or without the model-space flag. Both kinds are averaged as X, Y and Z and brought to unit length.

On shapes without the True PBR flag and in texture sets, endings before `.dds` ignore case. Skip the complex material test for `_rfaos`. Use `_wet` for shader type 4, 5 or unknown and `_flow` for type 6 or unknown. With back lighting (SLSF2 bit 27), hair uses slot 7 as stored data whatever its name. Without the `_flow` ending it still uses Shine and glow and counts as Vanilla.

**Hair normal + flow** packs normal X and Y in red and green and flow X and Y in blue and alpha. A slot 1 map qualifies if the winning JSON beside it (`x_n.json` for `x_n.dds`) has `"normal_flow": true` or a winning mesh uses it on a Lighting hair shape (type 6) and contains `CSHairNormalFlow`. Missing, false or damaged JSON gives no mark. The name marks the whole mesh. Search the first 64 KiB of loose meshes and read archived meshes through the archive reader. Check only hair meshes, in parallel with the same progress and cancellation as texture headers. Cache the result by size and date. An unreadable mesh gives no mark.

An ordinary normal use elsewhere does not override the mark or count as a second use. Keep the Normal maps size, average each channel separately, use BC7 for compression and never use this file to bake roughness.

For switches and reports, True PBR files, packed hair normal + flow and files with any Community Shaders type count as Community Shaders. Complex material comes next, then Vanilla. True PBR glow and height maps use the sizes for Shine and glow and Parallax. The preview and final report give all three counts. Planned, changed and skipped files appear under their family with a count, omitting empty families.

- A texture used in several types takes the largest size they call for. MippRs makes mips only if every use needs the same filtering, including alpha, and every type has mips on. The lowest numbered slot decides Build and compression. Bake normals is always off for these textures. (Owner, 2027-01-02)
- **Used but unclear:** sized as Colour, mips untouched, never compressed. (Call for compression)
- **Named by nothing:** left alone and counted, whatever its file name says; face data is the exception, see below. If the game never loads it, a smaller copy only costs disk space.
- PBR means the shape has the True PBR flag, a PBR JSON names the texture, or it lies under `textures\pbr\`. A texture used by both a PBR and a standard shape counts as PBR.

**Kinds**, for rules:
| Kind | Is |
|---|---|
| Mountains | every texture on a mesh under `landscape\mountains\`, also in DLC folders |
| Skin | textures of shapes with a skin or face shader, and of skin texture sets in plugins |
| Dragons | textures on meshes of the dragon folders, Alduin, Paarthurnax, Odahviing, Durnehviir and the undead dragon |
| Armour and clothes | textures on meshes of armour records |
| Weapons | textures on meshes of weapon and ammunition records |
| Buildings and dungeons | textures on meshes under `architecture\` and `dungeons\` |
| Clutter and furniture | textures on meshes of misc item, container and furniture records, and under `clutter\` and `furniture\` |
| Hair | textures of shapes with the hair shader, and of hair head parts |
| Landscape | textures of landscape texture records |
| Grass | the textures of meshes that grass records name |
| Menus, sky, LOD, gradients | `interface`, `sky`, `terrain`, LOD and DynDOLOD folders, `effects\gradients`, effect shader palettes |

Records are used where they exist, because many mods keep their meshes in folders of their own. A PGPatcher duplicate under `_pgpatcher_dups` counts as its source's path. Armour and clothes to Grass can be chosen in rules and have no built-in rule. Kinds may overlap; the rule order decides. (Call)

**Face data is not looked at:** everything under `textures\actors\character\facegendata\` is taken as a face tint, typed Colour, without a scan or a check of who uses it. Only the folder is listed.

**Complex grass** is detected with Tessalith's test on colour textures of kind Grass whose height is twice their width. It needs power-of-two sides. The top half uses colour and the texture's alpha settings, the bottom half uses tangent normals with alpha as data, and the two chains end together at 1×2. Every edited result must still pass the grass test before writing.

**Alpha use**, for colour mips: a blend property gives `Blend`; an alpha test gives `Cutout` with the largest threshold of the shapes, also when a shape does both; otherwise `Data`, so a mask or gloss in alpha is kept. `Opaque` is never chosen. (Call)

## The edits
Decide sizes first. Make mips, then resize, then compress. Each part has its own switch. Kept mips stay byte for byte unless the texture is compressed or optimised.

**Mips.** *Add missing* or *Rebuild all*.
- A chain counts as complete when its smallest mip is 4 pixels or less on the long side. Stopping one or two levels early is common and harmless, and would otherwise copy thousands of files for nothing. `complete_at` in the toml. (Call)
- Colour in linear light, normals renormalised, the rest as stored data.
- *Bake normals into roughness* (default on): new mips of an RMAOS or a complex material get rougher where the normal map of the same set is bumpy. Needs a matching normal; without one the mips are made plain.
- *Fill colour behind transparency* (default on): colour under fully transparent pixels of new mips is filled from the visible neighbours, for `Blend` and `Cutout`.
- Cubemaps sample across face edges using the game's 1.6 gamma. Float textures stay linear and keep their high dynamic range. A flat texture in a cubemap slot gets no new mips.

**Resize.** Max and min per type.
- *Max* limits the long side. It offers No limit, 8192 to 256, half or quarter of its own size, or the same as, half or a quarter of the colour texture of its set. Use the largest colour after resizing, counting an unchanged colour at its original size. Without a colour the size stays.
- *Min* protects the short side: a level is dropped only while the new short side stays at or above it. 4096x256 with min 256 stays as it is.
- Sizes only go down, by whole mip levels, and block formats keep sides that are multiples of 4.
- With mipmaps off, only sizes the file holds are used; others are listed. With mipmaps on, missing levels are made first, so such a file can shrink too.

**Compression** of uncompressed files only.
| From | To |
|---|---|
| RGBA8, BGRA8, BGRX8, RGB8 | BC7 |
| RG8 | BC5 |
| R8, L8 | BC4 (half of BC5 at the same quality; the owner first said BC5) |
| L16, A8L8, float formats | stay |

The author's mips are compressed as they are, or the rebuilt ones with *Rebuild all*. An sRGB tag is kept. Cubemaps are compressed face by face. Left alone: gradients, files with a long side of 64 or less, and sides that are not multiples of 4. (Call for the last two)

**Optimise grey maps (BC4)** is independent of Compress and takes priority over it. All presets leave it off. Every type must have Optimise on. BC4 stores only red and halves the size of BC7 blocks.

1. Every use must read red alone. Accept slot 3 on vanilla shader types 3 and 7, vanilla landscape sets and True PBR shapes, except True PBR fuzz that may read green (SLSF2 bit 25 set without bit 24). Exclude slot 3 when only the texture set supplies True PBR through `PBRTextureSets` or a `textures/pbr/` path in a TXST. On non-PBR shapes accept slot 5 environment masks except complex material and `_rfaos`, and slot 7 specular maps with model-space normals (SLSF1 bit 12) except hair. An unclear use rules it out.
2. Accept only flat 2D BC7, BC3, BC2 or uncompressed three- or four-channel 8-bit textures without an sRGB tag.
3. In the top level, the largest difference between red, green and blue must be at most 16, allowing up to 40 in at most 0.1% of texels. Ignore alpha here. The complex material check already excludes black environment masks with height in alpha.

Only check pixels for enabled candidates or to decide whether to offer Keep for a previously optimised map. Check only maps that pass the header rules and have no known answer. Ask about optimised grey maps before mipmaps and smaller textures, since making mips can depend on BC4. Use the header cache, progress, cancellation and memory limits. The same size limits as Compress apply after resize. If making a missing level requires BC4 and the requested size is too small for BC4, keep the original size and make the requested mips if BC4 is possible there.

After deciding sizes, decode the levels needed for the edit once. Keep red as R8, add data mips or rebuild them as requested, drop levels for resize, then encode BC4 once at the selected quality. Convert existing mips unless rebuilding. Compare the decoded top level with red just before encoding. Below 30 dB PSNR, report the failure and write nothing.

**Encoding quality** (owner, 2027-01-01, not built yet): *Fast*, *Default* or *Max*, for everything the run encodes. It goes in `mippr.toml` and the presets. Dropping mips encodes nothing and ignores it.

| 86 real files of 1K to 4K, all mips rebuilt, 6 cores | Fast | Default | Max |
|---|---|---|---|
| One file at a time | 7.8 s | 14.2 s | 31.7 s |
| Six files at once | 6.0 s | 12.7 s | 29.5 s |
| BC7 against Max, mean | -1.08 dB | -0.29 dB | 55.2 dB |
| BC1, BC3, BC4, BC5 against Max, mean | about -0.1 dB | 0 to -0.1 dB | |

Worst BC7 file with Fast: -2.35 dB. BC1 and BC3 have no separate Max. Times at Tessalith `8d7e16689`. Measured by SDC Main (Tessalith, `docs/superpowers/plans/2027-01-01-mip-edit-timing.md`), PSNR only; nobody has compared pictures.

The main window shows the setting. *Default* is the general default, but the preset *Make mipmaps* selects *Fast*, so a first start shows Fast (owner, relayed by SDC Main, 2027-01-01). *Make mipmaps and compress textures* selects Default. The Resize presets leave the setting alone. A rule can still turn on mipmaps or compression and use that quality. Changing quality keeps a Resize preset and turns a mipmap preset into Custom. (Calls)

**Several files at once:** the run works on 4 textures at a time (6.1 s with Fast, six gain almost nothing), with a limit on memory as `sdc mip` has it: 1 GiB by estimate, Tessalith Note XF. A texture with transparent texels under blend or cutout needs about 40 bytes per texel, the rest runs in strips. Each file is read whole when its turn comes, never the header first and the rest later. `threads` in the toml stays the limit on cores.

## Settings
**Main window**, as in the mockup.

| Preset | Mipmaps | Compress | Resize | Encoding quality |
|---|---|---|---|---|
| **Make mipmaps** (default) | add missing | off | off | Fast |
| Make mipmaps and compress textures | add missing | on | off | Default |
| Resize: Quality, Balanced, Performance | off | off | on | unchanged |
| Custom | changing mips, compression or resize in the main window turns the preset into this | | | |

The two Include switches and the folders belong to no preset: changing them keeps the preset, and a preset leaves them as they are. *Restore defaults* resets the main window except the folders.

**Starting sizes**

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

- **Include complex material** covers the complex mask. The colour and normal beside it usually belong to Vanilla.
- **Include Community Shaders** covers True PBR, Advanced Skin and hair flow.
- Turning either switch off hides that family in Resize and leaves its textures alone, even in rules.
- A new `mippr.toml` has a comment above each family in `[resize.sizes]`. Existing files keep their comments and the `pbr` key still controls Community Shaders.
- Both off: *Bake normals* disappears, here and in the rules.
- A switched-off part is greyed but still editable.

**Rules window.** Single textures win over mesh and texture paths (equal), paths over kinds, and *All textures* comes last. Within a group the first rule that fits wins. Empty groups are hidden.
- A new rule matches by kind, texture path, mesh path or single texture. Paths are globs, upper and lower case the same, `\` and `/` the same.
- A new rule goes on top of its group. It can be moved within its group or removed. Changing what a rule matches by moves it to that group. (Call)
- It can have a display name and a note. The list shows the name, or what the rule matches when there is none; the note shows as its tooltip. Both are free text and change nothing else.
- A rule holds one line per type, or "All types", with *+ Add type*. Resize, Mips and Compression each have a *Use* list with Default, On and Off. Compression also has *Optimise* with the same choices, dimmed outside Parallax and Shine and glow. Resize also has Max and Min. Mips has Build (Default, Add missing or Rebuild), Bake and Fill.
- Show All types first, then the families in Resize order. Hide empty headings. Changing type moves the line with its keyboard focus and leaves the file order alone. The type list has the same headings and arrow keys skip them.
- A rule without a line for the texture's type does not fit it, so a later rule can. A line for the exact type beats "All types" in the same rule. (Call)
- Each field starts at **Default**. Read it from the winning line, then the matching line in *All textures*, then the main window. On and Off override the main switch. A rule can use the main sizes even when Resize is off there. Bake and Fill offer only Default and Off. Each needs its main switch on and neither line set to Off. The Include switches always win.
- The group heading shows "(off)" for a main switch that is off. Fields are greyed when their function is off for that line and stay editable. *Use* is always bright.
- *All textures* always exists. Its name, note and lines are editable. Its match and position are fixed and it cannot be removed. *Edit rules* counts it only when a field differs from Default.

The other built-in rules can be changed or removed. *Restore built-in rules* restores the following defaults and keeps the user's own rules.

| Rule | Sizes max / min | Other |
|---|---|---|
| Mountains | 4096 / 4096 | |
| Skin | colour and normal 4096 / 4096, shine half of colour / 1024 | PBR skin the same |
| Face tints, a texture path rule for `textures/actors/character/facegendata/**` | 1024 / 256 | |
| Dragons | 4096 / 4096 | |
| Menus, sky, LOD, gradients | no limit | no mips, no compression or optimisation |
| All textures | Default | one All types line with every field at Default |

**`mippr.toml`** lies beside the exe and holds everything the window shows, plus: `summary_first`, `complete_at`, `compress_min_side`, `include_bsa`, `threads`. The window writes it on Start and on close, keeping comments. A mistake in it is shown with its line, and the run does not start. (Call)

The match for *All textures* is `all = true`. Older files get this rule on load. In `[compress]`, `optimise` defaults to false. In rule lines, `resize`, `mips`, `compress` and `optimise` take true or false and `build` takes "add" or "rebuild". Omitted fields mean Default. On save, the old `mips = "leave"` becomes `mips = false` and the old "add" and "rebuild" values move to `build`.

## Files and safety
- Originals are never opened for writing. Output goes only to the chosen output folder, by default `MippRs_Output` in the MO2 mods folder, under the same `textures\...` path.
- Textures in BSAs are included; their results are written as loose files, which win over BSAs. `include_bsa = false` turns it off. (Call)
- A record in the output folder holds, per file, the hash written, the source's path, size and date, and the edits. A file there that the record does not know is never overwritten or deleted; it is listed. Writing goes through `engine::publish`.
- In the report settings, a part switched off in the main window and on in a rule reads "off, on in rules".
- **The output always matches the window.** When a main switch is off and a previous result would lose that edit, try turning the switch on with the answers given so far. Ask only if this restores the edit for at least one affected texture. "This removes the mipmaps from your last run. Keep them too?" Keep uses the trial plan and turns the switch on for this run.
- A second run writes only what changed, and removes its own files whose source is gone or needs no edit any more. A source that cannot be read, such as a missing drive or a damaged BSA, is not gone: its file stays and is listed.
- If a plugin, mesh or PBR file cannot be read, MippRs may change or remove an earlier result without asking when another file still names the texture. The original stays safe and the next complete run corrects the result.
- An output folder belongs to one MO2 profile. With another profile the app asks for another folder. (Call)
- Each result is read back before it is published: header valid, kept mips equal to the source, chain as planned. A texture that fails is skipped and listed; the run goes on.
- At the end the app says to enable the output mod and put it last, and to run MippRs after PGPatcher and other texture tools.

## Look
One window of about 760 x 720, not maximisable, in the layout of PGPatcher's launcher. Tessalith's dark colours and its egui spacing; the light theme follows the system as in Tessalith. All controls work by keyboard and have names for screen readers. Every type and switch has a tooltip of one plain sentence.

## Needed from Tessalith
1. Compress a finished DDS: every stored level, 2D and cube, to BC7, BC5 or BC4.
2. `add` and `replace`: a switch for the fill behind transparency.
3. `add` and `replace`: bake a given normal map into the roughness of an RMAOS or the gloss of a complex material.
4. `modscan`: one query that returns all winning textures with slot, shader type, flags, alpha and mesh path, on the meshes the game loads; texture names from other plugin records; a scan that leaves one mod out.
5. The reader for the PBR JSON files, now inside the GUI crate, as a library.
6. MippRs builds cube chains with `texcore::cube::sample::mip_chain`.
7. MippRs uses `is_complex_grass` and runs `add` or `replace` on each half.
8. `add` and `replace`: an argument for the encoding quality (Fast, Default, Max). Done in `8d7e16689`: `add` and `replace` take `engine::config::Effort`. The pin moves with stage 2. Item 1 should take the same argument.

1 to 3 and 8 extend `engine::mip_edit`; 4 and 5 belong to the team that owns `modscan` and the GUI's mesh view. MippRs' `settings`, `rules` and both windows do not wait for any of them.

## Order of work
1. `settings`, `rules` and the two windows, with made-up facts.
2. `facts` and the run that makes mipmaps and resizes, once items 4 and 5 are in Tessalith. First version to try on a real mod list.
3. Compression, fill and bake as Tessalith delivers them. Until then the window does not show them.

## How we know it is right
- `rules`: table tests for every sentence about max, min, relative sizes, rule order, switches and presets.
- `facts`: small generated meshes and plugins for every type and kind.
- `work`: generated textures in temporary folders: originals unchanged, foreign files kept, second run writes nothing, cancel and continue, full disk.
- Windows: kittest for presets turning to Custom, greying, hiding, keyboard use.
- A read-only trial on a real mod list with counts per type and reason, then a look in the game near, far and at a menu.
- No game or mod files in the repository.

## Left to the builder
File and module names, database queries, the record's format, number of threads, wording of tooltips and reasons.
