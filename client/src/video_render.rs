//! NV12 -> RGB on the existing egui OpenGL context. Resources are created
//! and released only by the paint callback, never on a decoding worker.
use crate::native::Picture;
use eframe::{
    egui, egui_glow,
    glow::{self, HasContext},
};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

const VERT: &str = r#"#version 150
out vec2 uv;
void main(){
    vec2 p=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
    gl_Position=vec4(p*2.0-1.0,0.0,1.0);
    uv=vec2(p.x,1.0-p.y);
}"#;
const FRAG: &str = r#"#version 150
in vec2 uv;
uniform sampler2D y_tex;
uniform sampler2D uv_tex;
out vec4 color;
void main(){
    float y=(texture(y_tex,uv).r-16.0/255.0)*(255.0/219.0);
    vec2 c=(texture(uv_tex,uv).rg-vec2(128.0/255.0))*(255.0/224.0);
    color=vec4(y+1.5748*c.y,y-0.187324*c.x-0.468124*c.y,y+1.8556*c.x,1.0);
}"#;

#[cfg(all(windows, target_env = "msvc"))]
const SHARED_FRAG: &str = r#"#version 150
in vec2 uv;
uniform sampler2D y_tex;
out vec4 color;
void main(){color=vec4(texture(y_tex,uv).rgb,1.0);}
"#;

#[cfg(target_os = "macos")]
const SHARED_FRAG: &str = r#"#version 150
in vec2 uv;
uniform sampler2DRect y_tex;
uniform sampler2DRect uv_tex;
out vec4 color;
void main(){
    float y=(texture(y_tex,uv*vec2(textureSize(y_tex))).r-16.0/255.0)*(255.0/219.0);
    vec2 c=(texture(uv_tex,uv*vec2(textureSize(uv_tex))).rg-vec2(128.0/255.0))*(255.0/224.0);
    color=vec4(y+1.5748*c.y,y-0.187324*c.x-0.468124*c.y,y+1.8556*c.x,1.0);
}"#;

#[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
unsafe extern "C" {
    fn yl_gl_begin(
        link: *mut *mut std::ffi::c_void,
        frame: *mut std::ffi::c_void,
        y: u32,
        uv: u32,
        changed: i32,
    ) -> i32;
    fn yl_gl_end(link: *mut std::ffi::c_void);
    fn yl_gl_close(link: *mut std::ffi::c_void);
}

#[derive(Default)]
pub struct Renderer {
    pub picture: Option<Arc<Picture>>,
    state: Arc<Mutex<Option<Resources>>>,
    failed: Arc<AtomicBool>,
    shared: Arc<AtomicBool>,
}
impl Renderer {
    pub fn mode(&self) -> &'static str {
        if !self.available() {
            "RGB 兼容模式"
        } else if !self.shared.load(Ordering::Relaxed) {
            "GPU · NV12"
        } else if cfg!(target_os = "macos") {
            "GPU · IOSurface"
        } else {
            "GPU · D3D11 共享"
        }
    }
    pub fn allocated(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }
    pub fn available(&self) -> bool {
        #[cfg(windows)]
        if crate::windows_startup::compatible() { return false; }
        !self.failed.load(Ordering::Relaxed)
    }
    pub fn paint(&self, ui: &egui::Ui, rect: egui::Rect, closing: bool) {
        let frame = self.picture.clone();
        let state = self.state.clone();
        let failed = self.failed.clone();
        let shared = self.shared.clone();
        let callback = egui_glow::CallbackFn::new(move |_, painter| {
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            let gl = painter.gl();
            if let Some(ref frame) = frame {
                if state.is_none() && !failed.load(Ordering::Relaxed) {
                    match Resources::new(gl) {
                        Ok(r) => *state = Some(r),
                        Err(error) => {
                            eprintln!("[video] GPU display: {error}");
                            failed.store(true, Ordering::Relaxed);
                        }
                    }
                }
                if let Some(r) = state.as_mut() {
                    shared.store(r.draw(gl, frame), Ordering::Relaxed);
                }
            }
            if closing {
                if let Some(r) = state.take() {
                    r.destroy(gl);
                }
            }
        });
        ui.painter().add(egui::PaintCallback {
            rect,
            callback: Arc::new(callback),
        });
    }
}

struct Resources {
    program: glow::Program,
    vao: glow::VertexArray,
    planes: [glow::Texture; 2],
    size: (u32, u32),
    last: Weak<Picture>,
    #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
    link: usize,
    #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
    imported: Option<(glow::Program, [glow::Texture; 2])>,
    #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
    unsupported: bool,
}
impl Resources {
    fn program(gl: &glow::Context, fragment: &str) -> Result<glow::Program, String> {
        unsafe {
            let program = gl.create_program()?;
            for (ty, src) in [
                (glow::VERTEX_SHADER, VERT),
                (glow::FRAGMENT_SHADER, fragment),
            ] {
                let shader = gl.create_shader(ty)?;
                gl.shader_source(shader, src);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let msg = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    gl.delete_program(program);
                    return Err(msg);
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                let msg = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(msg);
            }
            gl.use_program(Some(program));
            for (i, name) in ["y_tex", "uv_tex"].iter().enumerate() {
                gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), i as i32);
            }
            Ok(program)
        }
    }
    fn new(gl: &glow::Context) -> Result<Self, String> {
        unsafe {
            Ok(Self {
                program: Self::program(gl, FRAG)?,
                vao: gl.create_vertex_array()?,
                planes: [gl.create_texture()?, gl.create_texture()?],
                size: (0, 0),
                last: Weak::new(),
                #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
                link: 0,
                #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
                imported: None,
                #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
                unsupported: false,
            })
        }
    }
    #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
    fn draw_surface(
        &mut self,
        gl: &glow::Context,
        surface: &crate::native::Surface,
        changed: bool,
    ) -> Result<(), String> {
        unsafe {
            if self.imported.is_none() {
                let program = Self::program(gl, SHARED_FRAG)?;
                self.imported = Some((program, [gl.create_texture()?, gl.create_texture()?]));
            }
            let (program, textures) = self.imported.unwrap();
            let mut link = self.link as *mut std::ffi::c_void;
            let ok = yl_gl_begin(
                &mut link,
                surface.0,
                textures[0].0.get(),
                textures[1].0.get(),
                changed.into(),
            );
            self.link = link as usize;
            if ok == 0 {
                return Err("native surface import unavailable".into());
            }
            let target = if cfg!(target_os = "macos") {
                glow::TEXTURE_RECTANGLE
            } else {
                glow::TEXTURE_2D
            };
            gl.use_program(Some(program));
            gl.bind_vertex_array(Some(self.vao));
            let count = if cfg!(target_os = "macos") { 2 } else { 1 };
            for (i, tex) in textures.iter().take(count).enumerate() {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(target, Some(*tex));
                for param in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(target, param, glow::LINEAR as i32);
                }
                for param in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                    gl.tex_parameter_i32(target, param, glow::CLAMP_TO_EDGE as i32);
                }
            }
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            for i in (0..count).rev() {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(target, None);
            }
            yl_gl_end(link);
        }
        Ok(())
    }
    fn draw(&mut self, gl: &glow::Context, frame: &Arc<Picture>) -> bool {
        let (w, h) = (frame.w, frame.h);
        let upload = self.last.as_ptr() != Arc::as_ptr(frame);
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        if !self.unsupported
            && let Some(surface) = &frame.nv12.surface
        {
            match self.draw_surface(gl, surface, upload) {
                Ok(()) => {
                    self.last = Arc::downgrade(frame);
                    return true;
                }
                Err(err) => {
                    eprintln!("[video] {err}, using NV12 upload");
                    self.unsupported = true;
                    self.close_import(gl);
                }
            }
        }
        let (y, uv) = frame.nv12.split_at((w * h) as usize);
        unsafe {
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            for (i, (data, fmt, internal, width, height)) in [
                (y, glow::RED, glow::R8, w as i32, h as i32),
                (uv, glow::RG, glow::RG8, w as i32 / 2, h as i32 / 2),
            ]
            .into_iter()
            .enumerate()
            {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.planes[i]));
                let pixels = glow::PixelUnpackData::Slice(Some(data));
                if self.size != (w, h) {
                    for param in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, param, glow::LINEAR as i32);
                    }
                    for param in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, param, glow::CLAMP_TO_EDGE as i32);
                    }
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        internal as i32,
                        width,
                        height,
                        0,
                        fmt,
                        glow::UNSIGNED_BYTE,
                        pixels,
                    );
                } else if upload {
                    gl.tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        0,
                        0,
                        width,
                        height,
                        fmt,
                        glow::UNSIGNED_BYTE,
                        pixels,
                    );
                }
            }
            self.size = (w, h);
            self.last = Arc::downgrade(frame);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            gl.active_texture(glow::TEXTURE0);
        }
        false
    }
    fn close_import(&mut self, _gl: &glow::Context) {
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        unsafe {
            yl_gl_close(self.link as *mut std::ffi::c_void);
            self.link = 0;
            if let Some((program, textures)) = self.imported.take() {
                _gl.delete_program(program);
                for tex in textures {
                    _gl.delete_texture(tex);
                }
            }
        }
    }
    fn destroy(mut self, gl: &glow::Context) {
        self.close_import(gl);
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_program(self.program);
            for t in self.planes {
                gl.delete_texture(t);
            }
        }
    }
}

// Fallback for drivers without GLSL 1.50.
pub fn rgb(frame: &Picture) -> egui::ColorImage {
    let (w, h) = (frame.w as usize, frame.h as usize);
    let (ys, uv) = frame.nv12.split_at(w * h);
    let mut image = egui::ColorImage::new([w, h], egui::Color32::BLACK);
    for (i, pixel) in image.pixels.iter_mut().enumerate() {
        let j = (i / w / 2) * w + (i % w & !1);
        let y = 298 * (ys[i] as i32 - 16);
        let u = uv[j] as i32 - 128;
        let v = uv[j + 1] as i32 - 128;
        let color = |c: i32| ((y + c + 128) >> 8).clamp(0, 255) as u8;
        *pixel = egui::Color32::from_rgb(color(459 * v), color(-55 * u - 136 * v), color(541 * u));
    }
    image
}
