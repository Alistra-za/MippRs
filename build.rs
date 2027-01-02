//! Icon, name and version in the exe's Windows properties, made with the Windows SDK's rc.exe. Without it the build only warns.
use std::path::PathBuf;
use std::process::Command;
use std::{env, fs};

fn rc_exe() -> Option<PathBuf> {
    let kits = fs::read_dir(r"C:\Program Files (x86)\Windows Kits\10\bin").ok()?;
    let mut found: Vec<_> = kits
        .flatten()
        .map(|e| e.path().join(r"x64\rc.exe"))
        .filter(|p| p.exists())
        .collect();
    found.sort();
    found.pop()
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/mipprs.ico");
    let Some(rc) = rc_exe() else {
        println!("cargo:warning=rc.exe not found, mipprs.exe gets no icon or version information");
        return;
    };
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = format!("{},0", version.replace('.', ","));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("assets/mipprs.ico", out.join("mipprs.ico")).unwrap();
    let (script, res) = (out.join("mipprs.rc"), out.join("mipprs.res"));
    let text = format!(
        r#"1 ICON "mipprs.ico"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "ProductName", "MippRs"
      VALUE "FileDescription", "MippRs, mipmaps and texture sizes for Skyrim mods"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "mipprs.exe"
      VALUE "InternalName", "mipprs"
      VALUE "LegalCopyright", "Licensed under GPL-3.0-or-later"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    fs::write(&script, text).unwrap();
    // rc.exe looks for the icon beside its script.
    let done = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg(&script)
        .status();
    assert!(done.is_ok_and(|s| s.success()), "rc.exe failed");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}
