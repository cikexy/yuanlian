fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
        println!("cargo:rerun-if-changed=src/macos_video.m");
        println!("cargo:rerun-if-changed=src/macos_tray.m");
        for framework in [
            "VideoToolbox",
            "CoreVideo",
            "CoreMedia",
            "CoreGraphics",
            "Foundation",
            "OpenGL",
            "IOSurface",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
        cc::Build::new()
            .file("src/macos_tray.m")
            .file("src/macos_video.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("yuanlian_tray");
        println!("cargo:rustc-link-lib=framework=AppKit");
        // cpal's macOS system-audio loopback uses CoreAudio process taps, which
        // only exist on macOS 14.2+. Weak-linking CoreAudio keeps the desktop
        // app launchable on older macOS versions; `audio.rs` checks the OS
        // version at runtime and simply skips audio sharing when unavailable.
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,CoreAudio");
    }
    if target_os == "windows" {
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rerun-if-changed=src/windows_video.cpp");
            println!("cargo:rerun-if-changed=src/windows_gl.h");
            println!("cargo:rerun-if-changed=src/windows_nvdec.h");
            println!("cargo:rerun-if-changed=vendor/nv-codec-headers");
            println!("cargo:rerun-if-changed=vendor/nv-codec-headers/nvEncodeAPI.h");
            cc::Build::new()
                .cpp(true)
                .flag("/std:c++17")
                .flag("/EHsc")
                .file("src/windows_video.cpp")
                .compile("yuanlian_video");
            for lib in [
                "d3d11",
                "opengl32",
                "dxgi",
                "dxguid",
                "mfuuid",
                "wmcodecdspuuid",
                "strmiids",
                "ole32",
                "oleaut32",
            ] {
                println!("cargo:rustc-link-lib={lib}");
            }
        }
        // Embed the application icon and version information into the .exe so
        // Explorer, shortcuts and the taskbar show "远联 YuanLian" instead of
        // a generic console icon. Built for every Windows build (including the
        // MinGW cross build), using the same assets as the installer.
        println!("cargo:rerun-if-changed=assets/AppIcon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/AppIcon.ico");
        res.set_language(0x0804);
        res.set("ProductName", "远联");
        res.set("FileDescription", "远联");
        res.set("CompanyName", "YuanLian");
        res.set("InternalName", "远联");
        res.set("OriginalFilename", "远联.exe");
        res.set("LegalCopyright", "Copyright (c) YuanLian");
        if let Err(error) = res.compile() {
            panic!("failed to compile Windows resources (AppIcon.ico): {error}");
        }
    }
}
