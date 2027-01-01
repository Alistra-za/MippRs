# MippRs app, stage 1: settings, rules and windows. Implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `mipprs.exe` opens, shows both windows, keeps its settings in `mippr.toml`, and `plan()` decides for every texture what would be done. It does not touch a texture yet.

**Architecture:** One package: the library holds settings, config file, rule logic and window code; `main.rs` only wires them. The rule logic is pure and takes made-up `Fact`s, which stage 2 fills from the mesh scan. The window talks to the later run through the `Runner` trait.

**Tech Stack:** Rust 1.100.1, eframe/egui 0.37.0 (wgpu), egui_kittest 0.37.0, toml_edit 0.25, globset 0.4, rfd 0.17.2, Tessalith crates at `30f886a48`.

**Spec:** docs/superpowers/specs/2026-12-31-mippr-app-design.md, with the mockup 2026-12-31-mippr-window.html beside it. Read both.

## Global Constraints
- Stage 1 covers "Order of work" item 1 of the spec only. No scan, no texture read or written, no encoder call.
- Dependencies are exactly those of `.superpowers/app.Cargo.toml`, with `.superpowers/app.Cargo.lock` as the lock file. Always `--offline`. Never run `cargo update`: a newer `pin-project-lite` is withdrawn.
- Write only in this repository and the build folder. Never write in `F:\ai\dds`, `G:\` or `C:\_mount`. Tests use temporary folders, never `%APPDATA%`, `%LOCALAPPDATA%` or a real MO2 instance.
- `#![forbid(unsafe_code)]` stays in the library.
- The existing examples and their tests keep working; the re-exports in `src/lib.rs` stay.
- Window text is copied from the tables below, sentence case, no jargon beyond the spec's words.
- No game or mod files in the repository.
- Gates: `bash .superpowers/gates.sh` with `CARGO_TARGET_DIR` set by the caller, `CARGO_BUILD_JOBS=6`, `CARGO_INCREMENTAL=0`. Each test run stays under a minute after the build.
- One commit per task, explicit paths, message ends with `Assisted-by: Claude Code`.

## Design
| File | Holds |
|---|---|
| `src/settings.rs` | the data types, labels, default values, presets |
| `src/config.rs` | `mippr.toml`: load, save with comments kept, errors with a line |
| `src/rules.rs` | `Fact`, which rule fits, the size rule, `plan()` |
| `src/window/mod.rs` | `App`, `Runner`, `Status`, `Available`, saving |
| `src/window/look.rs` | Tessalith's colours and spacing |
| `src/window/main_ui.rs`, `src/window/rules_ui.rs` | one window each |
| `src/main.rs` | the exe |
| `tests/settings.rs`, `tests/config.rs`, `tests/rules.rs`, `tests/window.rs` | tests through the public API |

## Review Focus
1. A typo or unknown key in `mippr.toml`: the message names the line, Start is refused, and the file is not overwritten with defaults. (Task 2)
2. `mippr.toml` edited in a text editor while the app is open: closing the app must not silently undo those edits. (Task 2, Task 5)
3. A path pasted from Explorer (`D:\MO2\mods\Some Mod\Textures\Clutter\Pot.dds`), or typed with backslashes, capitals or without `textures`: it matches. (Task 3)
4. An empty or broken path pattern: it matches nothing, is marked in the list, and a broken one refuses Start by name. (Task 3, Task 6)
5. The saved MO2 folder or profile is gone: the window opens, says so, and lets the user choose again. (Task 7)

---

### Task 1: Settings, defaults and presets

**Files:** Create `src/settings.rs`, `tests/settings.rs`. Modify `Cargo.toml`, `Cargo.lock` (copy the two files named in Global Constraints), `src/lib.rs` (`pub mod settings;`).

**Interfaces, produces** (all `Clone, Debug, PartialEq`; every enum but `Match` also `Copy, Eq, PartialOrd, Ord, Hash`):
```rust
pub enum Type { Colour, Normal, Shine, Parallax, Cubemap, Complex, PbrColour, PbrNormal, Rmaos, Feature1, Feature2 }
impl Type { pub const ALL: [Type; 11]; pub fn id(self) -> &'static str; pub fn label(self) -> &'static str;
            pub fn is_pbr(self) -> bool; pub fn is_colour(self) -> bool /* Colour, PbrColour */ ; pub fn bakes(self) -> bool /* Rmaos, Complex */ }
pub enum Kind { Mountains, Skin, Dragons, Armour, Weapons, Buildings, Clutter, Hair, Landscape, Grass, Untouched }
impl Kind { pub const ALL: [Kind; 11]; pub fn id(self) -> &'static str; pub fn label(self) -> &'static str }
pub enum Max { NoLimit, Side(u32), HalfOwn, QuarterOwn, SameAsColour, HalfOfColour }
pub struct Sizes { pub max: Max, pub min: u32 }
pub enum MipMode { Add, Rebuild }
pub enum RuleMips { Leave, Add, Rebuild }
pub enum Preset { MakeMipmaps, MipmapsCompress, Quality, Balanced, Performance, Custom }
pub enum Match { Texture(String), TexturePath(String), MeshPath(String), Kind(Kind) }
impl Match { pub fn group(&self) -> u8 /* 0 single, 1 paths, 2 kinds */ }
pub struct Line { pub ty: Option<Type>, pub max: Option<Max>, pub min: Option<u32>, pub mips: Option<RuleMips>,
                  pub bake_off: bool, pub fill_off: bool, pub compress_off: bool }   // None = Default; Default derive
pub struct Rule { pub source: Option<usize> /* its [[rule]] in the text last read or written, None = new; left out of PartialEq */, pub built_in: Option<String> /* stock id, see below */, pub name: String, pub note: String, pub matches: Match, pub lines: Vec<Line> }
impl Rule { pub fn shown(&self) -> String }      // name, else the path or the kind's label, else "New rule"
pub struct Advanced { pub summary_first: bool, pub complete_at: u32, pub compress_min_side: u32, pub include_bsa: bool, pub threads: usize }
pub struct Settings { pub preset: Preset, pub instance: PathBuf, pub profile: String, pub output: PathBuf,
    pub pbr: bool, pub complex: bool, pub resize: bool, pub sizes: BTreeMap<Type, Sizes>,
    pub mips: bool, pub mip_mode: MipMode, pub bake: bool, pub fill: bool, pub compress: bool,
    pub rules: Vec<Rule>, pub advanced: Advanced }
impl Default for Settings;
impl Settings {
    pub fn apply(&mut self, p: Preset);            // Custom changes only `preset`
    pub fn edited(&mut self, before: &Settings);   // preset becomes Custom when resize, sizes or any mip/compress field differs
    pub fn restore_defaults(&mut self);            // all but instance, profile, output, rules and advanced
    pub fn restore_built_in(&mut self);            // built-in rules back to stock, the user's own kept
    pub fn sort_rules(&mut self);                  // stable, by Match::group
    pub fn bakes_shown(&self) -> bool;             // pbr || complex
}
pub fn built_in_rules() -> Vec<Rule>;
```

| Type | id | label | Type | id | label |
|---|---|---|---|---|---|
| Colour | `colour` | Colour | PbrColour | `pbr-colour` | PBR colour |
| Normal | `normal` | Normal maps | PbrNormal | `pbr-normal` | PBR normal |
| Shine | `shine` | Shine and glow | Rmaos | `rmaos` | RMAOS |
| Parallax | `parallax` | Parallax | Feature1 | `feature-1` | Feature 1 |
| Cubemap | `cubemap` | Cubemaps | Feature2 | `feature-2` | Feature 2 |
| Complex | `complex` | Complex material | | | |

Kind ids and labels: `mountains` Mountains, `skin` Skin, `dragons` Dragons, `armour` Armour and clothes, `weapons` Weapons, `buildings` Buildings and dungeons, `clutter` Clutter and furniture, `hair` Hair, `landscape` Landscape, `grass` Grass, `untouched` Menus, sky, LOD, gradients.

Sizes per preset and the preset table: spec, "Settings". Min 256, Cubemap 128. Advanced defaults: false, 4, 64, true, 0 (0 = all cores but one). `Settings::default()` is `MakeMipmaps` with Balanced sizes, pbr, complex, bake and fill on, empty paths, the built-in rules. `apply` of the two mipmap presets sets mips on, Add, bake and fill on, resize off, and leaves `sizes`; the resize presets set resize on, all sizes, mips and compress off.

Built-in rules, in list order, with `built_in` ids `face-tints`, `mountains`, `skin`, `dragons`, `untouched`:
| Name | Match | Lines |
|---|---|---|
| Face tints, note "Soft colour only, 1024 is plenty." | `TexturePath("textures/actors/character/facegendata/**")` | all types 1024 / 256 |
| (empty) | Mountains | all types 4096 / 4096 |
| (empty) | Skin | Colour, Normal, PbrColour, PbrNormal 4096 / 4096; Shine, Rmaos, Feature1, Feature2 HalfOfColour / 1024 |
| (empty) | Dragons | all types 4096 / 4096 |
| (empty) | Untouched | all types NoLimit, mips Leave, compress off |

Only `built_in` tells a stock rule from the user's own, never what it matches. A stock rule keeps its id when edited, whatever it then matches. `restore_built_in` removes every rule with an id and adds the stock set below the user's rules of the same group.

- [ ] **Step 1: Write failing tests** in `tests/settings.rs`:
  - `presets_match_the_table`: for each preset, `(mips, compress, resize)` is (t,f,f), (t,t,f), (f,f,t) three times; Balanced has Colour 2048/256, Cubemap 512/128, Rmaos HalfOfColour/256; Quality Rmaos Side(2048); Performance Parallax 512.
  - `a_mipmap_preset_keeps_sizes`: change Colour to 512, apply MakeMipmaps, Colour is still 512.
  - `only_mips_compress_and_resize_make_it_custom`: toggling pbr, output or a rule keeps the preset; changing fill, one min, or mip_mode gives Custom.
  - `restore_defaults_keeps_folders_rules_and_technical_settings`: all five `advanced` fields off their default.
  - `restore_built_in_keeps_own_rules`: a changed Skin, a removed Dragons and an own `TexturePath("**/clutter/**")` give stock Skin and Dragons, with the own rule before Face tints; an own rule for kind Skin survives; a stock Skin changed to match Hair is replaced, not kept twice.
  - `groups_sort_single_paths_kinds_and_stay_stable`.
  - `shown_falls_back`: name, then `**/clutter/**`, then "Skin", then "New rule" for an empty path.
  - `ids_are_unique` over `Type::ALL` and `Kind::ALL`.
- [ ] **Step 2:** `cargo test --offline --test settings` fails to compile.
- [ ] **Step 3: Implement** `src/settings.rs`.
- [ ] **Step 4:** the same command: 8 passed. Then the gates.
- [ ] **Step 5: Commit** "Settings, presets and built-in rules".

### Task 2: `mippr.toml`

**Files:** Create `src/config.rs`, `tests/config.rs`. Modify `src/lib.rs`.

**Interfaces.** Consumes Task 1. Produces:
```rust
pub enum ConfigError { Io(std::io::Error), Line { line: usize, message: String }, ChangedOutside }   // thiserror, Display for users
pub struct Config { pub settings: Settings, /* private: path, text as last read or written (None = no file) */ }
impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError>;     // no file: defaults
    pub fn save(&mut self) -> Result<(), ConfigError>;           // ChangedOutside when the file is not what was last read or written
    pub fn save_anyway(&mut self) -> Result<(), ConfigError>;
    pub fn reload(&mut self) -> Result<(), ConfigError>;
}
```
Shape of the file (this is the default, with these comments written the first time):
```toml
# MippRs settings. The window writes this file and keeps your comments.
preset = "make-mipmaps" # make-mipmaps, make-mipmaps-compress, quality, balanced, performance, custom

[mods]
instance = ""
profile = ""
output = ""

[include]
pbr = true
complex_material = true

[resize]
enabled = false
# max: a size, "none", "half", "quarter", "colour" or "half-colour"
[resize.sizes]
colour = { max = 2048, min = 256 }

[mipmaps]
enabled = true
mode = "add" # add or rebuild
bake = true
fill = true

[compress]
enabled = false

[advanced]
summary_first = false # show what would change before writing
complete_at = 4 # a chain that ends at this size or smaller needs no more mips
compress_min_side = 64
include_bsa = true
threads = 0 # 0 uses all cores but one

[[rule]]
built_in = "face-tints"
name = "Face tints"
note = "Soft colour only, 1024 is plenty."
texture_path = "textures/actors/character/facegendata/**"
line = [{ type = "all", max = 1024, min = 256 }]
```
A rule has exactly one of `texture`, `texture_path`, `mesh_path`, `kind`, and may have `built_in` (one of the five ids, each at most once). Line keys: `type`, `max`, `min`, `mips` (`leave`, `add`, `rebuild`), and `bake`, `fill`, `compress` which only take `false`. Keys left out mean Default. A file without `[[rule]]` has no rules. Other keys left out take the default value.

Errors, each with the line: TOML syntax, unknown key, wrong type, unknown id, a size that is not a power of two from 64 to 16384, `colour` or `half-colour` as the main size of Colour or PbrColour, a rule with none or several matches, the same type twice in one rule. After loading, a preset whose switches do not agree with the file becomes Custom; rules are sorted into their groups.

Saving edits the existing `toml_edit` document value by value, so comments and order survive. Each rule edits the table its `source` names, key by key, and lines are told apart by their type, which occurs once per rule; only a rule without a source gets a new table. Comments of a removed rule go with it. `toml_edit` writes tables by their stored position, so after a move every `[[rule]]` gets a new one with `Table::set_position`. After a save each `source` is its new index. Writing uses `texcore::dds::write_atomic`.

- [ ] **Step 1: Write failing tests** in `tests/config.rs`:
  - `no_file_gives_defaults_and_first_save_round_trips`: load, save, load equals `Settings::default()`.
  - `every_value_round_trips`: a `Settings` with every field off its default and a rule of each match with every line field set.
  - `comments_and_order_survive_a_save`: own comment above `[resize]` and behind `colour = ...`, a rule with a comment; change only `mips`; the text differs in one line.
  - `comments_in_rules_survive`: three rules with a comment above each and behind a `max`; change one `min`, move one rule, add one: all comments are still at their rules. The same with two rules equal in every field but with different comments: edit and move one, remove the other.
  - `a_moved_rule_keeps_its_place_after_a_restart`: two path rules that both fit one texture, with different max; move the second up, save, load: the order and the winning line are the moved ones.
  - `errors_name_the_line`: table of text, line number and a word of the message for each error listed above.
  - `a_broken_file_is_never_overwritten`: load fails, the bytes on disk are unchanged.
  - `an_outside_edit_is_noticed`: load, change the file, `save` gives `ChangedOutside` and leaves the file; `reload` takes the outside value; `save_anyway` writes ours. The file deleted outside counts as changed.
  - `missing_keys_take_defaults_and_no_rule_means_none`.
  - `a_preset_that_disagrees_becomes_custom`: `preset = "make-mipmaps"` with `[resize] enabled = true`.
- [ ] **Step 2:** `cargo test --offline --test config` fails to compile.
- [ ] **Step 3: Implement** `src/config.rs`. Line numbers come from `toml_edit` spans on an immutable parse of the same text.
- [ ] **Step 4:** the same command: 10 passed. Then the gates.
- [ ] **Step 5: Commit** "Read and write mippr.toml".

### Task 3: Which rule fits

**Files:** Create `src/rules.rs`, `tests/rules.rs`. Modify `src/lib.rs`.

**Interfaces.** Consumes Task 1. Produces:
```rust
pub enum AlphaUse { Data, Blend, Cutout(u8) }
pub struct Fact {                      // implements Default with named and mips_possible = true, one level of 4x4
    pub path: String,                  // lower case, '/', starts with "textures/"
    pub primary: Option<Type>,         // type of the lowest texture slot it is used in; None = used, but unclear
    pub types: BTreeSet<Type>,         // every type it is used as, primary included
    pub named: bool, pub pbr: bool, pub kinds: BTreeSet<Kind>, pub meshes: Vec<String>,
    pub alpha: AlphaUse,
    pub levels: Vec<(u32, u32)>,       // stored sizes, largest first, never empty
    pub block: bool, pub cube: bool, pub complex_grass: bool,
    pub compressible: bool,            // RGBA8, BGRA8, BGRX8, RGB8, RG8, R8
    pub gradient: bool,                // a colour ramp: never compressed
    pub mips_possible: bool,           // false for formats and premultiplied files engine::mip_edit refuses
    pub colours: Vec<String>,          // colour textures of the sets it is in
    pub has_normal: bool,
}
pub fn clean_path(text: &str, root: &str) -> String;     // root "textures" or "meshes"
pub struct Matcher<'a> { /* private */ }
impl<'a> Matcher<'a> {
    pub fn new(rules: &'a [Rule]) -> Result<Matcher<'a>, BadRule>;
    pub fn line(&self, fact: &Fact, ty: Type) -> Option<(usize, &'a Line)>;   // index of the rule
}
pub struct BadRule { pub index: usize, pub message: String }
pub fn check_path(text: &str, root: &str) -> Result<(), String>;   // for the Rules window
```
`clean_path`: `\` to `/`, ASCII lower case, trimmed; everything before the last `textures/` (or `meshes/`) component is dropped; when there is none and the text is not `**` and does not start with `**/`, `root/` is put in front. Globs: `globset` with `literal_separator(true)`. An empty text matches nothing and is not an error. Order: groups single, paths, kinds; list order within a group; a rule without a line for the type is passed over; the exact type beats "all types" within a rule.

- [ ] **Step 1: Write failing tests** in `tests/rules.rs`:
  - `clean_path_takes_what_people_paste`: `D:\MO2\mods\Some Mod\Textures\Clutter\Pot.dds` and `Clutter\Pot.dds` and `textures/clutter/pot.dds` all give `textures/clutter/pot.dds`; `**\Clutter\**` gives `**/clutter/**`; `meshes\Armor\**` with root `meshes` gives `meshes/armor/**`; `*.dds` gives `textures/*.dds` and `**.dds` gives `textures/**.dds`; a path with two `textures` folders is cut at the last one. Each is also matched against a fact through `Matcher`.
  - `single_beats_path_beats_kind_whatever_the_list_order`.
  - `paths_of_both_sorts_go_by_list_order`.
  - `a_star_stays_in_its_folder`: `textures/clutter/*` fits `textures/clutter/a.dds`, not `textures/clutter/b/a.dds`; `**` fits both.
  - `a_rule_without_the_type_is_passed_over`: a first rule with only Normal, a second with all types; Colour takes the second.
  - `exact_type_beats_all_types_in_one_rule`, with the "all types" line written first.
  - `mesh_path_fits_any_of_the_meshes`.
  - `empty_matches_nothing_and_a_broken_glob_is_named`: `"["` at index 1 gives `BadRule { index: 1, .. }`.
- [ ] **Step 2:** `cargo test --offline --test rules` fails to compile.
- [ ] **Step 3: Implement.** Compile every glob once in `new`. `line` runs once per texture and type, up to 110,000 times a run: no allocation in it.
- [ ] **Step 4:** the same command: 8 passed. Then the gates.
- [ ] **Step 5: Commit** "Find the rule for a texture".

### Task 4: The plan for each texture

**Files:** Modify `src/rules.rs`, `tests/rules.rs`.

**Interfaces.** Consumes Tasks 1 and 3. Produces:
```rust
pub struct Mips { pub rebuild: bool, pub bake: bool, pub fill: bool }
pub enum Skip { NotNamed, PbrOff, ComplexOff, Unclear, SeveralTypes, Cube, ComplexGrass, Format, NoStoredMip, Gradient, CompressTooSmall, CompressSides }
impl Skip { pub fn text(self) -> &'static str }
pub struct Edit { pub mips: Option<Mips>, pub to: Option<(u32, u32)>, pub compress: bool, pub skips: Vec<Skip> }
impl Edit { pub fn changes(&self) -> bool }
pub fn plan(settings: &Settings, facts: &[Fact]) -> Result<Vec<Edit>, BadRule>;   // same order as facts
```
Rules, per fact:
1. `NotNamed`, `PbrOff` (`fact.pbr && !settings.pbr`), `ComplexOff` (any of its types is Complex and the switch off) end it at once. Below, "the type" is `primary`, or Colour when that is `None`.
2. Mips: wanted = the line's choice, else the main mode, and nothing when mips are off in the main window. Add applies when the last stored long side is above `complete_at`; Rebuild when the top is larger than 1x1. Blocked, with the reason, and only when it would have applied: `Unclear` (no type), `SeveralTypes` (more than one), `Cube`, `ComplexGrass`, `Format` (`!mips_possible`). `bake` needs main bake, no `bake_off`, `Type::bakes()`, `has_normal`. `fill` needs main fill, no `fill_off`, a colour type and alpha Blend or Cutout.
3. Size, only with resize on. With several types, each type's own line and main values give a result and the largest wins. Start at the top size and halve (floor, never below 1) while the limit asks for it, the new short side is at least `min`, and for a block format both new sides are multiples of 4. Limits: `Side(n)` while the long side is above n; `HalfOwn` once; `QuarterOwn` twice; `SameAsColour` and `HalfOfColour` while the long side is above the resulting long side of the set's largest colour texture, or half of it. Colour textures are decided first, and their results are found through one map built per call, never by searching the facts. No known colour: the size stays. A relative limit on a colour type counts as Default, and as no limit if that is relative too. A texture that is used as a colour anywhere is decided in the first pass from its absolute limits alone; relative limits of its other types are left out, so no texture ever waits for another that waits for it.
4. A target that is not among the stored sizes needs mips that can be made here (wanted Add or Rebuild and not blocked). Otherwise `NoStoredMip` and no resize.
5. Compress needs the main switch, no `compress_off`, `compressible`, and a clear type. A gradient: `Gradient`. Resulting long side at or below `compress_min_side`: `CompressTooSmall`. A side not a multiple of 4: `CompressSides`.

`Skip::text`: "no mesh, plugin or settings file names it", "True PBR textures are switched off", "complex material is switched off", "its use is unclear, so its mips were left alone", "it is used in several ways, so its mips were left alone", "new mips for cubemaps are not possible yet", "new mips for complex grass are not possible yet", "new mips are not possible for its format", "it holds no small enough mip, and making mips is off for it", "a colour gradient, compression would show as bands", "too small to compress", "its sides are not multiples of 4, so it cannot be compressed".

- [ ] **Step 1: Write failing tests**. Helper `fn size(top, block, max, min) -> Option<(u32,u32)>` with a full chain and mips off.
  - `sizes_follow_max_and_min`: 4096x4096 Side(2048)/256 → 2048x2048; 4096x256 Side(1024)/256 → None; 4096x1024 Side(1024)/256 → 1024x256; 4096x512 Side(1024)/256 → 2048x256; 8192² HalfOwn → 4096²; 2048² QuarterOwn → 512²; 512² QuarterOwn/256 → 256²; 4096² HalfOwn/4096 → None; 1024² Side(2048) → None; 24x24 block HalfOwn/1 → 12x12, 12x12 block → None, 12x12 not block → 6x6.
  - `relative_sizes_follow_the_resized_colour`: colour 4096² to 2048²; its RMAOS 4096² with HalfOfColour → 1024²; RMAOS 512² with SameAsColour → None; two colours ending at 1024 and 2048 use 2048; colour listed after the RMAOS gives the same; an unknown colour → None; two textures that are each Colour and Rmaos and name each other give the same sizes in both input orders.
  - `a_rule_line_overrides_only_what_it_sets`: a line with only `max` keeps the main min and mips.
  - `mountains_stay_at_4096_when_everything_halves`: main Colour HalfOwn, kind Mountains, 4096² → None, 8192² → 4096².
  - `switched_off_parts_ignore_rules`: resize, mips or compress off in the main window and a rule asking for each: no change.
  - `missing_mips`: last level 4x4 or 8x2 with complete_at 4 → for 4x4 none, for 8x2 mips; one level of 256² → mips; Rebuild of a full chain → rebuild true; Rebuild of 1x1 → none.
  - `blocked_mips_say_why_only_when_they_were_needed`: each of Unclear, SeveralTypes, Cube, ComplexGrass, Format with one level, and no reason with a full chain.
  - `resize_without_a_stored_mip`: one level 4096², Side(2048): mips off → `NoStoredMip`; mips Add → `to` 2048² and mips set; cube or `mips_possible` false with Add → both reasons, no change; the same with a stored 2048² → resized.
  - `bake_and_fill_only_where_they_mean_something`: table over Rmaos, Complex, Normal, Colour with Blend, Cutout, Data and with or without a normal.
  - `compression_limits`: 128² yes, 64² too small, 130x128 sides, unclear no, a gradient no with its reason, a sky texture of the same size yes once the built-in rule is gone and no with it, not compressible no, too small after a resize counts.
  - `whole_sets_are_ignored`: pbr fact with PBR off, a texture used as Shine and Complex with complex off, unnamed: no change and exactly one reason.
  - `several_types_take_the_larger_size`: primary Colour, also Parallax with a smaller max; the rule line is that of the primary for everything but size.
  - `the_primary_type_is_the_slots_not_the_enums`: primary PbrColour with types PbrColour and Parallax uses the PbrColour line.
- [ ] **Step 2:** `cargo test --offline --test rules` fails to compile.
- [ ] **Step 3: Implement** `plan`.
- [ ] **Step 4:** the same command: 21 passed. Then the gates. Then break, one at a time, and restore: the `min` check, the block check, deciding colours first, `complete_at`. Each must fail a test.
- [ ] **Step 5: Commit** "Decide what happens to each texture".

### Task 5: The main window

**Files:** Create `src/window/mod.rs`, `src/window/look.rs`, `src/window/main_ui.rs`, `tests/window.rs`. Modify `src/lib.rs`.

**Interfaces.** Consumes Tasks 1 to 3. Produces:
```rust
pub enum Status { Idle, Running { phase: String, done: usize, total: usize }, Done(String), Failed(String) }
pub trait Runner { fn start(&mut self, s: &Settings) -> Result<(), String>; fn cancel(&mut self); fn status(&self) -> Status; }
#[derive(Clone, Copy)] pub struct Available { pub compress: bool, pub fill: bool, pub bake: bool }
pub struct App { pub config: Config, pub profiles: Vec<String>, pub message: Option<String>, pub rules_open: bool, pub selected: usize, /* private rest */ }
impl App {
    pub fn new(config: Config, available: Available, runner: Box<dyn Runner>) -> App;
    pub fn main_ui(&mut self, ui: &mut egui::Ui);
    pub fn save(&mut self);      // used by Start and on close; ChangedOutside opens the question below
}
/// What the exe shows. Opens the config itself, so the two states without one can never save.
pub enum Screen { InsideMo2, Broken { path: PathBuf, error: String, /* private: what Ready needs */ }, Ready(Box<App>) }
impl Screen {
    pub fn open(path: &Path, inside_mo2: bool, available: Available, runner: Box<dyn Runner>) -> Screen;  // inside_mo2 is looked at before the file
    pub fn ui(&mut self, ui: &mut egui::Ui);          // main window content of each state
    pub fn close_requested(&mut self) -> bool;        // InsideMo2 and Broken: always true, nothing written
}
pub fn look::apply(ctx: &egui::Context);   // fonts and colours; also called by the tests' harness through with_context_setup
```
Layout, order and greying: the mockup. Colours: `look.rs` carries over the values of `crates/gui/src/look.rs` in Tessalith (`pin_036_style`, both widget sets, text colours), with a comment naming that file and commit. Fonts: `C:\Windows\Fonts\segoeui.ttf` first when it can be read, then egui's bundled fonts; characters they lack come from eframe's `system_fonts`. Selection and the Start button use egui's own dark selection colour.

| Control | Text |
|---|---|
| Groups | Mods and output, Resize, Textures, Mips, Compression, Rules |
| Preset list | Make mipmaps; Make mipmaps and compress textures; Resize: Quality; Resize: Balanced; Resize: Performance; Custom |
| Switches | Resize textures; Include True PBR textures; Include complex material textures; Make mipmaps; Bake normals into roughness; Fill colour behind transparency; Compress uncompressed textures |
| Choices | Add missing; Rebuild all |
| Size lists | No limit, 8192, 4096, 2048, 1024, 512, 256, Half its own size, Quarter of own size, Same as colour, Half of colour. Colour and PBR colour lack the last two. Min: 4096 to 128 |
| Buttons | Browse (twice); Edit rules (N); Restore defaults; mippr.toml; Start, Cancel while running |
| Line under Start | Ready. Your original files are never changed. |

Names for screen readers: "Colour max", "Colour min" and so on; "Mod Organizer folder", "Profile", "Output mod". A size in the file that is not in a list is shown as its number. Every switch and row has a one-sentence tooltip.

Behaviour: editing goes through `Settings::edited`. PBR rows and the complex row are hidden while their switch is off, Bake while both are off. A switched-off part is drawn at 45 % strength and stays editable. What `Available` lacks is not shown, and without compress the second preset is missing. While running, everything but Cancel is disabled. Start first checks: an MO2 folder, a profile and an output are set, `Matcher::new` accepts the rules; otherwise the line under Start says what is missing ("Choose your Mod Organizer folder first.", "Choose a profile first.", "Choose an output folder first.", "The rule “X” has a path that cannot be read: …"). Then it saves and calls the runner.
`ChangedOutside` asks: "mippr.toml was changed outside the app." with **Load the file** and **Keep what the window shows**. Start, closing and the mippr.toml button wait for the answer and then go on; after **Load the file**, Start does not go on, so the user sees the loaded settings first. A file that cannot be written says so; closing then offers **Close without saving** and **Go back**. `App` exposes `pub fn close_requested(&mut self) -> bool` (true = may close now) for the exe and the tests. When the window gets a close request and the answer is false, the exe sends `ViewportCommand::CancelClose` in the same frame; once the question is answered with a way to close, it sends `ViewportCommand::Close`.

This code runs every frame: no file access and no glob compiled while drawing. Path checks are kept per rule text and redone only when the text changes.

- [ ] **Step 1: Write failing kittest tests** in `tests/window.rs` with a fake runner that records calls, a temp `mippr.toml`, all of `Available` on, size 760x720:
  - `opens_with_make_mipmaps`: preset shown, Make mipmaps on, Resize off.
  - `choosing_a_preset_sets_the_switches` and `an_edit_turns_the_preset_to_custom`, by clicking.
  - `switches_hide_their_rows`: PBR off hides "RMAOS max"; both off hides the bake switch; the values come back.
  - `a_greyed_size_can_still_be_changed`: resize off, change "Colour max", the setting changed.
  - `start_says_what_is_missing`: each message in turn, the runner not called; with all set it is called once with the shown settings, and the file is saved.
  - `running_disables_all_but_cancel`.
  - `an_outside_edit_is_asked_about`: both answers, from Start, from the mippr.toml button (the opener is a function passed in, called only after the answer) and from closing.
  - `closing_waits_for_a_failed_save`: a read-only file; both answers.
  - `works_from_the_keyboard`: Tab, arrows, Space and Enter alone choose a preset, change a greyed size, press Start and then Cancel.
  - `missing_parts_are_not_shown`: `Available` all false.
  - `every_control_has_a_name`: no focusable node without one.
  - `fits_or_scrolls`: at 760x500 Start can be reached by scrolling.
- [ ] **Step 2:** `cargo test --offline --test window` fails to compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** the same command: 13 passed. Then the gates.
- [ ] **Step 5: Commit** "The main window".

### Task 6: The Rules window

**Files:** Create `src/window/rules_ui.rs`. Modify `src/window/mod.rs`, `tests/window.rs`.

**Interfaces.** Consumes Tasks 1, 3, 5. Produces `impl App { pub fn rules_ui(&mut self, ui: &mut egui::Ui); }`.

Text: headline "Exceptions for sizes, mips and compression. Single textures win over paths, paths over kinds. Within a group the first fit wins. Default follows the main window." Groups "Single textures", "Mesh and texture paths", "Kinds of things"; an empty group shows nothing, no heading either. Match list: Kind of thing, Texture path, Mesh path, Single texture. Fields "Display name", "Note". Columns: Type; Resize (Max, Min); Mips (Build, Bake, Fill); Compression (Use). Build: Default, Leave, Add missing, Rebuild. Bake, Fill, Use: Default, Off. Buttons: + New rule, + Add type, Move up, Move down, Remove rule, Restore built-in rules.

Behaviour: a new rule is an empty `TexturePath` with one all-types line, on top of its group, selected. Changing what it matches by moves it to the new group and it stays selected; to a kind it starts as Mountains, otherwise as empty text. Moves stay inside the group. The last line of a rule cannot be removed. A type already used in the rule is not offered again. Headings of switched-off parts read "Resize (off)", "Mips (off)", "Compression (off)" at 45 % strength, still editable; Bake and Fill also when only their main switch is off. A part that `Available` lacks has no column, no heading and no mention in the headline, which then names only sizes and mips. Bake is also absent while `bakes_shown()` is false, and greyed on lines whose type does not bake. An empty or broken path shows the rule in the list with the amber warning colour and the reason as tooltip. The note is the tooltip otherwise.

- [ ] **Step 1: Write failing tests**:
  - `groups_show_only_when_used`: stock rules show two headings; adding a single texture shows three; removing it, two.
  - `a_new_rule_tops_its_group_and_is_selected`.
  - `changing_the_match_moves_the_rule`.
  - `moving_stops_at_the_group_edge`.
  - `name_and_note_are_shown`: list shows the name, after clearing it the path.
  - `default_and_off_only`: options of Use, Fill and Bake.
  - `off_parts_are_marked_and_editable`: with Make mipmaps, "Resize (off)" is shown, and a Max can be changed.
  - `bake_disappears_with_both_switches_off`.
  - `types_are_offered_once_and_one_line_stays`.
  - `a_broken_path_is_marked`: `[` gets the reason as its tooltip text.
  - `restore_built_in_keeps_own_rules`, by clicking.
  - `missing_parts_have_no_columns`: `Available` all false.
  - `rules_work_from_the_keyboard`: add, name, move and remove a rule; every control has a name.
- [ ] **Step 2:** `cargo test --offline --test window` fails to compile.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** the same command: 26 passed. Then the gates.
- [ ] **Step 5: Commit** "The Rules window".

### Task 7: The program

**Files:** Create `src/main.rs`, `src/mods.rs`. Modify `src/lib.rs`, `src/window/mod.rs`, `tests/window.rs`, `README.md`.

**Interfaces.** Produces `pub fn mods::profiles(instance: &Path) -> Result<Vec<String>, String>` (names of the folders with a `modlist.txt`, sorted without regard to case; the profiles folder is read from `ModOrganizer.ini` with `modscan::qtini::Ini`, `base_directory` and `profiles_directory` as `modscan::mo2::Instance::load` does; `load` itself fails when the selected profile is gone, so it is not used for this) and `pub fn mods::default_output(instance: &Path) -> Result<PathBuf, String>` (`MippRs_Output` in the instance's mods folder, found the same way).

Behaviour: the config is `mippr.toml` beside the exe. Title "MippRs", 760x720, not maximisable, resizable in height only, `windows_subsystem = "windows"`. Rules open as a second native window (`show_viewport_immediate`). Browse uses `rfd`; choosing an MO2 folder fills the profiles, picks MO2's selected profile when it still exists, and sets the output when it is empty. The "mippr.toml" button saves and opens the file with the program Windows uses for it. Closing saves. If `modscan::mo2::detect_launch()` finds MO2 or `usvfs_x64.dll` is loaded in the process (`GetModuleHandleW`, in `main.rs`; MO2 puts that file into every 64-bit program started below it, so this covers a launcher in between; check it once by hand when the owner tries the window), the window shows only "Please start MippRs on its own, not from inside Mod Organizer 2." A config that cannot be read shows its error with the line, a **Try again** button and no settings, and is never saved over. A saved MO2 folder or profile that is gone keeps its text, and the line under Start says "This Mod Organizer folder was not found." or "This profile was not found." Start checks both again.
`Available` is all false in the exe until Tessalith delivers the parts. The stage 1 runner's `start` returns "This version cannot change textures yet."

- [ ] **Step 1: Write failing tests**: `profiles_come_from_the_instance` (temp instance with a `profiles_directory` of its own, a folder without `modlist.txt` left out), `default_output_is_in_the_mods_folder`, `a_lost_instance_or_profile_is_said` (also with MO2's own selected profile deleted: the others are still offered), `inside_mo2_only_the_message_is_shown` (closing leaves an absent file absent and an existing one byte for byte), `a_broken_config_offers_try_again_and_is_kept` (all through `Screen::open`: try again while still broken, after the file is corrected, and closing before that writes nothing).
- [ ] **Step 2:** `cargo test --offline --test window` fails to compile.
- [ ] **Step 3: Implement**, and add to the README how to start the program and that it cannot change textures yet.
- [ ] **Step 4:** tests (31 passed) and gates. Then `cargo build --offline --release`, copy the exe to an empty scratch folder, start it there, take a picture of both windows in the dark and light theme, close it, and check that `mippr.toml` appeared with its comments. Compare the pictures with the mockup.
- [ ] **Step 5: Commit** "The MippRs program".

## After the last task
One review of the whole branch by another company's model (Neon), at most two rounds. Then the owner tries the window. Stage 2 (the scan and the first real run) gets its own plan once SDC Main reports items 4 and 5 of "Needed from Tessalith".
