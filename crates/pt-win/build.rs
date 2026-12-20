//! Compiles the dialogs, the icon and the application manifest into the executable.

fn main() {
    println!("cargo::rerun-if-changed=res");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("res/procrastitracker.rc", embed_resource::NONE)
            .manifest_required()
            .expect("compiling res/procrastitracker.rc (needs the Windows SDK's rc.exe)");
    }
}
