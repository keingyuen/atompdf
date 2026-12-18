use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where").arg("rc.exe").output() {
        if output.status.success() {
            if let Some(first) = String::from_utf8_lossy(&output.stdout).lines().next() {
                let p = PathBuf::from(first.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits_bin) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|d| d.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            let candidate = dir.join("x64").join("rc.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=third_party/pdfium/bin/pdfium.dll");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/atompdf.ico");
    println!("cargo:rerun-if-changed=assets/atompdf.rc");
    println!("cargo:rerun-if-changed=assets/brand_96.bgra");

    // Copy pdfium.dll next to the built executable (target/debug or target/release)
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let src_dll = manifest_dir.join("third_party").join("pdfium").join("bin").join("pdfium.dll");

    if src_dll.exists() {
        let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
        let target_dir = env::var("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| manifest_dir.join("target"));
        let profile_dir = target_dir.join(profile);
        let _ = fs::create_dir_all(&profile_dir);
        let dst_dll = profile_dir.join("pdfium.dll");
        let should_copy = match (fs::metadata(&src_dll), fs::metadata(&dst_dll)) {
            (Ok(s), Ok(d)) => s.len() != d.len(),
            (Ok(_), Err(_)) => true,
            _ => false,
        };
        if should_copy {
            let _ = fs::copy(&src_dll, &dst_dll);
        }
    }

    // Embed DPI-awareness & Windows 10/11 visual styles manifest via MSVC linker
    let manifest_path = manifest_dir.join("app.manifest");
    if manifest_path.exists() {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
    }

    // Compile and embed native multi-resolution Win32 application icon (IDI = 1)
    let rc_path = manifest_dir.join("assets").join("atompdf.rc");
    let ico_path = manifest_dir.join("assets").join("atompdf.ico");
    if rc_path.exists() && ico_path.exists() {
        if let Some(rc_exe) = find_rc_exe() {
            let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
            let res_path = out_dir.join("atompdf.res");
            let status = Command::new(&rc_exe)
                .arg("/nologo")
                .arg("/fo")
                .arg(&res_path)
                .arg(&rc_path)
                .status();
            if status.is_ok_and(|s| s.success()) && res_path.exists() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            } else {
                println!("cargo:warning=rc.exe failed to compile assets/atompdf.rc");
            }
        } else {
            println!("cargo:warning=Could not locate rc.exe to embed AtomPDF application icon");
        }
    }
}
