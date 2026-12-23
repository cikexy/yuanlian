fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // cpal's macOS system-audio loopback uses CoreAudio process taps, which
        // only exist on macOS 14.2+. Weak-linking CoreAudio keeps the desktop
        // app launchable on older macOS versions; `audio.rs` checks the OS
        // version at runtime and simply skips audio sharing when unavailable.
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,CoreAudio");
    }
}
