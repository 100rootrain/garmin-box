//! build/build-runtime.ps1이 만든 Python 런타임 묶음이 있으면 실행 파일에 넣는다 (src/install.rs `payload`).
//! 없으면 `cfg(payload)`가 꺼지고, 앱은 "이 빌드에는 Python 번들이 없습니다"로 멈춘다.
use std::path::PathBuf;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(payload)");
    let out = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../build/out");
    let (archive, sha) = (out.join("payload.tar.gz"), out.join("payload.sha256"));
    println!("cargo:rerun-if-changed={}", archive.display());
    println!("cargo:rerun-if-changed={}", sha.display());
    if archive.is_file() && sha.is_file() {
        println!("cargo:rustc-cfg=payload");
        println!(
            "cargo:rustc-env=GARMIN_BOX_PAYLOAD={}",
            archive.canonicalize().unwrap().display()
        );
        println!(
            "cargo:rustc-env=GARMIN_BOX_PAYLOAD_SHA={}",
            sha.canonicalize().unwrap().display()
        );
    }
}
