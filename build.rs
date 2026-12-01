fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/dekzer.rc");
        println!("cargo:rerun-if-changed=assets/brand/dekzer.ico");
        embed_resource::compile("assets/dekzer.rc", embed_resource::NONE)
            .manifest_required()
            .expect("Windows application resources");
    }
}
