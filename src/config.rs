use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use toml_edit::{
    Array, ArrayOfTables, Document, DocumentMut, InlineTable, Item, Key, Table, TableLike, Value,
};

use crate::settings::*;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("Could not read or write mippr.toml. {0}")]
    Io(#[from] io::Error),
    #[error("Line {line} in mippr.toml: {message}")]
    Line { line: usize, message: String },
    #[error("mippr.toml was changed outside the app.")]
    ChangedOutside,
    #[error("Some settings would change when mippr.toml is opened again. Nothing was saved.")]
    WouldChange,
}

#[derive(Debug)]
pub struct Config {
    pub settings: Settings,
    path: PathBuf,
    text: Option<String>,
}

fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text = read(path)?;
        let settings = match &text {
            Some(text) => parse(text)?,
            None => Settings::default(),
        };
        Ok(Config {
            settings,
            path: path.to_owned(),
            text,
        })
    }

    pub fn save(&mut self) -> Result<(), ConfigError> {
        if read(&self.path)? != self.text {
            return Err(ConfigError::ChangedOutside);
        }
        self.save_anyway()
    }

    pub fn save_anyway(&mut self) -> Result<(), ConfigError> {
        let mut doc = match &self.text {
            Some(text) => document(text)?.into_mut(),
            None => DocumentMut::new(),
        };
        write_settings(&mut doc, &self.settings, self.text.is_none());
        write_rules(&mut doc, &self.settings.rules);
        let mut text = doc.to_string();
        if let Some(original) = &self.text {
            if !original.ends_with('\n') && text.ends_with('\n') {
                text.pop();
            }
            if original.contains("\r\n") {
                // A note over several lines still holds its own \r\n.
                text = text.replace("\r\n", "\n").replace('\n', "\r\n");
            }
        }
        if parse(&text)? != self.settings {
            return Err(ConfigError::WouldChange);
        }
        texcore::dds::write_atomic(&self.path, text.as_bytes())?;
        self.text = Some(text);
        for (index, rule) in self.settings.rules.iter_mut().enumerate() {
            rule.source = Some(index);
        }
        Ok(())
    }

    pub fn reload(&mut self) -> Result<(), ConfigError> {
        *self = Self::load(&self.path)?;
        Ok(())
    }
}

const PRESETS: &[(Preset, &str)] = &[
    (Preset::MakeMipmaps, "make-mipmaps"),
    (Preset::MipmapsCompress, "make-mipmaps-compress"),
    (Preset::Quality, "quality"),
    (Preset::Balanced, "balanced"),
    (Preset::Performance, "performance"),
    (Preset::Custom, "custom"),
];
const MODES: &[(MipMode, &str)] = &[(MipMode::Add, "add"), (MipMode::Rebuild, "rebuild")];
const QUALITIES: &[(Quality, &str)] = &[
    (Quality::Fast, "fast"),
    (Quality::Default, "default"),
    (Quality::Max, "max"),
];
const MAXES: &[(Max, &str)] = &[
    (Max::NoLimit, "none"),
    (Max::HalfOwn, "half"),
    (Max::QuarterOwn, "quarter"),
    (Max::SameAsColour, "colour"),
    (Max::HalfOfColour, "half-colour"),
    (Max::QuarterOfColour, "quarter-colour"),
];

fn error(text: &str, span: Option<Range<usize>>, message: impl Into<String>) -> ConfigError {
    let start = span.map_or(0, |s| s.start);
    let line = 1 + text.as_bytes()[..start]
        .iter()
        .filter(|&&b| b == b'\n')
        .count();
    ConfigError::Line {
        line,
        message: message.into(),
    }
}

fn document(text: &str) -> Result<Document<&str>, ConfigError> {
    Document::parse(text)
        .map_err(|e| error(text, e.span(), format!("Invalid TOML. {}", e.message())))
}

struct Field<'a> {
    text: &'a str,
    key: &'a str,
    item: &'a Item,
    key_span: Option<Range<usize>>,
}

fn fields<'a>(text: &'a str, table: &'a dyn TableLike) -> impl Iterator<Item = Field<'a>> {
    table.iter().map(move |(key, item)| Field {
        text,
        key,
        item,
        key_span: table.key(key).and_then(|k| k.span()),
    })
}

impl<'a> Field<'a> {
    fn unknown(&self) -> ConfigError {
        error(
            self.text,
            self.key_span.clone(),
            format!("Unknown setting '{}'.", self.key),
        )
    }

    fn invalid(&self, reason: &str) -> ConfigError {
        error(
            self.text,
            self.item.span(),
            format!("'{}' {reason}", self.key),
        )
    }

    fn table(&self) -> Result<&'a dyn TableLike, ConfigError> {
        self.item
            .as_table_like()
            .ok_or_else(|| self.invalid("must be a table."))
    }

    fn rows(&self) -> Result<impl Iterator<Item = &'a Item>, ConfigError> {
        let item = self.item;
        if !item.is_array() && !item.is_array_of_tables() {
            return Err(self.invalid("must be a list of tables."));
        }
        Ok(rows(item))
    }

    fn string(&self) -> Result<&'a str, ConfigError> {
        self.item
            .as_str()
            .ok_or_else(|| self.invalid("must be text."))
    }

    fn boolean(&self) -> Result<bool, ConfigError> {
        self.item
            .as_bool()
            .ok_or_else(|| self.invalid("must be true or false."))
    }

    fn off(&self) -> Result<bool, ConfigError> {
        if self.boolean()? {
            return Err(self.invalid("can only be false. Leave it out for Default."));
        }
        Ok(true)
    }

    fn number<T: TryFrom<i64>>(&self) -> Result<T, ConfigError> {
        self.item
            .as_integer()
            .and_then(|n| T::try_from(n).ok())
            .ok_or_else(|| self.invalid("must be a whole number of zero or more."))
    }

    fn size(&self) -> Result<u32, ConfigError> {
        let n: u32 = self.number()?;
        if !(64..=16384).contains(&n) || !n.is_power_of_two() {
            return Err(self.invalid("must be a power of two from 64 to 16384."));
        }
        Ok(n)
    }

    fn choice<T: Copy>(&self, choices: &[(T, &str)]) -> Result<T, ConfigError> {
        let id = self.string()?;
        choices
            .iter()
            .find(|(_, name)| *name == id)
            .map(|&(v, _)| v)
            .ok_or_else(|| self.invalid(&format!("has an unknown value '{id}'.")))
    }

    fn max(&self) -> Result<Max, ConfigError> {
        if self.item.is_str() {
            self.choice(MAXES)
        } else {
            self.size().map(Max::Side)
        }
    }
}

fn rows(item: &Item) -> impl Iterator<Item = &Item> {
    (0..).map_while(|index| item.get(index))
}

fn parse(text: &str) -> Result<Settings, ConfigError> {
    let doc = document(text)?;
    let mut s = Settings::default();
    let mut quality = None;
    let mut built_ins = std::mem::take(&mut s.rules);
    for field in fields(text, doc.as_table()) {
        match field.key {
            "preset" => s.preset = field.choice(PRESETS)?,
            "rule" => {
                for (index, table) in field.rows()?.enumerate() {
                    s.rules.push(read_rule(text, table, index, &mut built_ins)?);
                }
            }
            "mods" | "include" | "resize" | "mipmaps" | "encoding" | "compress" | "advanced" => {
                for f in fields(text, field.table()?) {
                    match (field.key, f.key) {
                        ("mods", "instance") => s.instance = f.string()?.into(),
                        ("mods", "profile") => s.profile = f.string()?.into(),
                        ("mods", "output") => s.output = f.string()?.into(),
                        ("include", "pbr") => s.pbr = f.boolean()?,
                        ("include", "complex_material") => s.complex = f.boolean()?,
                        ("resize", "enabled") => s.resize = f.boolean()?,
                        ("resize", "sizes") => read_sizes(text, f.table()?, &mut s)?,
                        ("mipmaps", "enabled") => s.mips = f.boolean()?,
                        ("mipmaps", "mode") => s.mip_mode = f.choice(MODES)?,
                        ("mipmaps", "bake") => s.bake = f.boolean()?,
                        ("mipmaps", "fill") => s.fill = f.boolean()?,
                        ("encoding", "quality") => quality = Some(f.choice(QUALITIES)?),
                        ("compress", "enabled") => s.compress = f.boolean()?,
                        ("compress", "optimise") => s.optimise = f.boolean()?,
                        ("advanced", "summary_first") => s.advanced.summary_first = f.boolean()?,
                        ("advanced", "complete_at") => {
                            s.advanced.complete_at =
                                f.number().ok().filter(|&n| n > 0).ok_or_else(|| {
                                    f.invalid("must be a whole number of at least 1.")
                                })?;
                        }
                        ("advanced", "compress_min_side") => {
                            s.advanced.compress_min_side = f.size()?
                        }
                        ("advanced", "include_bsa") => s.advanced.include_bsa = f.boolean()?,
                        ("advanced", "threads") => s.advanced.threads = f.number()?,
                        _ => return Err(f.unknown()),
                    }
                }
            }
            _ => return Err(field.unknown()),
        }
    }
    if let Some(all) = built_ins.into_iter().find(|r| r.matches == Match::All) {
        s.rules.push(all);
    }
    s.quality = quality.or(s.preset.quality()).unwrap_or(Quality::Default);
    let mut expected = s.clone();
    expected.apply(s.preset);
    s.edited(&expected);
    s.sort_rules();
    Ok(s)
}

fn read_sizes(text: &str, table: &dyn TableLike, s: &mut Settings) -> Result<(), ConfigError> {
    for row in fields(text, table) {
        let ty = Type::ALL
            .into_iter()
            .find(|ty| ty.id() == row.key)
            .ok_or_else(|| row.unknown())?;
        let sizes = s.sizes.get_mut(&ty).unwrap();
        for f in fields(text, row.table()?) {
            match f.key {
                "max" => {
                    sizes.max = f.max()?;
                    if ty.is_colour() && sizes.max.follows_colour() {
                        return Err(f.invalid("cannot depend on colour for a colour texture."));
                    }
                }
                "min" => sizes.min = f.size()?,
                _ => return Err(f.unknown()),
            }
        }
    }
    Ok(())
}

fn read_rule(
    text: &str,
    item: &Item,
    index: usize,
    built_ins: &mut Vec<Rule>,
) -> Result<Rule, ConfigError> {
    let mut matches = None;
    let mut match_span = None;
    let mut built_in = None;
    let mut name = String::new();
    let mut note = String::new();
    let mut lines = vec![];
    let table = item
        .as_table_like()
        .ok_or_else(|| error(text, item.span(), "Each rule must be a table."))?;
    for f in fields(text, table) {
        match f.key {
            "name" => name = f.string()?.into(),
            "note" => note = f.string()?.into(),
            "built_in" => {
                let id = f.string()?;
                let position = built_ins
                    .iter()
                    .position(|r| r.built_in.as_deref() == Some(id))
                    .ok_or_else(|| {
                        f.invalid(&format!("has an unknown or repeated name '{id}'."))
                    })?;
                built_in = built_ins.swap_remove(position).built_in;
            }
            "line" => {
                for value in f.rows()? {
                    let row = value.as_table_like().ok_or_else(|| {
                        error(text, value.span(), "Each rule line must be a table.")
                    })?;
                    let line = read_line(text, row)?;
                    if lines.iter().any(|other: &Line| other.ty == line.ty) {
                        return Err(error(
                            text,
                            row.get("type")
                                .and_then(Item::span)
                                .or_else(|| value.span()),
                            "A type can appear only once in each rule.",
                        ));
                    }
                    lines.push(line);
                }
            }
            key => {
                let target =
                    match key {
                        "all" => {
                            if !f.boolean()? {
                                return Err(f.invalid("must be true."));
                            }
                            Match::All
                        }
                        "texture" => Match::Texture(f.string()?.into()),
                        "texture_path" => Match::TexturePath(f.string()?.into()),
                        "mesh_path" => Match::MeshPath(f.string()?.into()),
                        "kind" => {
                            let id = f.string()?;
                            Match::Kind(Kind::ALL.into_iter().find(|k| k.id() == id).ok_or_else(
                                || f.invalid(&format!("has an unknown kind '{id}'.")),
                            )?)
                        }
                        _ => return Err(f.unknown()),
                    };
                match_span = f.item.span();
                if matches.replace(target).is_some() {
                    return Err(f.invalid("adds a second match. Choose only one per rule."));
                }
            }
        }
    }
    let matches = matches.ok_or_else(|| {
        error(
            text,
            item.span(),
            "A rule needs one match. Choose texture, texture_path, mesh_path, kind or all.",
        )
    })?;
    if matches == Match::All && built_in.is_none() {
        let position = built_ins
            .iter()
            .position(|r| r.matches == Match::All)
            .ok_or_else(|| {
                error(
                    text,
                    match_span.clone(),
                    "Only one All textures rule is allowed.",
                )
            })?;
        built_in = built_ins.swap_remove(position).built_in;
    }
    if (matches == Match::All) != (built_in.as_deref() == Some("all")) {
        return Err(error(
            text,
            match_span,
            "The All textures rule must use all = true and no other rule can use it.",
        ));
    }
    if matches == Match::All && lines.is_empty() {
        lines.push(Line::default());
    }
    Ok(Rule {
        source: Some(index),
        built_in,
        name,
        note,
        matches,
        lines,
    })
}

fn read_line(text: &str, table: &dyn TableLike) -> Result<Line, ConfigError> {
    let mut line = Line::default();
    for f in fields(text, table) {
        match f.key {
            "type" => {
                let id = f.string()?;
                if id != "all" {
                    line.ty = Some(
                        Type::ALL
                            .into_iter()
                            .find(|ty| ty.id() == id)
                            .ok_or_else(|| f.invalid(&format!("has an unknown type '{id}'.")))?,
                    );
                }
            }
            "resize" => line.resize = Some(f.boolean()?),
            "max" => line.max = Some(f.max()?),
            "min" => line.min = Some(f.size()?),
            "mips" if f.item.as_str() == Some("leave") => line.mips = Some(false),
            "mips" if f.item.is_str() => {
                if table.contains_key("build") {
                    return Err(f.invalid("and 'build' both set how to make mipmaps."));
                }
                line.build = Some(f.choice(MODES)?);
            }
            "mips" => line.mips = Some(f.boolean()?),
            "build" => line.build = Some(f.choice(MODES)?),
            "bake" => line.bake_off = f.off()?,
            "fill" => line.fill_off = f.off()?,
            "compress" => line.compress = Some(f.boolean()?),
            "optimise" => line.optimise = Some(f.boolean()?),
            _ => return Err(f.unknown()),
        }
    }
    Ok(line)
}

fn id<T: PartialEq>(v: T, choices: &'static [(T, &str)]) -> &'static str {
    choices.iter().find(|(item, _)| *item == v).unwrap().1
}

fn max_value(max: Max) -> Value {
    match max {
        Max::Side(n) => Value::from(i64::from(n)),
        _ => Value::from(id(max, MAXES)),
    }
}

// Line breaks as escapes: a raw one would take on the line endings of the file.
fn one_line(text: &str) -> Value {
    let mut quoted = String::from("\"");
    for c in text.chars() {
        match c {
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '"' | '\\' => quoted.extend(['\\', c]),
            c if c.is_control() => quoted.push_str(&format!("\\u{:04X}", c as u32)),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted.parse().unwrap()
}

// Keep the original spelling, quotes and spacing of unchanged values.
fn set(table: &mut dyn TableLike, key: &str, value: impl Into<Value>, add: bool) {
    let mut value = value.into();
    if let Some(text) = value.as_str().filter(|s| s.contains(['\n', '\r'])) {
        value = one_line(text);
    }
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        if old.as_str().is_some_and(|s| Some(s) == value.as_str())
            || old.as_bool().is_some_and(|b| Some(b) == value.as_bool())
            || old
                .as_integer()
                .is_some_and(|n| Some(n) == value.as_integer())
        {
            return;
        }
        *value.decor_mut() = old.decor().clone();
        *old = value;
    } else if add {
        table.insert(key, Item::Value(value));
    }
}

fn section<'a>(parent: &'a mut dyn TableLike, key: &str) -> &'a mut dyn TableLike {
    parent
        .entry(key)
        .or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_like_mut()
        .unwrap()
}

fn write_settings(doc: &mut DocumentMut, s: &Settings, first: bool) {
    let d = Settings::default();
    let root = doc.as_table_mut();
    set(
        root,
        "preset",
        id(s.preset, PRESETS),
        first || s.preset != d.preset,
    );
    let mods = section(root, "mods");
    set(
        mods,
        "instance",
        s.instance.to_string_lossy().as_ref(),
        first || s.instance != d.instance,
    );
    set(
        mods,
        "profile",
        s.profile.as_str(),
        first || s.profile != d.profile,
    );
    set(
        mods,
        "output",
        s.output.to_string_lossy().as_ref(),
        first || s.output != d.output,
    );
    let include = section(root, "include");
    set(include, "pbr", s.pbr, first || s.pbr != d.pbr);
    set(
        include,
        "complex_material",
        s.complex,
        first || s.complex != d.complex,
    );

    let resize = section(root, "resize");
    set(resize, "enabled", s.resize, first || s.resize != d.resize);
    let sizes = section(resize, "sizes");
    let mut family = None;
    for (&ty, size) in &s.sizes {
        let default = &d.sizes[&ty];
        if first || size != default || sizes.contains_key(ty.id()) {
            let row = sizes
                .entry(ty.id())
                .or_insert_with(|| Item::Value(InlineTable::new().into()))
                .as_table_like_mut()
                .unwrap();
            set(
                row,
                "max",
                max_value(size.max),
                first || size.max != default.max,
            );
            set(
                row,
                "min",
                i64::from(size.min),
                first || size.min != default.min,
            );
            if first && family != Some(ty.family()) {
                family = Some(ty.family());
                sizes
                    .key_mut(ty.id())
                    .unwrap()
                    .leaf_decor_mut()
                    .set_prefix(format!("# {}\n", ty.family().label()));
            }
        }
    }
    let mips = section(root, "mipmaps");
    set(mips, "enabled", s.mips, first || s.mips != d.mips);
    set(
        mips,
        "mode",
        id(s.mip_mode, MODES),
        first || s.mip_mode != d.mip_mode,
    );
    set(mips, "bake", s.bake, first || s.bake != d.bake);
    set(mips, "fill", s.fill, first || s.fill != d.fill);
    let add_quality = first || s.quality != s.preset.quality().unwrap_or(Quality::Default);
    let mut quality = Value::from(id(s.quality, QUALITIES));
    if add_quality && !root.contains_key("encoding") {
        let mut encoding = Table::new();
        encoding.set_position(root["mipmaps"].as_table().and_then(Table::position));
        root.insert("encoding", Item::Table(encoding));
        quality.decor_mut().set_suffix(" # fast, default or max");
    }
    set(section(root, "encoding"), "quality", quality, add_quality);
    let compress = section(root, "compress");
    set(
        compress,
        "enabled",
        s.compress,
        first || s.compress != d.compress,
    );

    let mut optimise = Value::from(s.optimise);
    optimise
        .decor_mut()
        .set_suffix(" # grey height, mask and specular maps to BC4");
    set(
        compress,
        "optimise",
        optimise,
        first || s.optimise != d.optimise,
    );

    let advanced = section(root, "advanced");
    let a = &s.advanced;
    let defaults = &d.advanced;
    set(
        advanced,
        "summary_first",
        a.summary_first,
        first || a.summary_first != defaults.summary_first,
    );
    set(
        advanced,
        "complete_at",
        i64::from(a.complete_at),
        first || a.complete_at != defaults.complete_at,
    );
    set(
        advanced,
        "compress_min_side",
        i64::from(a.compress_min_side),
        first || a.compress_min_side != defaults.compress_min_side,
    );
    set(
        advanced,
        "include_bsa",
        a.include_bsa,
        first || a.include_bsa != defaults.include_bsa,
    );
    set(
        advanced,
        "threads",
        a.threads as i64,
        first || a.threads != defaults.threads,
    );
    if first {
        root.key_mut("preset").unwrap().leaf_decor_mut().set_prefix(
            "# MippRs settings. The window writes this file and keeps your comments.\n\
             # In a rule line, resize, mips, compress and optimise take true or false. Use build = \"add\" or \"rebuild\".\n\
             # Leave a field out to follow All textures, then the main window.\n",
        );
        root["preset"]
            .as_value_mut()
            .unwrap()
            .decor_mut()
            .set_suffix(
                " # make-mipmaps, make-mipmaps-compress, quality, balanced, performance, custom",
            );
        root["resize"]["sizes"]
            .as_table_mut()
            .unwrap()
            .decor_mut()
            .set_prefix(
                "# max: a size, \"none\", \"half\", \"quarter\", \"colour\", \"half-colour\" or \"quarter-colour\"\n",
            );
        for (section, key, comment) in [
            ("mipmaps", "mode", " # add or rebuild"),
            (
                "advanced",
                "summary_first",
                " # show what would change before writing",
            ),
            (
                "advanced",
                "complete_at",
                " # a chain that ends at this size or smaller needs no more mips",
            ),
            ("advanced", "threads", " # 0 uses all cores but one"),
        ] {
            root[section][key]
                .as_value_mut()
                .unwrap()
                .decor_mut()
                .set_suffix(comment);
        }
    }
}

fn clear_rows(list: &mut Item) -> Item {
    let old = list.clone();
    if let Some(array) = list.as_array_mut() {
        array.clear();
    } else {
        list.as_array_of_tables_mut().unwrap().clear();
    }
    old
}

fn push_row<'a>(
    list: &'a mut Item,
    source: Option<&Item>,
    position: Option<isize>,
) -> &'a mut Item {
    let len = if let Some(array) = list.as_array_mut() {
        let row = source
            .and_then(Item::as_inline_table)
            .cloned()
            .unwrap_or_default();
        array.push_formatted(Value::InlineTable(row));
        array.len()
    } else {
        let tables = list.as_array_of_tables_mut().unwrap();
        let mut row = source.and_then(Item::as_table).cloned().unwrap_or_default();
        // A [[rule.line]] with no position follows its parent when the rule moves.
        row.set_position(position);
        tables.push(row);
        tables.len()
    };
    &mut list[len - 1]
}

fn rename(row: &mut Item, original: &dyn TableLike, from: &str, to: &str) {
    // Renaming a key by removing and appending it loses its position and comments.
    row.as_table_like_mut().unwrap().clear();
    for (name, item) in original.iter() {
        let old_key = original.key(name).unwrap();
        let new_key = if name == from {
            Key::new(to).with_leaf_decor(old_key.leaf_decor().clone())
        } else {
            old_key.clone()
        };
        if let Some(table) = row.as_table_mut() {
            table.insert_formatted(&new_key, item.clone());
        } else {
            row.as_inline_table_mut()
                .unwrap()
                .insert_formatted(&new_key, item.as_value().unwrap().clone());
        }
    }
}

fn write_rules(doc: &mut DocumentMut, rules: &[Rule]) {
    if rules.is_empty() && !doc.get("rule").is_some_and(Item::is_array) {
        doc.remove("rule");
        return;
    }
    let tables = doc["rule"].or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    let old = clear_rows(tables);
    for (index, rule) in rules.iter().enumerate() {
        let (key, target) = match &rule.matches {
            Match::Texture(path) => ("texture", Value::from(path.as_str())),
            Match::TexturePath(path) => ("texture_path", Value::from(path.as_str())),
            Match::MeshPath(path) => ("mesh_path", Value::from(path.as_str())),
            Match::Kind(kind) => ("kind", Value::from(kind.id())),
            Match::All => ("all", Value::from(true)),
        };
        let source = rule.source.and_then(|i| old.get(i));
        let position = old
            .get(index)
            .and_then(Item::as_table)
            .and_then(Table::position);
        let row = push_row(tables, source, position);
        if let Some(original) = source
            .and_then(Item::as_table_like)
            .filter(|t| !t.contains_key(key))
        {
            if let Some(old_key) = ["texture", "texture_path", "mesh_path", "kind"]
                .into_iter()
                .find(|k| original.contains_key(k))
            {
                rename(row, original, old_key, key);
            }
        }
        let table = row.as_table_like_mut().unwrap();
        optional(table, "built_in", rule.built_in.as_deref().map(Value::from));
        set(table, "name", rule.name.as_str(), !rule.name.is_empty());
        set(table, "note", rule.note.as_str(), !rule.note.is_empty());
        set(table, key, target, true);
        if !rule.lines.is_empty() || table.contains_key("line") {
            let array = table
                .entry("line")
                .or_insert(Item::Value(Array::new().into()));
            write_lines(array, &rule.lines);
        }
    }
}

fn optional(table: &mut dyn TableLike, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        set(table, key, value, true);
    } else {
        table.remove(key);
    }
}

fn write_lines(array: &mut Item, lines: &[Line]) {
    let old = clear_rows(array);
    for line in lines {
        let ty = line.ty.map_or("all", Type::id);
        let original =
            rows(&old).find(|v| v.get("type").and_then(Item::as_str).unwrap_or("all") == ty);
        let row = push_row(array, original, None);
        if let Some(old) = original.and_then(Item::as_table_like).filter(|t| {
            matches!(
                t.get("mips").and_then(Item::as_str),
                Some("add" | "rebuild")
            )
        }) {
            rename(row, old, "mips", "build");
        }
        let row = row.as_table_like_mut().unwrap();
        set(row, "type", ty, original.is_none() || line.ty.is_some());
        optional(row, "resize", line.resize.map(Value::from));
        optional(row, "max", line.max.map(max_value));
        optional(row, "min", line.min.map(|n| Value::from(i64::from(n))));
        optional(row, "mips", line.mips.map(Value::from));
        optional(row, "build", line.build.map(|m| Value::from(id(m, MODES))));
        for (key, off) in [("bake", line.bake_off), ("fill", line.fill_off)] {
            optional(row, key, off.then(|| Value::from(false)));
        }
        optional(row, "compress", line.compress.map(Value::from));
        optional(row, "optimise", line.optimise.map(Value::from));
    }
}
