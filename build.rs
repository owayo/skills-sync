fn main() {
    // The translation macro reads the catalogs during compilation.
    println!("cargo:rerun-if-changed=locales");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/app-icon.rc");
        println!("cargo:rerun-if-changed=assets/app-icon.ico");
        embed_resource::compile(
            "assets/app-icon.rc",
            embed_resource::ParamsIncludeDirs(["assets"]),
        )
        .manifest_required()
        .expect("Failed to embed the Windows app icon");
    }
}
