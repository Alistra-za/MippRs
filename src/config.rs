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
const MIPS: &[(RuleMips, &str)] = &[
    (RuleMips::Leave, "leave"),
    (RuleMips::Add, "add"),
    (RuleMips::Rebuild, "rebuild"),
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
            return Err(self.invalid("can only be false. Leave it out to use the main setting."));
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

fn parse(text: &str) -> Result<Settings, ConfigError> {
    let doc = document(text)?;
    let mut s = Settings::default();
    let mut built_ins = std::mem::take(&mut s.rules);
    for field in fields(text, doc.as_table()) {
        match field.key {
            "preset" => s.preset = field.choice(PRESETS)?,
            "rule" => {
                let tables = field
                    .item
                    .as_array_of_tables()
                    .ok_or_else(|| field.invalid("needs a [[rule]] heading."))?;
                for (index, table) in tables.iter().enumerate() {
                    s.rules.push(read_rule(text, table, index, &mut built_ins)?);
                }
            }
            "mods" | "include" | "resize" | "mipmaps" | "compress" | "advanced" => {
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
                        ("compress", "enabled") => s.compress = f.boolean()?,
                        ("advanced", "summary_first") => s.advanced.summary_first = f.boolean()?,
                        ("advanced", "complete_at") => s.advanced.complete_at = f.number()?,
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
    table: &Table,
    index: usize,
    built_ins: &mut Vec<Rule>,
) -> Result<Rule, ConfigError> {
    let mut matches = None;
    let mut built_in = None;
    let mut name = String::new();
    let mut note = String::new();
    let mut lines = vec![];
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
                let array = f
                    .item
                    .as_array()
                    .ok_or_else(|| f.invalid("must be a list of tables."))?;
                for value in array {
                    let row = value.as_inline_table().ok_or_else(|| {
                        error(text, value.span(), "Each rule line must be a table.")
                    })?;
                    let line = read_line(text, row)?;
                    if lines.iter().any(|other: &Line| other.ty == line.ty) {
                        return Err(error(
                            text,
                            row.get("type").and_then(Value::span).or_else(|| row.span()),
                            "A type can appear only once in each rule.",
                        ));
                    }
                    lines.push(line);
                }
            }
            key => {
                let target =
                    match key {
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
                if matches.replace(target).is_some() {
                    return Err(f.invalid("adds a second match. Choose only one per rule."));
                }
            }
        }
    }
    let matches = matches.ok_or_else(|| {
        error(
            text,
            table.span(),
            "A rule needs one match. Choose texture, texture_path, mesh_path or kind.",
        )
    })?;
    Ok(Rule {
        source: Some(index),
        built_in,
        name,
        note,
        matches,
        lines,
    })
}

fn read_line(text: &str, table: &InlineTable) -> Result<Line, ConfigError> {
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
            "max" => line.max = Some(f.max()?),
            "min" => line.min = Some(f.size()?),
            "mips" => line.mips = Some(f.choice(MIPS)?),
            "bake" => line.bake_off = f.off()?,
            "fill" => line.fill_off = f.off()?,
            "compress" => line.compress_off = f.off()?,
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

// Keep the original spelling, quotes and spacing of unchanged values.
fn set(table: &mut dyn TableLike, key: &str, value: impl Into<Value>, add: bool) {
    let mut value = value.into();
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
    let compress = section(root, "compress");
    set(
        compress,
        "enabled",
        s.compress,
        first || s.compress != d.compress,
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
            "# MippRs settings. The window writes this file and keeps your comments.\n",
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

fn write_rules(doc: &mut DocumentMut, rules: &[Rule]) {
    if rules.is_empty() {
        doc.remove("rule");
        return;
    }
    let tables = doc["rule"]
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .unwrap();
    let old = std::mem::take(tables);
    for (index, rule) in rules.iter().enumerate() {
        let (key, target) = match &rule.matches {
            Match::Texture(path) => ("texture", path.as_str()),
            Match::TexturePath(path) => ("texture_path", path.as_str()),
            Match::MeshPath(path) => ("mesh_path", path.as_str()),
            Match::Kind(kind) => ("kind", kind.id()),
        };
        let source = rule.source.and_then(|i| old.get(i));
        let mut table = source.cloned().unwrap_or_default();
        if let Some(original) = source.filter(|t| !t.contains_key(key)) {
            // Renaming a match by removing and appending it loses its position and comments.
            table.clear();
            for (name, item) in original {
                let old_key = original.key(name).unwrap();
                if matches!(name, "texture" | "texture_path" | "mesh_path" | "kind") {
                    let new_key = Key::new(key).with_leaf_decor(old_key.leaf_decor().clone());
                    table.insert_formatted(&new_key, item.clone());
                } else {
                    table.insert_formatted(old_key, item.clone());
                }
            }
        }
        // toml_edit prints tables in their original document positions.
        table.set_position(old.get(index).and_then(Table::position));
        optional(
            &mut table,
            "built_in",
            rule.built_in.as_deref().map(Value::from),
        );
        set(
            &mut table,
            "name",
            rule.name.as_str(),
            !rule.name.is_empty(),
        );
        set(
            &mut table,
            "note",
            rule.note.as_str(),
            !rule.note.is_empty(),
        );
        set(&mut table, key, target, true);
        if !rule.lines.is_empty() || table.contains_key("line") {
            let array = table["line"]
                .or_insert(Item::Value(Array::new().into()))
                .as_array_mut()
                .unwrap();
            write_lines(array, &rule.lines);
        }
        tables.push(table);
    }
}

fn optional(table: &mut dyn TableLike, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        set(table, key, value, true);
    } else {
        table.remove(key);
    }
}

fn write_lines(array: &mut Array, lines: &[Line]) {
    let old = array.clone();
    array.clear();
    for line in lines {
        let ty = line.ty.map_or("all", Type::id);
        let original = old.iter().find(|v| {
            v.as_inline_table()
                .unwrap()
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("all")
                == ty
        });
        let mut row = original
            .and_then(Value::as_inline_table)
            .cloned()
            .unwrap_or_default();
        set(
            &mut row,
            "type",
            ty,
            original.is_none() || line.ty.is_some(),
        );
        optional(&mut row, "max", line.max.map(max_value));
        optional(&mut row, "min", line.min.map(|n| Value::from(i64::from(n))));
        optional(
            &mut row,
            "mips",
            line.mips.map(|m| Value::from(id(m, MIPS))),
        );
        for (key, off) in [
            ("bake", line.bake_off),
            ("fill", line.fill_off),
            ("compress", line.compress_off),
        ] {
            optional(&mut row, key, off.then(|| Value::from(false)));
        }
        array.push_formatted(Value::InlineTable(row));
    }
}
