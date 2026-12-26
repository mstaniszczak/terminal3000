//! Compiles `src/render/shaders.hlsl` to DXBC with `D3DCompile` and embeds the
//! application manifest into the executable.

use std::path::{Path, PathBuf};

use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_WARNINGS_ARE_ERRORS,
    D3DCompile,
};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::core::{PCSTR, s};

const SOURCE: &str = "src/render/shaders.hlsl";
const MANIFEST: &str = "t3k.exe.manifest";

fn main() {
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-changed={MANIFEST}");
    println!("cargo:rerun-if-changed=build.rs");
    if let Err(error) = embed_manifest() {
        eprintln!("embedding the manifest failed: {error}");
        std::process::exit(1);
    }
    if let Err(error) = run() {
        eprintln!("shader compilation failed: {error}");
        std::process::exit(1);
    }
}

/// Has the MSVC linker put the manifest into the executable. rustc embeds none
/// of its own, and `/MANIFESTUAC:NO` keeps the linker from generating one, so
/// the file is the whole manifest.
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

fn run() -> Result<(), String> {
    let source = std::fs::read(SOURCE).map_err(|e| format!("reading {SOURCE}: {e}"))?;
    let out = std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?;
    let out = PathBuf::from(out);
    let shaders: [(&str, PCSTR, PCSTR); 4] = [
        ("vs_cell", s!("vs_cell"), s!("vs_4_0")),
        ("ps_cell", s!("ps_cell"), s!("ps_4_0")),
        ("vs_overlay", s!("vs_overlay"), s!("vs_4_0")),
        ("ps_overlay", s!("ps_overlay"), s!("ps_4_0")),
    ];
    for (name, entry, target) in shaders {
        compile(
            &source,
            entry,
            target,
            &out.join(name).with_extension("cso"),
        )
        .map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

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

fn blob_bytes(blob: &ID3DBlob) -> Vec<u8> {
    // SAFETY: the blob owns a buffer of exactly this size for as long as it
    // lives, and the bytes are copied out before it is released.
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
            .to_vec()
    }
}
