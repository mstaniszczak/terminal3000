//! For a Windows program: compiles `src/render/shaders.hlsl` to DXBC with
//! `D3DCompile` and embeds the application manifest and the program icon into
//! the executable. A program for another system needs none of it.
//!
//! In a build script `cfg` is about the system that builds. What the program is
//! built for is in the variables that Cargo sets.

use std::ffi::CStr;
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;

#[cfg(windows)]
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_WARNINGS_ARE_ERRORS,
    D3DCompile,
};
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D::ID3DBlob;
#[cfg(windows)]
use windows::core::{PCSTR, s};

const SOURCE: &str = "src/render/shaders.hlsl";
const MANIFEST: &str = "t3k.exe.manifest";
const ICON: &str = "assets/t3k.ico";
/// The number of the icon among the resources of the program, as the program
/// loads it. The lowest one is also what Explorer shows.
#[cfg(windows)]
const ICON_GROUP: u16 = 1;

/// The name of each shader's file in `OUT_DIR`, its entry point and the profile
/// it is compiled for.
const SHADERS: [(&str, &CStr, &CStr); 4] = [
    ("vs_cell", c"vs_cell", c"vs_4_0"),
    ("ps_cell", c"ps_cell", c"ps_4_0"),
    ("vs_overlay", c"vs_overlay", c"vs_4_0"),
    ("ps_overlay", c"ps_overlay", c"ps_4_0"),
];

#[cfg(windows)]
#[path = "ico_res.rs"]
#[allow(dead_code)] // The sizes of the frames are for the test of the program.
mod ico_res;

fn main() {
    match std::env::var("CARGO_CFG_TARGET_OS") {
        Ok(system) if system == "windows" => {}
        Ok(_) => {
            // Without such a line Cargo runs the script again after a change of
            // any file of the package.
            println!("cargo:rerun-if-changed=build.rs");
            return;
        }
        Err(error) => {
            eprintln!("reading CARGO_CFG_TARGET_OS failed: {error}");
            std::process::exit(1);
        }
    }
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-changed={MANIFEST}");
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-changed=ico_res.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if let Err(error) = prepare_windows_program() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn prepare_windows_program() -> Result<(), String> {
    embed_manifest().map_err(|e| format!("embedding the manifest failed: {e}"))?;
    embed_icon().map_err(|e| format!("embedding the icon failed: {e}"))?;
    compile_shaders().map_err(|e| format!("shader compilation failed: {e}"))
}

/// A system other than Windows has no compiler for the shaders, and the
/// manifest and the icon are left out. Empty files in place of the shaders are
/// enough to type-check the program.
#[cfg(not(windows))]
fn prepare_windows_program() -> Result<(), String> {
    let out = std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?;
    let out = PathBuf::from(out);
    for (name, _, _) in SHADERS {
        let path = out.join(name).with_extension("cso");
        std::fs::write(&path, []).map_err(|e| format!("writing {}: {e}", path.display()))?;
    }
    println!(
        "cargo:warning=built for Windows on another system, without shaders, manifest and icon: \
         this build can be type-checked but not linked into a working program"
    );
    Ok(())
}

/// Has the MSVC linker put the manifest into the executable. rustc embeds none
/// of its own, and `/MANIFESTUAC:NO` keeps the linker from generating one, so
/// the file is the whole manifest.
#[cfg(windows)]
fn embed_manifest() -> Result<(), String> {
    let target = std::env::var("CARGO_CFG_TARGET_ENV").map_err(|e| e.to_string())?;
    if target != "msvc" {
        return Err(format!("only the MSVC linker is supported, not '{target}'"));
    }
    let directory = std::env::var_os("CARGO_MANIFEST_DIR").ok_or("no CARGO_MANIFEST_DIR")?;
    let manifest = PathBuf::from(directory).join(MANIFEST);
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
    Ok(())
}

/// Writes the icon as a resource file and hands it to the linker.
#[cfg(windows)]
fn embed_icon() -> Result<(), String> {
    let ico = std::fs::read(ICON).map_err(|e| format!("reading {ICON}: {e}"))?;
    let out = std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?;
    let path = PathBuf::from(out).join("icon.res");
    let res = ico_res::res_file(&ico, ICON_GROUP).map_err(|e| format!("{ICON}: {e}"))?;
    std::fs::write(&path, res).map_err(|e| format!("writing {}: {e}", path.display()))?;
    println!("cargo:rustc-link-arg-bins={}", path.display());
    Ok(())
}

#[cfg(windows)]
fn compile_shaders() -> Result<(), String> {
    let source = std::fs::read(SOURCE).map_err(|e| format!("reading {SOURCE}: {e}"))?;
    let out = std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?;
    let out = PathBuf::from(out);
    for (name, entry, target) in SHADERS {
        compile(
            &source,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            &out.join(name).with_extension("cso"),
        )
        .map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

#[cfg(windows)]
fn compile(source: &[u8], entry: PCSTR, target: PCSTR, path: &Path) -> Result<(), String> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let flags = D3DCOMPILE_ENABLE_STRICTNESS
        | D3DCOMPILE_OPTIMIZATION_LEVEL3
        | D3DCOMPILE_WARNINGS_ARE_ERRORS;
    // SAFETY: the pointer and length describe `source`, the names are static
    // NUL-terminated strings and both out pointers are live locals.
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("shaders.hlsl"),
            None,
            None,
            entry,
            target,
            flags,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = result {
        let log = errors.as_ref().map(blob_bytes).unwrap_or_default();
        return Err(format!("{error}: {}", String::from_utf8_lossy(&log)));
    }
    let code = code.ok_or("D3DCompile returned no code")?;
    std::fs::write(path, blob_bytes(&code)).map_err(|e| format!("writing {}: {e}", path.display()))
}

#[cfg(windows)]
fn blob_bytes(blob: &ID3DBlob) -> Vec<u8> {
    // SAFETY: the blob owns a buffer of exactly this size for as long as it
    // lives, and the bytes are copied out before it is released.
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
            .to_vec()
    }
}
