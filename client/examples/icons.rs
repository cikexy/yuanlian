//! Generate desktop resources from the 32-unit chain mark used by ui::brand_mark.
use image::{
    Rgba, RgbaImage,
    imageops::{FilterType, resize},
};
use std::{fs, io::Cursor, path::Path};

fn mark(x: f32, y: f32) -> Rgba<u8> {
    if (x.abs() - 8.).max(0.).hypot((y.abs() - 8.).max(0.)) > 8. {
        return Rgba([0; 4]);
    }
    let u = (x - y).abs() * std::f32::consts::FRAC_1_SQRT_2;
    let v = (x + y).abs() * std::f32::consts::FRAC_1_SQRT_2;
    let stroke = if u >= 7. {
        ((u - 7.).hypot(v) - 4.).abs()
    } else {
        (2. - u).max(0.).hypot(v - 4.)
    };
    if stroke.min((u - 5.).max(0.).hypot(v)) < 1.216 {
        Rgba([255; 4])
    } else {
        Rgba([13, 112, 246, 255])
    }
}

// Dock icons share a canvas, but their colored backgrounds have an inset.
// Keep this separate from the edge-to-edge Windows and status item artwork.
fn dock_icon(base: &RgbaImage, n: u32) -> RgbaImage {
    let inset = (n + 5) / 10;
    let side = n - 2 * inset;
    let mut canvas = RgbaImage::new(n, n);
    let logo = resize(base, side, side, FilterType::Lanczos3);
    image::imageops::replace(&mut canvas, &logo, inset.into(), inset.into());
    canvas
}

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let base = RgbaImage::from_fn(2048, 2048, |x, y| {
        mark((x as f32 + 0.5) / 64. - 16., (y as f32 + 0.5) / 64. - 16.)
    });
    let png = |n| {
        let mut bytes = Cursor::new(Vec::new());
        resize(&base, n, n, FilterType::Triangle)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    };
    fs::write(dir.join("icon-1024.png"), png(1024)).unwrap();
    fs::write(dir.join("window.png"), png(64)).unwrap();
    let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = Vec::new();
    for n in sizes {
        let bytes = png(n);
        let offset = 6 + 16 * sizes.len() + data.len();
        ico.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((bytes.len() as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        data.extend(bytes);
    }
    ico.extend(data);
    fs::write(dir.join("AppIcon.ico"), ico).unwrap();
    let mut icns = b"icns0000".to_vec();
    for (tag, n) in [
        ("icp4", 16),
        ("icp5", 32),
        ("icp6", 64),
        ("ic07", 128),
        ("ic08", 256),
        ("ic09", 512),
        ("ic10", 1024),
        ("ic11", 32),
        ("ic12", 64),
        ("ic13", 256),
        ("ic14", 512),
    ] {
        let mut bytes = Cursor::new(Vec::new());
        dock_icon(&base, n)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let bytes = bytes.into_inner();
        // eframe sets the Dock icon again on launch. Use the same PNG as Finder.
        if tag == "ic09" {
            fs::write(dir.join("dock.png"), &bytes).unwrap();
        }
        icns.extend(tag.as_bytes());
        icns.extend((bytes.len() as u32 + 8).to_be_bytes());
        icns.extend(bytes);
    }
    let len = icns.len() as u32;
    icns[4..8].copy_from_slice(&len.to_be_bytes());
    fs::write(dir.join("AppIcon.icns"), icns).unwrap();
}
