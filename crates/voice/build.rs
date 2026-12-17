//! Gives the linker a Vulkan library with nothing in it.
//!
//! The speech engine names Vulkan's loader as a library to link with. The four functions it would take
//! from it are the crate's own (`src/hear/vulkan.rs`), which look for the loader when they are called. Linked
//! with the real one, the app would not start on a computer that has no Vulkan.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let (name, members) = match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => return,
        Ok("windows") => ("vulkan-1.lib", windows_members()),
        _ => ("libvulkan.a", Vec::new()),
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let archive = [b"!<arch>\n".to_vec(), members].concat();
    std::fs::write(out.join(name), archive).expect("OUT_DIR can be written to");
    println!("cargo:rustc-link-search=native={}", out.display());
}

/// What Microsoft's linker wants to see before it takes a file for a library: a list of its symbols, which
/// is empty, and one object, which has no code, no data and no symbols.
fn windows_members() -> Vec<u8> {
    let machine: u16 = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => 0xAA64,
        _ => 0x8664,
    };
    let mut object = vec![0; 20];
    object[..2].copy_from_slice(&machine.to_le_bytes());
    let member = |name: &str, body: &[u8]| {
        let length = body.len();
        let head = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{length:<10}`\n", 0, "", "", 0);
        [head.as_bytes(), body].concat()
    };
    [member("/", &[0; 4]), member("empty.obj/", &object)].concat()
}
