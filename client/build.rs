fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
        // cpal's macOS system-audio loopback uses CoreAudio process taps, which
        // only exist on macOS 14.2+. Weak-linking CoreAudio keeps the desktop
        // app launchable on older macOS versions; `audio.rs` checks the OS
        // version at runtime and simply skips audio sharing when unavailable.
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,CoreAudio");
    }
    if target_os == "windows" {
        // Embed the application icon and version information into the .exe so
        // Explorer, shortcuts and the taskbar show "远联 YuanLian" instead of
        // a generic console icon. Built for every Windows build (including the
        // MinGW cross build), using the same assets as the installer.
        println!("cargo:rerun-if-changed=assets/AppIcon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/AppIcon.ico");
        res.set("ProductName", "YuanLian");
        res.set("FileDescription", "YuanLian Remote Desktop");
        res.set("CompanyName", "YuanLian");
        res.set("InternalName", "yuanlian");
        res.set("OriginalFilename", "yuanlian.exe");
        res.set("LegalCopyright", "Copyright (c) YuanLian");
        if let Err(error) = res.compile() {
            panic!("failed to compile Windows resources (AppIcon.ico): {error}");
        }
    }
}
