use std::{env, fs, path::PathBuf};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Windows PE binaries default to a 1 MiB main-thread stack (vs 8 MiB on Linux/macOS),
        // which overflows in debug builds when constructing the large Clap CLI command tree.
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        } else {
            println!("cargo:rustc-link-arg-bins=-Wl,--stack,8388608");
        }
    }

    println!("cargo:rerun-if-changed=../web/dist");
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let dist_dir = manifest_dir.join("../web/dist");
    if !dist_dir.exists() {
        let _ = fs::create_dir_all(&dist_dir);
        let fallback = dist_dir.join("index.html");
        if !fallback.exists() {
            let _ = fs::write(
                fallback,
                "<!doctype html><html><head><meta charset=\"utf-8\"><title>Model-Maven WebUI</title></head><body><p>WebUI assets were not built yet. Run <code>npm --prefix web run build</code>.</p></body></html>\n",
            );
        }
    }
}
