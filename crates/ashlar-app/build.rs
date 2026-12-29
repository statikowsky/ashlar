//! Puts the icon into the Windows program. On the other systems it does nothing.

use std::path::Path;

fn main() {
    let icon = Path::new("../../assets/icon");
    let rc = icon.join("Ashlar.rc");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", rc.display());
    println!(
        "cargo:rerun-if-changed={}",
        icon.join("Ashlar.ico").display()
    );
    let result = embed_resource::compile(&rc, embed_resource::ParamsIncludeDirs([icon]));
    // Another system can check the Windows code without a resource compiler.
    if cfg!(windows) {
        result.manifest_required().unwrap();
    } else {
        result.manifest_optional().unwrap();
    }
}
