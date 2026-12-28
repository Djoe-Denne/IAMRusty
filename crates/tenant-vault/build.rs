//! Register `cfg(kani)` for `tenant-vault` bounded model-checking harnesses.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(kani)");
    println!("cargo::rerun-if-changed=build.rs");
}
