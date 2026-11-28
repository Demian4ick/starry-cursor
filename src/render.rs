use crate::engine::Instance;
use anyhow::{Result, bail, ensure};
use glow::HasContext;
use std::{
    ffi::{CString, c_void},
    ptr,
    rc::Rc,
};
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};
use wayland_egl::WlEglSurface;

type Handle = *mut c_void;
#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetDisplay(native: Handle) -> Handle;
    fn eglInitialize(display: Handle, major: *mut i32, minor: *mut i32) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(
        display: Handle,
        attrs: *const i32,
        config: *mut Handle,
        size: i32,
        count: *mut i32,
    ) -> u32;
    fn eglCreateContext(
        display: Handle,
        config: Handle,
        share: Handle,
        attrs: *const i32,
    ) -> Handle;
    fn eglCreateWindowSurface(
        display: Handle,
        config: Handle,
        native: Handle,
        attrs: *const i32,
    ) -> Handle;
    fn eglMakeCurrent(display: Handle, draw: Handle, read: Handle, context: Handle) -> u32;
    fn eglSwapBuffers(display: Handle, surface: Handle) -> u32;
    fn eglSwapInterval(display: Handle, interval: i32) -> u32;
    fn eglDestroySurface(display: Handle, surface: Handle) -> u32;
    fn eglDestroyContext(display: Handle, context: Handle) -> u32;
    fn eglTerminate(display: Handle) -> u32;
    fn eglGetError() -> u32;
    fn eglGetProcAddress(name: *const i8) -> *const c_void;
}

pub struct Egl {
    display: Handle,
    config: Handle,
    context: Handle,
}
impl Egl {
    pub fn new(connection: &Connection) -> Result<Rc<Self>> {
        // The system backend shares its wl_display with libwayland-egl.
        unsafe {
            let display = eglGetDisplay(connection.backend().display_ptr() as Handle);
            ensure!(!display.is_null(), "eglGetDisplay failed");
            ensure!(
                eglInitialize(display, ptr::null_mut(), ptr::null_mut()) != 0,
                "eglInitialize: {:#x}",
                eglGetError()
            );
            let result = (|| -> Result<Self> {
                ensure!(eglBindAPI(0x30A0) != 0, "EGL cannot bind OpenGL ES");
                let attrs = [
                    0x3033, 4, 0x3040, 0x40, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, 0x3025, 0,
                    0x3026, 0, 0x3038,
                ];
                let mut config = ptr::null_mut();
                let mut count = 0;
                ensure!(
                    eglChooseConfig(display, attrs.as_ptr(), &mut config, 1, &mut count) != 0
                        && count > 0,
                    "No RGBA OpenGL ES 3 EGL config"
                );
                let context = eglCreateContext(
                    display,
                    config,
                    ptr::null_mut(),
                    [0x3098, 3, 0x3038].as_ptr(),
                );
                ensure!(!context.is_null(), "eglCreateContext: {:#x}", eglGetError());
                Ok(Self {
                    display,
                    config,
                    context,
                })
            })();
            match result {
                Ok(v) => Ok(Rc::new(v)),
                Err(e) => {
                    eglTerminate(display);
                    Err(e)
                }
            }
        }
    }
}
impl Drop for Egl {
    fn drop(&mut self) {
        unsafe {
            eglMakeCurrent(
                self.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            eglDestroyContext(self.display, self.context);
            eglTerminate(self.display);
        }
    }
}

pub struct Window {
    egl: Rc<Egl>,
    handle: Handle,
    native: WlEglSurface,
    width: i32,
    height: i32,
}
impl Window {
    pub fn new(egl: Rc<Egl>, surface: &WlSurface, width: i32, height: i32) -> Result<Self> {
        let native = WlEglSurface::new(surface.id(), width, height)?;
        let handle = unsafe {
            eglCreateWindowSurface(
                egl.display,
                egl.config,
                native.ptr() as Handle,
                [0x3038].as_ptr(),
            )
        };
        ensure!(!handle.is_null(), "eglCreateWindowSurface: {:#x}", unsafe {
            eglGetError()
        });
        Ok(Self {
            egl,
            handle,
            native,
            width,
            height,
        })
    }
    pub fn resize(&mut self, width: i32, height: i32) {
        if self.width != width || self.height != height {
            self.native.resize(width, height, 0, 0);
            self.width = width;
            self.height = height;
        }
    }
    fn current(&self) -> Result<()> {
        unsafe {
            ensure!(
                eglMakeCurrent(self.egl.display, self.handle, self.handle, self.egl.context) != 0,
                "eglMakeCurrent: {:#x}",
                eglGetError()
            );
            // wl_surface.frame + poll pace frames. Never block other outputs on swap.
            eglSwapInterval(self.egl.display, 0);
        }
        Ok(())
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            // Destroy immediately, before wl_egl_window / wl_surface disappear.
            eglMakeCurrent(
                self.egl.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            eglDestroySurface(self.egl.display, self.handle);
        }
    }
}

pub struct Renderer {
    gl: glow::Context,
    program: glow::Program,
    vao: glow::VertexArray,
    buffer: glow::Buffer,
    capacity: usize,
    origin: glow::UniformLocation,
    logical: glow::UniformLocation,
    glow: glow::UniformLocation,
}
impl Renderer {
    pub fn new(window: &Window) -> Result<Self> {
        window.current()?;
        unsafe {
            let gl = glow::Context::from_loader_function(|s| {
                eglGetProcAddress(CString::new(s).unwrap().as_ptr())
            });
            eprintln!(
                "GPU: {} / {}",
                gl.get_parameter_string(glow::RENDERER),
                gl.get_parameter_string(glow::VERSION)
            );
            let program = gl.create_program().map_err(anyhow::Error::msg)?;
            for (kind, source) in [
                (glow::VERTEX_SHADER, include_str!("shaders/particles.vert")),
                (
                    glow::FRAGMENT_SHADER,
                    include_str!("shaders/particles.frag"),
                ),
            ] {
                let shader = gl.create_shader(kind).map_err(anyhow::Error::msg)?;
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let error = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    bail!("Shader compile: {error}");
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            ensure!(
                gl.get_program_link_status(program),
                "Shader link: {}",
                gl.get_program_info_log(program)
            );
            let vao = gl.create_vertex_array().map_err(anyhow::Error::msg)?;
            gl.bind_vertex_array(Some(vao));
            let buffer = gl.create_buffer().map_err(anyhow::Error::msg)?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            for (location, size, offset) in [(0, 2, 0), (1, 2, 8), (2, 4, 16), (3, 4, 32)] {
                gl.enable_vertex_attrib_array(location);
                gl.vertex_attrib_pointer_f32(location, size, glow::FLOAT, false, 48, offset);
                gl.vertex_attrib_divisor(location, 1);
            }
            let origin = gl.get_uniform_location(program, "u_origin").unwrap();
            let logical = gl.get_uniform_location(program, "u_logical").unwrap();
            let glow = gl.get_uniform_location(program, "u_glow").unwrap();
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            Ok(Self {
                gl,
                program,
                vao,
                buffer,
                capacity: 0,
                origin,
                logical,
                glow,
            })
        }
    }
    pub fn draw(
        &mut self,
        window: &Window,
        instances: &[Instance],
        origin: [f32; 2],
        logical: [f32; 2],
        glow: f32,
    ) -> Result<()> {
        window.current()?;
        unsafe {
            let gl = &self.gl;
            gl.viewport(0, 0, window.width, window.height);
            gl.clear_color(0., 0., 0., 0.);
            gl.clear(glow::COLOR_BUFFER_BIT);
            if !instances.is_empty() {
                gl.use_program(Some(self.program));
                gl.bind_vertex_array(Some(self.vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buffer));
                let bytes = std::slice::from_raw_parts(
                    instances.as_ptr().cast::<u8>(),
                    std::mem::size_of_val(instances),
                );
                if bytes.len() > self.capacity {
                    self.capacity = bytes.len().next_power_of_two();
                    gl.buffer_data_size(
                        glow::ARRAY_BUFFER,
                        self.capacity as i32,
                        glow::DYNAMIC_DRAW,
                    );
                }
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
                gl.uniform_2_f32(Some(&self.origin), origin[0], origin[1]);
                gl.uniform_2_f32(Some(&self.logical), logical[0], logical[1]);
                gl.uniform_1_f32(Some(&self.glow), glow);
                gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, instances.len() as i32);
            }
            ensure!(
                eglSwapBuffers(window.egl.display, window.handle) != 0,
                "eglSwapBuffers: {:#x}",
                eglGetError()
            );
        }
        Ok(())
    }
}
