fn main() {
    println!("cargo:rerun-if-changed=assets/windows/saveui.rc");
    println!("cargo:rerun-if-changed=assets/icon/icon.ico");
    // Embed the icon into the Windows executable (rc.exe on MSVC, windres
    // on GNU toolchains). Other platforms load the icon at run time.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/windows/saveui.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed the Windows icon resource");
    }
}
