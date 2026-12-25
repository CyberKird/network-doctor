//! Compiles the shaders of the 3D scenes and embeds the icon, so neither costs time at start.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/scene/shaders.hlsl");
    println!("cargo:rerun-if-changed=resources");
    println!("cargo:rerun-if-changed=../../build/icon.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        shaders();
        embed_resource::compile_for("resources/app.rc", ["network-doctor"], embed_resource::NONE)
            .manifest_optional()
            .expect("resources");
    }
}

#[cfg(windows)]
fn shaders() {
    use std::{ffi::CString, fs, path::PathBuf};
    use windows::{
        Win32::Graphics::Direct3D::{
            Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile},
            ID3DBlob,
        },
        core::PCSTR,
    };

    let source = fs::read("src/scene/shaders.hlsl").expect("shaders.hlsl");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    for (entry, target) in [
        ("vs", "vs_4_1"),
        ("vs_shadow", "vs_4_1"),
        ("vs_ground", "vs_4_1"),
        ("ps", "ps_4_1"),
        ("ps_ground", "ps_4_1"),
    ] {
        let name = CString::new(entry).unwrap();
        let profile = CString::new(target).unwrap();
        let (mut code, mut errors) = (None, None);
        // SAFETY: every pointer outlives the call and the length matches the source.
        let result = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                None,
                None,
                None,
                PCSTR(name.as_ptr().cast()),
                PCSTR(profile.as_ptr().cast()),
                D3DCOMPILE_OPTIMIZATION_LEVEL3,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        // SAFETY: a blob owns its buffer for as long as it lives.
        let bytes = |blob: &ID3DBlob| unsafe {
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
                .to_vec()
        };
        if result.is_err() {
            let text = errors.as_ref().map(bytes).unwrap_or_default();
            panic!("{entry}: {}", String::from_utf8_lossy(&text));
        }
        let code = code.expect("no shader code");
        fs::write(out.join(format!("{entry}.cso")), bytes(&code)).unwrap();
    }
}
