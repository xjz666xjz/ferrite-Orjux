use std::hash::{Hash, Hasher};
use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for f in ["memory.x", "device.x"] {
        fs::copy(f, out.join(f)).unwrap();
        println!("cargo:rerun-if-changed={f}");
    }
    println!("cargo:rustc-link-search={}", out.display());
    // 固件构建标识：源码或依赖变化时 build.rs 重跑，生成新的 32 位标识；写进重启记录，
    // 刷入新固件后旧的 fault 计数即使留在 .uninit 里也不会把新固件挡在停止状态。
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=../crates");
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .hash(&mut h);
    std::process::id().hash(&mut h);
    let mut tag = h.finish() as u32;
    if tag == 0 {
        tag = 0x4F52_4A58;
    }
    fs::write(out.join("build_tag.rs"), format!("pub const BUILD_TAG: u32 = 0x{tag:08X};\n")).unwrap();
}
