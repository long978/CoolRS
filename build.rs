fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=installer/coolrs.ico");
        println!("cargo:rerun-if-changed=installer/coolrs.rc");
        embed_resource::compile("installer/coolrs.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}
