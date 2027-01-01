# MippRs app, stage 2: read the mods and change textures. Implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Start scans the MO2 profile, decides per texture, makes mipmaps, resizes, compresses, and writes the results into the output mod. First version to try on a real mod list.

**Architecture:** `facts` turns the scan's rows into the `Fact`s that stage 1's `rules::plan` takes. `files` reads textures from folders and archives, `work` edits one texture in memory, `output` owns everything in the output folder, `run` joins them on a worker thread behind stage 1's `Runner`. Each part is tested alone with made-up input.

**Tech Stack:** as stage 1, plus `vfs`, serde_json, rayon. Tessalith at the commit SDC Main names once `feat/mip-compress` is in its main (written against 375d192e9 and 52b6cac65).

**Spec:** docs/superpowers/specs/2026-12-31-mippr-app-design.md. Interface of the scan: crates/modscan/src/facts.rs and pbr.rs in the Tessalith checkout.

## Global Constraints
- Order of work items 2 and 3 of the spec. The build starts when the controller has put the final `.superpowers/app2.Cargo.toml` and `.lock` in place; the interfaces named here are checked against that commit first, and differences are reported before coding.
- Dependencies are exactly `.superpowers/app2.Cargo.toml` and `.superpowers/app2.Cargo.lock`. Always `--offline`, never `cargo update`.
- Originals are never opened for writing. Every write, rename and delete happens inside the output folder, MippRs' own folder in `%LOCALAPPDATA%\MippRs`, or beside the exe (`mippr.toml`, `mippr-report.txt`).
- Textures in the output folder are written only with `engine::publish::publish` and deleted only with `engine::publish::remove_if`. A file there that MippRs cannot prove to be its own is never changed.
- Unread is not missing: whatever could not be read is listed with its reason, and nothing is deleted because of it.
- Tests use temporary folders only. Never `G:\`, `C:\_mount`, `%LOCALAPPDATA%` or a real instance, except Task 8, which reads `G:\Acherus` and writes only under its own scratch folder.
- `#![forbid(unsafe_code)]` stays in the library. Window text in plain short English.
- Code run per texture (110,000) or per texture use (520,000) allocates nothing it does not keep and searches no list.
- Gates: `bash .superpowers/gates.sh`. One commit per task, explicit paths, message ends with `Assisted-by: Claude Code`.

## Design
| File | Holds |
|---|---|
| `src/facts.rs` | scan rows to `Found` (fact, where it lies, how new mips are made) |
| `src/files.rs` | reading a texture from a folder or archive, header facts, their cache |
| `src/work.rs` | the edit of one texture in memory, with its check |
| `src/output.rs` | the output folder: what is ours, writing, removing, recovery |
| `src/run.rs` | the whole run, `Worker` (the `Runner`), the report |

Not in this stage, and told to the owner: new mips for cubemaps and complex grass, unticking single textures in the summary (a rule for a single texture does the same).

Accepted risks (rulings): another program that swaps a folder for a link in the moment between our check and our write; someone forging MippRs' own record; a user's file that is byte for byte what an interrupted run was about to write at that path counts as ours, because MippRs can make the same bytes again.

## Review Focus
1. The program is killed or the PC loses power at any point: the next run goes on, knows its own files, leaves no half file and loses no file of the user. (Task 5)
2. A drive, mod folder or archive is missing this time: nothing from the last run is deleted or replaced by a worse copy. (Task 6)
3. The user edited or replaced a file in the output mod, put own files there (even identical ones), or made a folder in it a link to another mod: all stay. (Task 5)
4. The output folder is chosen badly: another mod, the mods folder, the game's Data, overwrite. Start refuses with a plain sentence. (Task 5)
5. A broken or odd DDS (cut off, no pixels, huge sides in the header): skipped and listed, the run goes on. (Task 3, 4 and 6)

---

### Task 1: New Tessalith version and the encoding quality

**Files:** Modify `Cargo.toml`, `Cargo.lock` (copy the two named files), `src/settings.rs`, `src/config.rs`, `src/window/main_ui.rs`, `examples/check.rs`, `examples/quality.rs`, `README.md`, `docs/backend.md`, tests.

**Interfaces, produces:** `pub enum Quality { Fast, Default, Max }` (`Copy, Eq, Ord, Hash`), `Settings::quality: Quality`, `Quality::effort(self) -> engine::config::Effort`.

- *Make mipmaps* sets Fast, *Make mipmaps and compress textures* sets Default, the Resize presets and Custom leave it. `Settings::default()` has Fast. Changing it turns a mipmap preset into Custom and leaves a Resize preset.
- Toml: `[encoding]` with `quality = "fast" # fast, default or max`, between `[mipmaps]` and `[compress]`. When the key is missing, the value is that of the file's preset, and Default for the Resize presets and Custom. So files of stage 1 keep their preset.
- Window: a list "Encoding quality" (Fast, Default, Max) in the Mips group below *Rebuild all*, greyed with mips off. Tooltip: "Fast is enough for most textures. Max takes about four times as long."
- The examples use `Effort::Max`, so their results stay comparable.

- [ ] **Step 1: Write failing tests:** `presets_match_the_table` with quality; `quality_makes_only_mipmap_presets_custom`; config: round trip, `a_stage_1_file_keeps_its_preset` (a file without `[encoding]` and preset make-mipmaps stays MakeMipmaps with Fast, custom gives Default), error with line for `quality = "best"`; window: choosing Max by mouse and by keyboard.
- [ ] **Step 2:** run them, they fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** gates, and `check` from the examples still passes its own tests.
- [ ] **Step 5: Commit** "Encoding quality, new Tessalith version".

### Task 2: What a texture is

**Files:** Create `src/facts.rs`, `tests/facts.rs`. Modify `src/lib.rs`, `src/rules.rs`, `tests/rules.rs`. In `rules`: `Fact::meshes` becomes `Vec<Arc<str>>`; `Fact` gets `pub one_way: bool` (default true), and false blocks new mips with `SeveralTypes` like several types do, while stored sizes can still be used; empty `levels` is allowed and gives, after `NotNamed`, `PbrOff` and `ComplexOff`, the new `Skip::Unread` "it could not be read", also for colour textures others depend on.

**Interfaces.** Consumes `modscan::facts::{WinningTexture, TextureUse, MeshTexture, MeshRecord, RecordTexture, TxstLink}`, `modscan::store::ShapeView`, `modscan::plugin_store::TX_TO_NIF`, `modscan::pbr::{PbrRead, Named}`. Produces:
```rust
pub enum Make { Colour, ColourData, Normal, ModelSpace, Stored }   // Colour goes by alpha use, ColourData = Colour(Alpha::Data)
pub struct Found { pub fact: Fact /* levels still empty */, pub place: Place, pub make: Option<Make>, pub probe: Probe, pub normal: Option<String> /* tangent normal of its set, for the bake */ }
pub struct Place { pub root: PathBuf, pub in_archive: bool }
pub enum Probe { None, Complex /* environment mask: may be complex material */, Grass /* may be complex grass */ }
pub struct Rows<'a> { pub textures: &'a [WinningTexture], pub mesh_textures: &'a [MeshTexture], pub mesh_records: &'a [MeshRecord],
    pub record_textures: &'a [RecordTexture], pub txst_links: &'a [TxstLink], pub patcher: &'a PbrRead, pub sets: &'a PbrRead, pub objects: &'a PbrRead,
    pub swapped: &'a HashMap<String, Vec<ShapeView>>,   // shapes of every mesh that has swaps: Store::winners and shapes_of
    pub face_tints: &'a [(String, PathBuf)] }
pub struct Collector { /* private */ }
impl Collector { pub fn new(rows: &Rows) -> Collector; pub fn mesh_use(&mut self, u: &TextureUse<'_>); pub fn finish(self) -> Vec<Found> /* by path */ }
```

Slots of a lighting shape (numbers as in `TextureUse::slot`, from 0). PBR = `slsf2` bit 23 (True PBR):
| Slot | Standard | Make | PBR | Make |
|---|---|---|---|---|
| 0 | Colour | Colour | PbrColour | Colour |
| 1 | Normal | ModelSpace with `slsf1` bit 12, else Normal | PbrNormal | Normal |
| 2 | Shine (glow, `_sk`) | ColourData | Shine | ColourData |
| 3 | Parallax for shader type 3 and 7; Shine for type 4 (face detail); else no type | Stored | Parallax | Stored |
| 4 | Cubemap | none | no type | |
| 5 | Shine, `Probe::Complex` | Stored | Rmaos | Stored |
| 6 | Colour for type 11 (inner layer) and type 4 (face tint); else no type | ColourData | Feature1 | ColourData for fuzz (type 11, bit 25 set, bit 24 clear), else Normal |
| 7 | Shine | Stored with `slsf1` bit 12 (model-space normals make it the specular map); else ColourData with `slsf2` bit 27 (light from behind), else Stored | Feature2 | ColourData |
| 8 | no type | | no type | |

Effect shapes: slot 0 Colour; slot 1 no type, `gradient`. "No type" means used but unclear: the texture counts as named, and a clear use elsewhere decides.

Records: `TXST` fields become slots through `TX_TO_NIF` (TX02 is slot 5, the mask; TX03 slot 2, glow; TX04 slot 3, height; TX05 slot 4, cube). When a swap puts the TXST on a shape, the shape's shader type and flags decide as if the textures were in the mesh, with its alpha. Without a shape: the standard column, where slot 3 is Parallax, slot 6 ColourData and slot 7 Stored, and `txst_flags` value 4 makes slot 1 ModelSpace. A set is PBR when its shape is, when `sets` has a file with its EDID, or when the path lies under `textures/pbr/`; a MATO is PBR when `objects` has its EDID.
Swaps find their shape by 3D index, as `txst_choices` in Tessalith's `gui/src/model/meshes/txst_preview.rs`: both present, `u32::try_from(index)` equal to `ShapeView::index3d`. An ARMA skin swap (`is_skin()`) goes on every lighting shape of that mesh with shader type 5. No such shape: as without a shape. Names are never used for this. EFSH ICON and ICO2, SPGD ICON, EYES ICON: Colour. EFSH NAM8 and NAM9: no type, gradient. CELL and WRLD XWEM: Cubemap. RACE TINT: Shine, Stored. WTHR and CLMT: Colour, kind Untouched. All others: no type.
PBR JSON: `Named::Put` (slot from 0) has the type of its slot in the PBR column. A `Stem` names the winning files under `textures/pbr/` whose path, without extension and type suffix, ends with the stem (or the entry's `rename`) on whole folder names. Put the stems in one set and look up each such file's tails, never every file per stem. Their suffix gives the type where no mesh, TXST or `Put` gives a slot: none PbrColour, `_n` PbrNormal, `_g` Shine as ColourData, `_p` Parallax, `_rmaos` Rmaos, `_cnr` Feature1, `_f` Feature1 as fuzz, `_s` Feature2. `path_contains` and `matchN` entries name the files under `textures/pbr/` that `pgpsim::matched_path` gives for the shapes they match; only shapes of meshes PGPatcher has not patched are tried, through `pgpsim::MatchIndex`. A standard texture is never made PBR by an entry that matches it: after PGPatcher the meshes themselves name the PBR files. (Call)
Textures that only `mesh_textures` or a record without a type names: the suffix settles the type (`_n` Normal, `_msn` Normal as ModelSpace, `_g` and `_sk` Shine as ColourData, `_m` and `_em` Shine with `Probe::Complex`, `_s` Shine, `_p` Parallax, `_e` Cubemap, `_i` Colour as ColourData); any other name stays without a type.

Across uses: `primary` is the type of the lowest slot of all uses with a type, and of the PBR use when both have that slot; `types` holds all; `fact.pbr` when any use is PBR or the path lies under `textures/pbr/`. Two uses of one type with different `Make` give `make: None` and `one_way: false`. `colours` holds the slot 0 textures of every shape and texture set it is in, `has_normal` whether one of them has a tangent normal in slot 1, and `normal` is the first such by path. Alpha use from the shapes that have it in slot 0: a test (bit 9) gives Cutout with the largest threshold, else blending (bit 0) gives Blend, else Data.

Kinds, by the spec's table: folders are compared after `dlc01/`, `dlc02/` and `_byoh/` are dropped; `source_mesh` counts instead of `mesh` when there is one. Skin: shader type 4 or 5, TXST links from ARMA NAM0/NAM1 and NPC_ FTST, RACE body textures (ANAM, MODL). Hair: shader type 6, head parts with `part_type` 3. Armour: ARMO and ARMA. Weapons: WEAP and AMMO. Clutter: MISC, CONT, FURN and the two folders. Landscape: LTEX links. Grass: GRAS meshes. Untouched also: everything under `textures/interface/`, `textures/sky/`, `textures/terrain/`, `textures/lod/`, `textures/dyndolod/`, a folder named `lod`, `textures/effects/gradients/` (gradient), and these count as named. A texture of kind Grass whose type is Colour gets `Probe::Grass`.
Face tints: one `Found` per entry, type Colour, make ColourData, no kind, whatever else names it.

- [ ] **Step 1: Write failing tests** in `tests/facts.rs`, rows written by hand:
  - `standard_slots`, `pbr_slots`, `effect_slots`: one table test per column, each slot with its type, make and probe.
  - `coat_and_fuzz_differ`: type 11 with bits 24 and 25 is a coat, with 25 alone fuzz.
  - `a_mesh_beats_the_name`: `wall_n.dds` in slot 0 is Colour; named only by a sky block it is Normal; named by nothing `named` is false.
  - `records_name_and_type`: all eight TXST fields with type and make, the model-space flag, LTEX to Landscape, EFSH palette as gradient, WTHR untouched, RACE tint.
  - `pbr_folder_by_suffix_and_put_by_slot`: a file under `textures/pbr/` that nothing names stays unnamed, a stem matches in a deeper folder but not half a folder name, `rename` counts, a `Put` overrules its suffix, a standard texture that only a `Match` names stays unnamed.
  - `pbr_by_edid`: a TXST in `sets`, a MATO in `objects`.
  - `slot_7_with_both_flags`: bit 12 and 27 together, each alone, none.
  - `a_swap_goes_on_its_shape`: two shapes with the same name and different alpha and PBR bit, the swap on the second; a skin swap on the skin shape only; an index that no shape has.
  - `uses_add_up`: colour and mask in two shapes give two types, primary Colour; PBR with standard gives pbr; a standard slot 0 with a PBR slot 5 has primary Colour; a normal map that is tangent in one and model space in another has one type, no make and `one_way` false.
  - `alpha_use_takes_the_strictest`: none, blend, test 128 and 200, test with blend.
  - `colours_and_normal_come_from_the_same_shape`: two shapes of one mesh with the same name do not mix.
  - `kinds`: each kind once, a DLC mountain, a duplicate under `_pgpatcher_dups` by its source, an armour through its ARMA, an eye part that is not hair.
  - `face_tints_need_no_use`.
- [ ] **Step 2:** they fail against a stub.
- [ ] **Step 3: Implement.** `mesh_use` runs 520,000 times.
- [ ] **Step 4:** gates. Then break and restore one at a time: the TXST slot order, PBR bit, lowest slot, same-shape rule. Each fails a test.
- [ ] **Step 5: Commit** "Work out what a texture is".

### Task 3: Read textures and their headers

**Files:** Create `src/files.rs`, `tests/files.rs`. Modify `src/lib.rs`.

**Interfaces.** Consumes `Place`, `Probe`. Produces:
```rust
pub struct Source { pub bytes: Vec<u8>, pub stamp: Stamp }
pub struct Stamp { pub size: u64, pub mtime: u64 }        // of the loose file, or of the archive; serde
pub struct Head { pub levels: Vec<(u32, u32)>, pub format: String /* DdsPixelFormat, as Debug */, pub block: bool, pub cube: bool, pub compressible: bool, pub mips_possible: bool, pub complex: bool, pub grass: bool }   // serde
pub struct Files { /* open archives by path, each opened once */ }
impl Files { pub fn new() -> Files; pub fn read(&self, place: &Place, path: &str) -> Result<Source, String>; }   // &self, Sync
pub fn head(bytes: &[u8], probe: Probe) -> Result<Head, String>;
pub struct Heads { /* cache */ }
impl Heads { pub fn open(file: &Path) -> Heads /* unreadable or other version: empty */; pub fn get(&self, files: &Files, place: &Place, path: &str, probe: Probe) -> Result<Head, String>; pub fn save(&self) -> io::Result<()>; }
```
- A texture is read whole, once; `head` parses those bytes. `mips_possible` = `engine::mip_edit::levels_to_add` does not refuse. Arrays and volumes are an error "not an ordinary texture".
- `complex`: Community Shaders' own test on the smallest stored level: mean alpha below 251 and not (grey within 4 codes and not black), as `CsComplexGate` in `engine/src/validate/mod.rs`; formats without alpha are never complex. `grass`: `engine::mip_edit::is_complex_grass`.
- `Heads::get` is called 4 at a time; the caller keeps the bytes read at once within the 1 GiB of Task 6, counting a file at 1 time its size, and 20 bytes per texel of the top level more with `Probe::Grass`.
- The cache key is root, path, probe and stamp. It is `heads.json` beside the scan database, written atomically. 110,000 entries: only entries used in this run are kept.
- A panic in the parser or decoder becomes an error for that texture.

- [ ] **Step 1: Write failing tests:** `loose_and_archived_files_read_the_same` (build a small archive with `vfs::write_bsa` or what vfs offers); `names_in_an_archive_ignore_case`; `heads_say_what_the_rules_need` (table: BC1, BC7 sRGB, RGBA8, RGB8, L16, cube, DXT4); `complex_material_by_the_smallest_level` (alpha 250 coloured yes, 251 no, grey no, black with alpha 100 yes, BC4 no); `complex_grass_only_when_both_halves_say_so`; `a_changed_file_is_read_again_and_an_unchanged_one_is_not` (count reads); `broken_files_are_errors` (empty, 100 bytes, cut off in level 0, width 4 billion); `a_damaged_cache_is_ignored`.
- [ ] **Step 2 to 4:** fail, implement, gates.
- [ ] **Step 5: Commit** "Read textures from folders and archives".

### Task 4: Edit one texture

**Files:** Create `src/work.rs`, `tests/work.rs`. Modify `src/lib.rs`.

**Interfaces.** Consumes `rules::Edit`, `rules::AlphaUse`, `Make`, `Head`, `engine::mip_edit`. Produces:
```rust
pub struct Job { pub mips: Option<Mips>, pub content: Option<Content>, pub to: Option<(u32, u32)>, pub compress: bool, pub effort: Effort, pub ty: Type }
impl Job { pub fn new(edit: &Edit, ty: Type, make: Option<Make>, alpha: AlphaUse, quality: Quality) -> Result<Job, String>; pub fn key(&self, normal: Option<&NormalId>) -> String }
pub struct NormalId { pub path: String, pub place: Place, pub stamp: Stamp }
pub fn edit(bytes: &[u8], normal: Option<&[u8]>, job: &Job) -> Result<Vec<u8>, String>;      // edits, then checks itself
pub fn memory(head: &Head, file_bytes: u64, normal: Option<(&Head, u64)>, job: &Job) -> u64;       // as `estimate` in Tessalith's crates/cli/src/mip.rs
pub fn result_bytes(head: &Head, job: &Job) -> u64;                  // for the space check: never below the real size, at most 148 bytes above
```
- Mips first, then `mip_edit::resize` to the long side of `to`, then `mip_edit::compress`. `Options`: the effort, `keep_hidden_colour` when `Mips::fill` is off, and with `Mips::bake` `Bake::Roughness` for RMAOS or `Bake::Gloss` for complex material with the normal's bytes. When Tessalith refuses the normal, the mips are made without it and the report says so; a normal that cannot be read is an error of this texture, so its earlier result stays. Compression with the content of the type, `Linear` when there is none. Make to Content: Colour by alpha use (`Blend`, `Cutout { threshold }`, `Data`), ColourData `Colour(Alpha::Data)`, Normal, ModelSpace `ModelSpaceNormal`, Stored `Linear`. `NothingToDo` from `add` on a full chain is fine when a resize follows.
- `key` names everything the bytes depend on besides the source: the Tessalith commit, add or rebuild, content with threshold, effort, target size, fill, bake with the normal's path, place and stamp, compression.
- `memory` starts from Tessalith's `estimate`, and adds for the bake the normal's file and 24 bytes per texel of its top level, for compression 8 bytes per texel of all levels and faces. The implementer checks both numbers against the buffers in `mip_edit/variance.rs` and `finished.rs` and raises them if those hold more.
- The check reads the result back: the header parses, format, sRGB tag and alpha mode are the source's (after compression: BC7, BC5 or BC4 by the spec's table, tag kept), the top is `to` or the old top, the chain ends at 1x1 after an edit of mips and where it ended before otherwise, and every level kept from the source is byte for byte the same unless it was compressed. A failed check is an error, never a file.

- [ ] **Step 1: Write failing tests** on generated textures: `adds_rebuilds_and_resizes` (BC1, BC3, BC7, RGBA8; kept bytes equal, sizes exact); `resize_after_add_uses_a_made_level` (one level of 256 to 64); `each_make_gives_its_content`; `the_check_catches` a changed kept byte, a missing level and another format (test the check on hand-made wrong results); `the_key_changes_with_every_input`, also for two normals of one archive with equal stamps; `memory_counts_the_normal` (a small mask with a 4096 normal); `result_bytes_is_never_too_small` against real results, legacy and DX10 headers, a cube; `bake_and_fill_change_only_new_levels` and a refused normal gives plain mips; `compresses_by_the_table` with and without mips and resize, a cube face by face; `odd_sizes` 20x12 and 1x8.
- [ ] **Step 2 to 4:** fail, implement, gates.
- [ ] **Step 5: Commit** "Edit one texture and check it".

### Task 5: The output folder

**Files:** Create `src/output.rs`, `tests/output.rs`. Modify `src/lib.rs`.

**Interfaces.** Consumes `engine::publish::{publish, observe, remove_if, is_reparse_point, Claim, Observation, Outcome, Removed}`, `Stamp`. Produces:
```rust
pub fn check_folder(out: &Path, inst: &Instance) -> Result<(), String>;
pub fn safe_path(path: &str) -> Option<PathBuf>;     // textures/..., relative
pub struct Origin { pub root: PathBuf, pub in_archive: bool, pub mod_folder: Option<PathBuf> }    // serde
pub struct Entry { pub sha256: String, pub size: u64, pub mtime: u64, pub source: Origin, pub source_stamp: Stamp, pub key: String, pub mips: bool, pub resized: bool, pub compressed: bool }
pub enum Put { Written, Same, Foreign(String) }
pub enum Gone { Removed, Foreign(String), Kept { at: PathBuf, why: String } }
pub struct Output { /* private */ }
impl Output {
    pub fn open(dir: &Path, inst: &Instance) -> Result<Output, String>;
    pub fn accepted_gaps(&self) -> &BTreeSet<String>;  pub fn accept_gaps(&mut self, gaps: BTreeSet<String>);
    pub fn entries(&self) -> Vec<(String, Entry)>;
    pub fn current(&self, path: &str, source: &Origin, stamp: &Stamp, key: &str) -> bool;
    pub fn put(&self, path: &str, bytes: &[u8], entry: Entry) -> Result<Put, String>;    // &self: several threads
    pub fn remove(&self, path: &str) -> Result<Gone, String>;
    pub fn save(&self) -> Result<(), String>;
}
```
**What makes a file ours:** the record or the journal. A file that lies there without either is not ours, even if its bytes are equal.
- `mippr-record.json` in the output folder: version, instance, profile, accepted gaps, files by path. It is always written whole to `mippr-record.json.tmp`, flushed and renamed over the old one; a leftover `.tmp` is overwritten and does not count as a file in the folder. `open` writes it before anything else, so the folder has an identity from the first moment.
- `mippr-journal.jsonl`: one per run. `open` reads an existing one without ever opening it for writing, merges it into the record, saves the record, then deletes the journal by name and makes a new one with `create_new`, held open without sharing for the whole run. Record and journal must be plain files, not links; otherwise, or when they cannot be read, the run stops with the reason. A cut-off last line is dropped.
- `put`: look at the destination first. Present and not ours: `Foreign`, also when the bytes are equal, and no journal line. Else line `start {path, entry, before: none or the old hash}`, flushed, then `publish` with that observation (no-clobber when nothing was there), then `done` or `void`. `Adopted` counts as done only when the file was ours before.
- `remove`: `observe` first; another hash than recorded: `Foreign`, nothing is moved. Else line `removing {path, hash}`, `remove_if`, then `removed` or `void`. Every path that `Removed::retained` names goes into `Gone::Kept` and the report.
- Merging reads all lines in order, finished steps too. An unfinished `start`: the file has the new hash: new entry; the `before` hash: old entry; anything else: no entry. An unfinished `removing`: the file has the hash: old entry; anything else: no entry. **Temporary files (`.sdc-*.tmp`, `.kept-*`) in the folders of unfinished steps are never deleted or moved**, only listed in the report with the sentence "MippRs was interrupted here. This may be a file of yours."
- `save` and a step exclude each other (a lock that steps hold shared and `save` alone). `save` writes the record, then empties the journal through the open handle.
- **Every path is checked before every operation**, whether it comes from the scan, an archive, the record or the journal: `safe_path` wants `textures/` first and only ordinary names after it, no `..`, `:`, empty part, trailing dot or space, or device name. Then no existing folder between the output folder and the file may be a link or junction (`is_reparse_point` of each). Otherwise `Foreign("a folder on the way is a link")`. The same before removing folders that became empty, which happens only below `textures`.
- `current`: this source, stamp and key, and the file has the recorded size and time; when only the time differs, the hash decides.
- `check_folder` refuses, each with its own sentence: an empty path, the mods folder or a parent of it, the game's folder or anything in it, the overwrite folder, a folder inside another mod, an existing folder that has files but no MippRs record (`meta.ini` alone is fine), and a record of another instance or profile. Compared after links are resolved.

- [ ] **Step 1: Write failing tests:**
  - `a_second_run_finds_its_files_current`, `a_changed_source_or_key_is_not_current`.
  - `foreign_files_stay`: put and remove over a user's file, over one with **equal bytes**, over an edited one, over a link.
  - `a_crash_at_every_point_is_recovered`: a hook stops `put` and `remove` after each of their steps (before the line, after the line, after publish, after the move aside); open again; for every point the table says ours, old entry or not ours, and that no file was lost. Also a crash before the first `save`.
  - `a_foreign_file_that_replaces_ours_during_a_removal_is_kept_and_named`.
  - `saving_during_steps_loses_none`: eight threads put while another saves in a loop; drop without a last save; open knows every file.
  - `a_junction_inside_the_output_is_never_followed`: `textures\armor` becomes a junction to another mod that holds an identical file; put, remove and folder clean-up leave that mod untouched.
  - `escaping_paths_are_refused`: `textures/../../x.dds`, `textures\..\x`, `c:/x`, `textures/con.dds`, `textures/a./b.dds`, also out of a hand-made record.
  - `temporary_files_are_only_listed` (a user's `.sdc-del-0.tmp` with equal bytes beside ours), `record_and_journal_links_are_refused` with the target's bytes checked, `a_hard_linked_journal_is_never_written`, `a_crash_while_saving` (before and after the rename, before the journal is emptied), `an_unreadable_record_stops`, `a_cut_off_last_line`, `remove_cleans_empty_folders_only`, `check_folder` table with a junction to the mods folder.
- [ ] **Step 2 to 4:** fail, implement, gates. Then break and restore: claim by equal bytes, the lock, the junction check, the journal line before publish. Each fails a test.
- [ ] **Step 5: Commit** "Keep track of the output folder".

### Task 6: The run

**Files:** Create `src/run.rs`, `tests/run.rs`, `tests/kit/` (small mesh, plugin and MO2 builders; the ones in Tessalith's `nif/tests/builder`, `esp/tests/common` and `modscan/tests/common` may be copied, same licence and owner, say so in the file). Modify `src/lib.rs`, `src/window/mod.rs`, `src/window/main_ui.rs`, `src/main.rs`, `tests/window.rs` (only what the changed trait needs to compile; the question window itself is Task 7).

**Interfaces.** Consumes all above and `modscan::{scan, store::Store, mo2::Instance, pbr}`. Changes stage 1's types:
```rust
pub enum Status { Idle, Running { phase: String, done: usize, total: usize }, Ask { text: String, answers: Vec<String> }, Done(String), Failed(String) }
pub trait Runner { fn start(&mut self, s: &Settings) -> Result<(), String>; fn cancel(&mut self); fn answer(&mut self, index: usize); fn status(&self) -> Status; }
```
Produces `pub struct Host { pub data: PathBuf, pub report: PathBuf, pub free_space: fn(&Path) -> Option<u64>, pub processes: fn() -> Vec<String> }` and `pub struct Worker` with `pub fn new(host: Host) -> Worker`, `impl Runner for Worker`.

Steps, with the phase text:
1. One run at a time on this PC: `engine::publish::FileLock` on `<data>\run.lock`, held to the end, else "MippRs is already working in another window." Then `Instance::load`, `check_folder`, `Output::open`. `leave_out` is the output folder.
2. "Reading your mods": `scan::run` into `<data>\scan.db`. `PgpRunning`: phase "Waiting for PGPatcher to finish", again every 2 seconds.
3. "Looking at textures": inside one `Store::snapshot` the outcome and all rows, then the PBR files, face tints (only `textures/actors/character/facegendata`; loose ones from `modscan::mo2::loose_origins`, highest priority wins; then those in the archives of `modscan::archives::active_bsas`, highest rank wins), then `Collector`. `Never` and `Unfinished` fail the run with a plain sentence. Archives are left out with `include_bsa = false`.
4. **Gaps.** A gap is anything that could hide a file or a use: every `Missing` of the outcome, `Report::missing_mods` and `problems`, a mod folder of the modlist that cannot be listed, unread plugins, `plugin_errors`, `unread_meshes`, problems of the PBR files. Gaps that the record does not know yet are asked about once: "These could not be read: Mod X, Y.bsa and 3 more. Results may be wrong without them." with "Go on" and "Stop". Go on remembers them, so a list with two broken meshes does not ask every time. A gap that is gone is forgotten.
5. "Reading texture headers", 4 at a time: only for textures that are named and not ruled out by an Include switch. Complex material: type Shine becomes Complex. All others keep empty `levels`, which the plan answers with their reason.
6. `rules::plan`. When the last run had mipmaps, resizing or compression on, that part is off now and files of it are in the record, ask once: "This removes the mipmaps from your last run. Keep them too?" ("the smaller textures", "the compressed textures") with "Keep", "Remove", "Cancel". Keep plans again with that part on; it does not change `mippr.toml`.
7. Space: the sum of `result_bytes` of all textures to write, plus 2 GB, must be free. What gets replaced is not subtracted, because the new file is written beside the old one: "MippRs needs 14 GB on F:, 9 GB are free."
8. With `summary_first`: the report is written as a preview, then ask "412 textures would change and need 3.1 GB. Details are in mippr-report.txt. Write them now?" with "Write" and "Cancel".
9. "Writing textures": the decisions of the table below are made for every path **before the first write** and carried out here. Textures whose output is `current` are skipped. The rest 4 at a time within 1 GiB by `memory` (a larger one runs alone), largest first, in a rayon pool of `threads` cores (0: all but one). Read, edit, put. `save` every 30 seconds and at the end.
10. "Cleaning up": the removals of the same table, never after a cancel or a stop.
11. Report, `save`, status.

**What happens to an earlier result.** `fn old_source(entry) -> Here | Gone | Unknown`, looked up on the drive, never taken from the scan alone:
- Unknown first: the mod or archive is named by any gap of this scan, even if it can be read again by now.
- Gone: the modlist was read and the mod is switched off or not in it. Or, walking down from the mod's folder (which can be listed and is not empty) with `symlink_metadata`, every folder is a real folder that can be listed until one plainly does not hold the next name. Or the archive opens and does not hold the file. Or the archive is missing from a folder that can be listed and is not empty.
- Here: the file or archive entry is there and readable. Everything else, a link on the way too, is Unknown.

`fn decide(...) -> Decision { Keep(reason), Write, Remove, Nothing }` is one pure function, and **the first row that fits wins**:
| # | The texture now | Earlier result |
|---|---|---|
| 1 | left out by an Include switch or `include_bsa` | Remove |
| 2 | could not be read this time | Keep, listed |
| 3 | its old source is Unknown | Keep, listed |
| 4 | no winning texture, old source Here | Keep, listed |
| 5 | no winning texture, old source Gone | Remove |
| 6 | there is a gap, and it is named by nothing or its use is unclear | Keep, listed |
| 7 | no edit wanted | Remove |
| 8 | an edit wanted | Write when not current, else Nothing |

A texture without an earlier result: Write when an edit is wanted, else Nothing. An edit that fails while writing keeps the earlier result.

Cancel: the files in work are finished, the rest is left, status "Cancelled. 120 of 412 textures are written. Start goes on from there." A disk that becomes full stops the run in the same way. An error in one texture never stops the run.
`mippr-report.txt`: when, settings in one line, counts, sizes before and after, then textures grouped by reason (`Skip::text`, errors, files that stayed with their reason and place, gaps), at most 200 paths per group and the number of the rest, files that were kept at another place always all; changed textures with old and new size. Done text: "412 textures changed, 3.1 GB. 7 need a look, see mippr-report.txt. Enable MippRs_Output in Mod Organizer and put it last." (the real folder name; the middle sentence only when there are errors or files that stayed).

- [ ] **Step 1: Write failing tests** with a small instance (two mods, three meshes, one plugin, one archive, generated textures of at most 256 px):
  - `a_run_changes_textures_and_leaves_originals_alone`: hashes of all files outside the output folder before and after; the output has exactly the expected paths.
  - `a_second_run_writes_nothing`, `a_changed_source_is_done_again`, `its_own_output_is_not_a_source`.
  - `turning_a_part_off_asks`: Keep, Remove and Cancel.
  - `decide_takes_the_first_row`: every pair of rows that can be true together, as a unit test, among them a locked archive whose lower copy needs no edit, and the only mesh of a texture unread.
  - `the_table_above`: one run per row, among them an enabled mod folder that is gone, a broken junction, an empty mount point, an archive that fails in the scan and can be read afterwards, a folder inside a mod that may not be listed, a locked archive with a lower copy of the same texture in another mod, a mod that was switched off, a mesh that cannot be read any more and alone named a texture.
  - `new_gaps_are_asked_about_once`: Stop changes nothing; after Go on the next run does not ask; a new one asks again.
  - `broken_and_excluded_textures_never_reach_the_planner_with_sizes`: resize on, a broken DDS in slot 0, a PBR colour with PBR off, one named by nothing.
  - `a_second_program_is_told_to_wait`: a real second process with another output and profile.
  - `cancel_keeps_what_is_written_and_goes_on`, `too_little_space_writes_nothing` (with replacements that would fit if they were subtracted), `a_full_disk_stops_cleanly`.
  - `summary_first_writes_only_after_the_answer`, `pgpatcher_running_waits` with cancel while waiting, `archives_can_be_left_out`, `face_tints_are_resized_without_a_mesh` loose and from an archive, `the_report_names_each_reason`.
- [ ] **Step 2 to 4:** fail, implement, gates. The run tests together take under 30 seconds.
- [ ] **Step 5: Commit** "The run".

### Task 7: The program

**Files:** Modify `src/main.rs`, `src/window/mod.rs`, `src/window/main_ui.rs`, `src/window/rules_ui.rs`, `tests/window.rs`, `README.md`.

- `Available` is all true, so compression, bake and fill show.
- `main.rs` uses `Worker`: data folder `%LOCALAPPDATA%\MippRs`, report beside the exe, free space with `GetDiskFreeSpaceExW` (one unsafe call with its SAFETY comment; the path may not exist yet, then its nearest existing parent counts), processes from `modscan::win::process_names` or what modscan offers.
- `Status::Ask` shows a question window with one button per answer; Escape means the last one. Cancel in the main window stays usable while running.
- After a run a button "Open report" beside the status line; `App::set_opener` takes the file to open.
- Closing while a run is on asks "MippRs is still working. Stop after the textures in work?" with "Stop and close" and "Go on". Stopping waits until the worker has ended.
- README: what it does now, what it does not yet, the order (after PGPatcher, output mod last), how to go back (disable or delete the output mod).

- [ ] **Step 1: Write failing tests:** `a_question_is_shown_and_answered` by mouse and keyboard; `all_parts_are_shown`; `closing_during_a_run_asks_and_waits`; `open_report_opens_the_report`; `cancel_works_while_running`.
- [ ] **Step 2 to 4:** fail, implement, gates.
- [ ] **Step 5: Commit** "Start changes textures".

### Task 8: Trial on a real mod list, reading only

**Files:** Create `examples/trial.rs`. Nothing else, unless it finds a fault.

`trial <MO2 folder> <profile> <work folder> [--write N]` runs steps 1 to 5 with the scan database, cache and output all in the work folder, prints the time and the peak memory of each phase, counts per type, per kind and per reason, 20 examples each of Unclear, SeveralTypes, complex material and complex grass, all gaps, and the sum of bytes the run would write. `--write N` also writes the first N textures, spread over all types, into the work folder and compares each with `texcore` reading it back. It ends with one `VERDICT:` line. Output folder checks that need an MO2 mod are not skipped: the work folder is simply outside.
- [ ] Run on `G:\Acherus`, profile Nexus, never writing there; list size and date of ten files before and after as proof.
- [ ] Compare counts per type with the numbers in the design talk: about 77 % of the loose textures named by meshes or plugins; 4,384 loose face tints, those in archives come on top. Explain differences.
- [ ] Second run with the cache: phases 2 to 4 together under 30 seconds.
- [ ] **Commit** "Trial on a real mod list".

## After the last task
Neon reviews the whole branch, at most two rounds. Then the owner runs it on a copy of a profile, looks at the report, and in the game at near and far textures. Merge on their word.
