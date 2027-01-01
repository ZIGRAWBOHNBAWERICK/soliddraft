//! Names the Catallax commit this crate is built against. `Cargo.toml` is the only place it is
//! written, so what the application reports cannot differ from what it was built with.

fn main() {
    println!("cargo::rerun-if-changed=Cargo.toml");
    let manifest = std::fs::read_to_string("Cargo.toml").expect("this crate's Cargo.toml");
    let mut pins: Vec<&str> = manifest
        .lines()
        .filter(|line| line.starts_with("catallax-"))
        .map(|line| line.split("rev = \"").nth(1).and_then(|rest| rest.split('"').next()).unwrap_or_default())
        .collect();
    pins.sort_unstable();
    pins.dedup();
    match pins[..] {
        [pin] if pin.len() == 40 && pin.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            println!("cargo::rustc-env=CATALLAX_REVISION={pin}");
        }
        _ => panic!("every catallax dependency in Cargo.toml must pin the same full commit: {pins:?}"),
    }
}
