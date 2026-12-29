//! CPU rasterization of egui's premultiplied sRGBA triangle meshes.
use egui::{
    Color32, ColorImage, ImageData, TextureId,
    epaint::{ClippedPrimitive, Primitive, Vertex},
};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Painter {
    atlas: HashMap<TextureId, ColorImage>,
    pub pixels: Vec<u32>,
}

impl Painter {
    pub fn paint(
        &mut self,
        w: usize,
        h: usize,
        scale: f32,
        delta: egui::TexturesDelta,
        shapes: Vec<ClippedPrimitive>,
    ) {
        for (id, patch) in delta.set {
            let image = match patch.image {
                ImageData::Color(im) => im,
                ImageData::Font(im) => std::sync::Arc::new(ColorImage {
                    size: im.size,
                    pixels: im.srgba_pixels(None).collect(),
                }),
            };
            if let Some([x, y]) = patch.pos {
                if let Some(old) = self.atlas.get_mut(&id) {
                    let stride = old.width();
                    for (r, row) in image.pixels.chunks(image.width()).enumerate() {
                        let start = (y + r) * stride + x;
                        old.pixels[start..start + row.len()].copy_from_slice(row);
                    }
                }
            } else {
                self.atlas
                    .insert(id, std::sync::Arc::unwrap_or_clone(image));
            }
        }
        self.pixels.clear();
        self.pixels.resize(w * h, 0xff_ffffff);
        for item in shapes {
            let Primitive::Mesh(mesh) = item.primitive else {
                continue;
            };
            let Some(texture) = self.atlas.get(&mesh.texture_id) else {
                continue;
            };
            let clip = (item.clip_rect * scale).intersect(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w as f32, h as f32),
            ));
            if !clip.is_positive() {
                continue;
            }
            for tri in mesh.indices.chunks_exact(3) {
                let vertices = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices[i as usize]);
                triangle(&mut self.pixels, w, clip, scale, texture, vertices);
            }
        }
        for id in delta.free {
            self.atlas.remove(&id);
        }
    }
}

fn triangle(
    buf: &mut [u32],
    stride: usize,
    clip: egui::Rect,
    scale: f32,
    tex: &ColorImage,
    mut verts: [Vertex; 3],
) {
    for v in &mut verts {
        v.pos = v.pos * scale;
    }
    let [a, b, c] = verts.map(|v| v.pos);
    let bounds = egui::Rect::from_min_max(a.min(b).min(c), a.max(b).max(c)).intersect(clip);
    if !bounds.is_positive() {
        return;
    }
    let area = (b - a).rot90().dot(c - a);
    if area.abs() < 1e-5 {
        return;
    }
    let flat = verts.iter().all(|v| v.color == verts[0].color);
    let white = verts.iter().all(|v| v.uv == egui::epaint::WHITE_UV);
    let edges = [(b, c), (c, a), (a, b)].map(|(p, q)| {
        let d = (q - p).rot90() / area;
        (p, d, d.y > 0. || (d.y == 0. && d.x > 0.))
    });
    for y in bounds.min.y.round() as usize..bounds.max.y.round() as usize {
        let row = &mut buf[y * stride..(y + 1) * stride];
        for x in bounds.min.x.round() as usize..bounds.max.x.round() as usize {
            let pos = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
            let mut weights = [0.; 3];
            let mut inside = true;
            for (i, &(p, d, inclusive)) in edges.iter().enumerate() {
                let t = (pos - p).dot(d);
                if t < 0. || (t == 0. && !inclusive) {
                    inside = false;
                    break;
                }
                weights[i] = t;
            }
            if !inside {
                continue;
            }
            let [u, v, z] = weights;
            let mut color = verts[0].color.to_array();
            if !flat {
                for (i, k) in color.iter_mut().enumerate() {
                    *k = (u * verts[0].color[i] as f32
                        + v * verts[1].color[i] as f32
                        + z * verts[2].color[i] as f32
                        + 0.5) as u8;
                }
            }
            if !white {
                let uv = verts[0].uv.to_vec2() * u
                    + verts[1].uv.to_vec2() * v
                    + verts[2].uv.to_vec2() * z;
                let tx = ((uv.x * tex.width() as f32) as usize).min(tex.width() - 1);
                let ty = ((uv.y * tex.height() as f32) as usize).min(tex.height() - 1);
                let sample = tex.pixels[ty * tex.width() + tx];
                if sample != Color32::WHITE {
                    for (i, k) in color.iter_mut().enumerate() {
                        *k = ((*k as u16 * sample[i] as u16 + 127) / 255) as u8;
                    }
                }
            }
            let [r, g, b, a] = color;
            if a == 255 {
                row[x] = u32::from_le_bytes([b, g, r, 255]);
            } else {
                let bg = row[x].to_le_bytes();
                let blend = |d: u8, s: u8| {
                    s.saturating_add(((d as u16 * (255 - a as u16) + 127) / 255) as u8)
                };
                row[x] =
                    u32::from_le_bytes([blend(bg[0], b), blend(bg[1], g), blend(bg[2], r), 255]);
            }
        }
    }
}

#[test]
fn clip_and_blend_both_halves_of_rect() {
    let mut bg = vec![u32::MAX; 16];
    let color = Color32::from_black_alpha(128);
    let mut mesh = egui::Mesh::default();
    let rect = egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(4., 4.));
    mesh.add_colored_rect(rect, color);
    for t in mesh.indices.chunks_exact(3) {
        triangle(
            &mut bg,
            4,
            rect.shrink(1.),
            1.,
            &ColorImage::new([1, 1], Color32::WHITE),
            [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize]),
        );
    }
    assert_eq!(bg.iter().filter(|p| **p == 0xff7f7f7f).count(), 4);
    assert_eq!(bg.iter().filter(|p| **p == u32::MAX).count(), 12);
}
