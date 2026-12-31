//! Puts the icon, the manifest and the version into the exe, and makes sure
//! that each role only loads the parts of Windows it uses.

/// These libraries are loaded at their first use instead of at the start. The
/// guardian, for example, runs all day and must not carry the video decoder of
/// Windows around with it. And on Windows 10, dcomp.dll lacks a function that
/// `player/direct.rs` uses. Loaded at the start, it would keep us from starting.
const LOADED_WHEN_NEEDED: [&str; 19] = [
    "advapi32.dll",
    "combase.dll",
    "comdlg32.dll",
    "d3d11.dll",
    "dcomp.dll",
    "dwmapi.dll",
    "dxgi.dll",
    "gdiplus.dll",
    "mf.dll",
    "mfplat.dll",
    "mfreadwrite.dll",
    "ole32.dll",
    "oleaut32.dll",
    "propsys.dll",
    "shell32.dll",
    "userenv.dll",
    "uxtheme.dll",
    "winmm.dll",
    "wtsapi32.dll",
];

fn main() {
    println!("cargo:rerun-if-changed=assets");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let text = format!("VERSION_TEXT=\"{}\"", version.strip_suffix(".0").unwrap_or(&version));
    let numbers = format!("VERSION_NUMBERS={},0", version.replace('.', ","));
    embed_resource::compile("assets/app.rc", [text, numbers]).manifest_required().unwrap();

    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    for library in LOADED_WHEN_NEEDED {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{library}");
    }
    // Not every role of every version uses all of them, and that is fine.
    println!("cargo:rustc-link-arg-bins=/IGNORE:4199");
    // The others are loaded before our first line of code runs. This number is
    // LOAD_LIBRARY_SEARCH_SYSTEM32: never take one that lies next to the exe.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
}
