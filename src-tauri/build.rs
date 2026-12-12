use std::env;
use std::path::PathBuf;

fn compile_and_link_win7_thunk() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let thunk_dir = manifest_dir.join("..").join("crates").join("fluxa-common").join("c");
    let c_src = thunk_dir.join("win7_thunk.c");
    let asm_src = thunk_dir.join("win7_thunk_x86_iat.asm");

    println!("cargo:rerun-if-changed={}", c_src.display());
    println!("cargo:rerun-if-changed={}", asm_src.display());

    let mut c_build = cc::Build::new();
    c_build
        .file(&c_src)
        .static_crt(true)
        .warnings(false);
    for obj in c_build.compile_intermediates() {
        println!("cargo:rustc-link-arg={}", obj.display());
    }

    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86") {
        let mut asm_build = cc::Build::new();
        asm_build
            .file(&asm_src)
            .static_crt(true)
            .warnings(false);
        for obj in asm_build.compile_intermediates() {
            println!("cargo:rustc-link-arg={}", obj.display());
        }
    }

    if env::var("PROFILE").as_deref() == Ok("release") {
        println!("cargo:rustc-link-arg-bin=fluxa=/SUBSYSTEM:WINDOWS,6.01");
    } else {
        println!("cargo:rustc-link-arg-bin=fluxa=/SUBSYSTEM:CONSOLE,6.01");
    }
}

fn main() {
    compile_and_link_win7_thunk();
    // Disable Tauri's hybrid `static_vcruntime` override (`/NODEFAULTLIB:libucrt.lib /DEFAULTLIB:ucrt.lib`)
    // because `.cargo/config.toml` enables full `+crt-static` (static libcmt + libvcruntime + libucrt)
    // so Fluxa runs on clean Windows 7 SP1 without VC++ Redistributable or KB2999226 (UCRT).
    tauri_build::try_build(
        tauri_build::Attributes::new().windows_attributes(
            tauri_build::WindowsAttributes::new().static_vc_runtime(false),
        ),
    )
    .expect("failed to run tauri-build");
}
