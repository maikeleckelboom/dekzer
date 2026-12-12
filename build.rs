fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/dekzer.rc");
        println!("cargo:rerun-if-changed=assets/brand/luminous-graphite.ico");
        println!("cargo:rerun-if-changed=assets/dekzer.manifest");
        embed_resource::compile_for_everything("assets/dekzer.rc", embed_resource::NONE)
            .manifest_required()
            .expect("Windows application resources");
        compile_shaders();
    }
    // GPUI lays out, prepaints and paints the element tree recursively on the
    // main thread. A docked editor inside nested splits exceeds the 1 MiB MSVC
    // default in development builds, so reserve 8 MiB.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:{}", 8 * 1024 * 1024);
    }
}

/// Compiles the Stereo Field's HLSL with the system FXC compiler
/// (`D3DCompile`, shader model 5.0, strict, optimization level 3). The
/// bytecode is embedded; nothing compiles at run time.
#[cfg(windows)]
fn compile_shaders() {
    use std::{env, fs, path::PathBuf, slice};
    use windows::{
        Win32::Graphics::Direct3D::Fxc::{
            D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile,
        },
        core::PCSTR,
    };
    const SOURCE: &str = "src/workspace/panels/instruments/plot/stereo_field.hlsl";
    println!("cargo:rerun-if-changed={SOURCE}");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo shader output directory"));
    let source = fs::read(SOURCE).expect("read Stereo Field shaders");
    for (entry, target) in [
        ("deposit_vertex", "vs_5_0"),
        ("screen_vertex", "vs_5_0"),
        ("deposit_pixel", "ps_5_0"),
        ("renormalize_pixel", "ps_5_0"),
        ("prefilter_pixel", "ps_5_0"),
        ("resample_pixel", "ps_5_0"),
        ("composite_pixel", "ps_5_0"),
    ] {
        let (entry_c, target_c) = (format!("{entry}\0"), format!("{target}\0"));
        let mut code = None;
        let mut errors = None;
        // SAFETY: the source and the NUL-terminated names outlive compilation;
        // the output blobs own their bytecode and diagnostics.
        unsafe {
            if let Err(error) = D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None,
                PCSTR(entry_c.as_ptr()),
                PCSTR(target_c.as_ptr()),
                D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
                0,
                &mut code,
                Some(&mut errors),
            ) {
                let detail = errors.as_ref().map(|blob| {
                    String::from_utf8_lossy(slice::from_raw_parts(
                        blob.GetBufferPointer().cast(),
                        blob.GetBufferSize(),
                    ))
                });
                panic!(
                    "compile {entry}: {error} {}",
                    detail.as_deref().unwrap_or_default()
                );
            }
            let code = code.expect("D3DCompile returned no bytecode");
            fs::write(
                output.join(format!("stereo_field.{entry}.cso")),
                slice::from_raw_parts(code.GetBufferPointer().cast(), code.GetBufferSize()),
            )
            .expect("store Stereo Field shader bytecode");
        }
    }
}
