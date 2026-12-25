//! Compiles `src/shaders.hlsl` to DXBC with `D3DCompile`.

use std::path::{Path, PathBuf};

use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_WARNINGS_ARE_ERRORS,
    D3DCompile,
};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::core::{PCSTR, s};

const SOURCE: &str = "src/shaders.hlsl";

fn main() {
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-changed=build.rs");
    if let Err(error) = run() {
        eprintln!("shader compilation failed: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let source = std::fs::read(SOURCE).map_err(|e| format!("reading {SOURCE}: {e}"))?;
    let out = std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?;
    let out = PathBuf::from(out);
    let shaders: [(&str, PCSTR, PCSTR); 5] = [
        ("vs_cell", s!("vs_cell"), s!("vs_4_0")),
        ("vs_glyph", s!("vs_glyph"), s!("vs_4_0")),
        ("ps_background", s!("ps_background"), s!("ps_4_0")),
        ("ps_glyph", s!("ps_glyph"), s!("ps_4_0")),
        ("ps_compose", s!("ps_compose"), s!("ps_4_0")),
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
