//! Embeds the icon and version information into wisak.exe, so Explorer,
//! shortcuts and Task Manager show them.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/wisak.ico");
    // Only the window has an icon.
    if env::var_os("CARGO_CFG_WINDOWS").is_none() || env::var_os("CARGO_FEATURE_GUI").is_none() {
        return;
    }
    let var = |name: &str| env::var(name).unwrap();
    let icon = PathBuf::from(var("CARGO_MANIFEST_DIR")).join("assets").join("wisak.ico");
    // rc.exe accepts forward slashes, which need no escaping in its strings.
    let icon = icon.display().to_string().replace('\\', "/");
    let version = var("CARGO_PKG_VERSION");
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(|p| var(&format!("CARGO_PKG_VERSION_{p}")));
    let numbers = format!("{},0", numbers.join(","));
    let rc = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "WiSAK"
      VALUE "FileVersion", "{version}"
      VALUE "ProductName", "WiSAK"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "wisak.exe"
      VALUE "LegalCopyright", "MIT OR Apache-2.0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let path = PathBuf::from(var("OUT_DIR")).join("wisak.rc");
    std::fs::write(&path, rc).unwrap();
    embed_resource::compile_for(&path, ["wisak"], embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
