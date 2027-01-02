use super::{Plan, Settings};
use std::collections::{BTreeMap, HashSet};
use std::fmt::{self, Write};
use std::path::Path;

#[derive(Default)]
struct Group {
    count: usize,
    lines: String,
}
impl Group {
    fn add(&mut self, line: impl fmt::Display) {
        self.count += 1;
        if self.count <= 200 {
            writeln!(self.lines, "{line}").unwrap();
        }
    }
    fn show(&self, text: &mut String, name: &str) {
        if self.count != 0 {
            writeln!(text, "\n{name} ({})", self.count).unwrap();
            text.push_str(&self.lines);
            if self.count > 200 {
                writeln!(text, "and {} more", self.count - 200).unwrap();
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Report {
    pub total: usize,
    pub current: usize,
    pub removed: usize,
    pub errors: usize,
    before: u64,
    after: u64,
    changes: Group,
    groups: BTreeMap<&'static str, Group>,
    attention: HashSet<String>,
    elsewhere: String,
}
pub(super) fn size(n: u64) -> String {
    if n < 1_000_000 {
        format!("{n} bytes")
    } else if n < 100_000_000 {
        format!("{:.1} MB", n as f64 / 1e6)
    } else {
        format!("{:.1} GB", n as f64 / 1e9)
    }
}
pub(super) fn textures(n: usize) -> String {
    format!("{n} texture{}", if n == 1 { "" } else { "s" })
}
impl Report {
    pub fn line(&mut self, reason: &'static str, line: impl fmt::Display) {
        self.groups.entry(reason).or_default().add(line);
    }
    pub fn error(&mut self, path: &str, reason: &str) {
        self.attention.insert(path.to_owned());
        self.errors += 1;
        self.line("Errors", format_args!("{path} — {reason}"));
    }
    pub fn kept(&mut self, path: &str, at: &Path, why: &str) {
        self.attention.insert(path.to_owned());
        self.line("Files kept", format_args!("{} — {why}", at.display()));
    }
    pub fn moved(&mut self, path: &str, at: &Path, why: &str) {
        self.attention.insert(path.to_owned());
        writeln!(self.elsewhere, "{path} — {} — {why}", at.display()).unwrap();
    }
    pub fn changed(&mut self, path: &str, old: u64, new: u64) {
        self.before += old;
        self.after += new;
        self.changes
            .add(format_args!("{path} — {old} to {new} bytes"));
    }
    pub fn written(&self) -> usize {
        self.changes.count
    }

    pub fn save(
        &self,
        file: &Path,
        s: &Settings,
        preview: Option<&Plan>,
        status: &str,
    ) -> Result<(), String> {
        let mut text = String::new();
        writeln!(text, "MippRs   {}\n{status}", engine::events::now_rfc3339()).unwrap();
        let on = |value| if value { "on" } else { "off" };
        let part = |value: bool, switch: fn(&crate::settings::Line) -> Option<bool>| {
            if !value
                && s.rules
                    .iter()
                    .flat_map(|r| &r.lines)
                    .any(|l| switch(l) == Some(true))
            {
                "off, on in rules"
            } else {
                on(value)
            }
        };
        writeln!(
            text,
            "Profile {} | Mipmaps {} ({:?}) | Resize {} | Compress {} | Quality {:?} | \
             Bake {} | Fill {} | PBR {} | Complex {} | Archives {} | {} rules",
            s.profile,
            part(s.mips, |l| l.mips),
            s.mip_mode,
            part(s.resize, |l| l.resize),
            part(s.compress, |l| l.compress),
            s.quality,
            on(s.bake),
            on(s.fill),
            on(s.pbr),
            on(s.complex),
            on(s.advanced.include_bsa),
            s.rule_count()
        )
        .unwrap();
        writeln!(
            text,
            "{} textures found, {} up to date, {} errors",
            self.total, self.current, self.errors
        )
        .unwrap();
        if let Some(plan) = preview {
            let mut changes = Group::default();
            let mut removals = Group::default();
            let mut before = 0;
            for w in &plan.writes {
                before += w.bytes;
                changes.add(format_args!(
                    "{} — {} to about {} bytes",
                    w.path, w.bytes, w.result
                ));
            }
            for name in &plan.remove {
                removals.add(name);
            }
            writeln!(
                text,
                "{before} bytes before, about {} bytes after",
                plan.bytes
            )
            .unwrap();
            changes.show(&mut text, "Planned changes");
            removals.show(&mut text, "Files to remove");
        } else {
            writeln!(
                text,
                "{} changed, {} removed, {} bytes before, {} bytes after",
                self.written(),
                self.removed,
                self.before,
                self.after
            )
            .unwrap();
            self.changes.show(&mut text, "Changed textures");
        }
        for (reason, group) in &self.groups {
            group.show(&mut text, reason);
        }
        if !self.elsewhere.is_empty() {
            text.push_str("\nFiles kept elsewhere\n");
            text.push_str(&self.elsewhere);
        }
        texcore::dds::write_atomic(file, text.as_bytes())
            .map_err(|e| format!("Could not write {}. {e}", file.display()))
    }

    pub fn notice(&self) -> Option<String> {
        let mut text = String::new();
        if let Some(group) = self.groups.get("Gaps") {
            let n = group.count;
            let files = if n == 1 { "file" } else { "files" };
            write!(text, "{n} {files} could not be read").unwrap();
        }
        let n = self.attention.len();
        if n != 0 {
            if !text.is_empty() {
                text.push_str(" and ");
            }
            let verb = if n == 1 { "needs" } else { "need" };
            write!(text, "{n} {verb} a look").unwrap();
        }
        if text.is_empty() {
            return None;
        }
        text.push_str(", see mippr-report.txt.");
        Some(text)
    }

    pub fn done(&self, out: &Path) -> String {
        let mut text = format!(
            "{} changed, {}. ",
            textures(self.written()),
            size(self.after)
        );
        if let Some(notice) = self.notice() {
            write!(text, "{notice} ").unwrap();
        }
        let name = out.file_name().unwrap_or_default().to_string_lossy();
        write!(text, "Enable {name} in Mod Organizer and put it last.").unwrap();
        text
    }
}
