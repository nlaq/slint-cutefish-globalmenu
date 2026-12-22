use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=protocols/cutefish-main-menu-v1.xml");
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    wayland_scanner::build::generate_code(
        "protocols/cutefish-main-menu-v1.xml",
        out_dir.join("cutefish-main-menu-v1_client_api.rs"),
        wayland_scanner::build::Side::Client,
    );
}
