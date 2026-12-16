fn main() {
    println!("cargo:rerun-if-changed=packaging/windows.rc");
    println!("cargo:rerun-if-changed=packaging/CrateZip.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let packaging = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging");
        embed_resource::compile(
            packaging.join("windows.rc"),
            embed_resource::ParamsIncludeDirs([&packaging]),
        )
        .manifest_optional()
        .expect("Embed the CrateZip Windows icon");
    }
}
