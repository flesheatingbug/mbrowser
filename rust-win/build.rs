// The program icon (Explorer, taskbar, Alt+Tab) on Windows.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let _ = embed_resource::compile("mbrowser.rc", embed_resource::NONE);
    }
    println!("cargo:rerun-if-changed=mbrowser.rc");
    println!("cargo:rerun-if-env-changed=MB_BUILD");
}
