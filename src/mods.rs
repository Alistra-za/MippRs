use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use modscan::qtini::Ini;

pub fn profiles(instance: &Path) -> Result<Vec<String>, String> {
    Instance::read(instance)?.profiles()
}

pub fn default_output(instance: &Path) -> Result<PathBuf, String> {
    Ok(Instance::read(instance)?.default_output())
}

pub(crate) struct Instance {
    ini: Ini,
    base: PathBuf,
}

impl Instance {
    pub(crate) fn read(root: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(root.join("ModOrganizer.ini")).map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                "This Mod Organizer folder was not found.".to_owned()
            } else {
                format!("Could not read ModOrganizer.ini. {e}")
            }
        })?;
        let ini = Ini::parse(text.trim_start_matches('\u{feff}'));
        let base = ini
            .get("Settings", "base_directory")
            .map_or_else(|| root.to_owned(), |dir| root.join(dir));
        Ok(Self { ini, base })
    }

    fn directory(&self, key: &str, default: &str) -> PathBuf {
        let dir = self
            .ini
            .get("Settings", key)
            .unwrap_or_else(|| default.into());
        self.base
            .join(dir.replace("%BASE_DIR%", &self.base.to_string_lossy()))
    }

    pub(crate) fn default_output(&self) -> PathBuf {
        self.directory("mod_directory", "mods")
            .join("MippRs_Output")
    }

    pub(crate) fn selected_profile(&self) -> Option<String> {
        self.ini.get("General", "selected_profile")
    }

    pub(crate) fn profiles(&self) -> Result<Vec<String>, String> {
        let dir = self.directory("profiles_directory", "profiles");
        profile_names(&dir)
            .map_err(|e| format!("Could not read the profiles in {}. {e}", dir.display()))
    }
}

fn profile_names(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !fs::metadata(entry.path())?.is_dir() {
            continue;
        }
        match fs::metadata(entry.path().join("modlist.txt")) {
            Ok(file) if file.is_file() => {
                names.push(entry.file_name().to_string_lossy().into_owned())
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}
