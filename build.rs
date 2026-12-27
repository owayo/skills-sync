fn main() {
    // 翻訳マクロはコンパイル時に言語ファイルを読み込む。
    println!("cargo:rerun-if-changed=locales");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/app-icon.rc");
        println!("cargo:rerun-if-changed=assets/app-icon.ico");
        embed_resource::compile(
            "assets/app-icon.rc",
            embed_resource::ParamsMacrosAndIncludeDirs(
                [
                    format!(
                        "APP_VERSION={},0",
                        env!("CARGO_PKG_VERSION").replace('.', ",")
                    ),
                    format!("APP_VERSION_TEXT=\"{}\"", env!("CARGO_PKG_VERSION")),
                ],
                ["assets"],
            ),
        )
        .manifest_required()
        .expect("Failed to embed the Windows app icon");
    }
}
