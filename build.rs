use std::env;
use std::path::PathBuf;
use std::process::Command;

fn compile_rc_msvc(rc_path: &str, out_res: &PathBuf) -> bool {
    for tool in ["rc.exe", "llvm-rc"] {
        if let Ok(status) = Command::new(tool)
            .args(["/nologo", "/fo"])
            .arg(out_res)
            .arg(rc_path)
            .status()
        {
            if status.success() {
                return true;
            }
        }
    }
    false
}

fn compile_rc_gnu(rc_path: &str, out_obj: &PathBuf) -> bool {
    Command::new("windres")
        .args(["-I", ".", rc_path, "-O", "coff", "-o"])
        .arg(out_obj)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed=assets/gantry-system.rc");
    println!("cargo:rerun-if-changed=assets/gantry-system.ico");
    println!("cargo:rerun-if-changed=assets/gantry-system-tray.ico");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "msvc" {
        let res = out_dir.join("gantry-system.res");
        if compile_rc_msvc("assets/gantry-system.rc", &res) {
            println!(
                "cargo:rustc-link-arg-bin=gantry-system-edition={}",
                res.display()
            );
        } else {
            println!("cargo:warning=Neither rc.exe nor llvm-rc succeeded; binary will build without embedded icon/version resources.");
        }
    } else {
        let obj = out_dir.join("gantry_system_res.o");
        if compile_rc_gnu("assets/gantry-system.rc", &obj) {
            println!(
                "cargo:rustc-link-arg-bin=gantry-system-edition={}",
                obj.display()
            );
        } else {
            println!("cargo:warning=windres failed; binary will build without embedded icon/version resources.");
        }
    }
}
