fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/dekzer.rc");
        println!("cargo:rerun-if-changed=assets/brand/luminous-graphite.ico");
        println!("cargo:rerun-if-changed=assets/dekzer.manifest");
        embed_resource::compile_for_everything("assets/dekzer.rc", embed_resource::NONE)
            .manifest_required()
            .expect("Windows application resources");
    }
    // GPUI lays out, prepaints and paints the element tree recursively on the
    // main thread. A docked editor inside nested splits exceeds the 1 MiB MSVC
    // default in development builds, so reserve 8 MiB.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:{}", 8 * 1024 * 1024);
    }
}
