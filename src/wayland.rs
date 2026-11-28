use crate::{
    engine::Instance,
    metrics::{FrameToken, Metrics},
    render::{Egl, Renderer, Window},
};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, rc::Rc, time::Instant};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    protocol::{wl_callback, wl_compositor, wl_output, wl_region, wl_registry, wl_surface},
};
use wayland_protocols::{
    wp::{
        fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1},
        presentation_time::client::{wp_presentation, wp_presentation_feedback},
        viewporter::client::{wp_viewport, wp_viewporter},
    },
    xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1},
};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

struct Overlay {
    window: Option<Window>,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    viewport: wp_viewport::WpViewport,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    surface: wl_surface::WlSurface,
    size: [u32; 2],
    scale: f32,
    configured: bool,
    frame_pending: bool,
    dirty: bool,
    painted: bool,
}
impl Drop for Overlay {
    fn drop(&mut self) {
        self.window.take(); // Must precede wl_surface destruction.
        if let Some(f) = &self.fractional {
            f.destroy();
        }
        self.viewport.destroy();
        self.layer.destroy();
        self.surface.destroy();
    }
}
struct Output {
    closed: bool,
    output: wl_output::WlOutput,
    xdg: Option<zxdg_output_v1::ZxdgOutputV1>,
    overlay: Option<Overlay>,
    position: [i32; 2],
    logical: [i32; 2],
    scale: i32,
    name: String,
}
impl Drop for Output {
    fn drop(&mut self) {
        self.overlay.take();
        if let Some(xdg) = &self.xdg {
            xdg.destroy();
        }
        if self.output.version() >= 3 {
            self.output.release();
        }
    }
}

#[derive(Default)]
pub struct State {
    outputs: BTreeMap<u32, Output>,
    compositor: Option<wl_compositor::WlCompositor>,
    shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    xdg: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    presentation: Option<wp_presentation::WpPresentation>,
    pub frames: u64,
    pub metrics: Metrics,
}

pub struct Desktop {
    pub state: State,
    pub queue: EventQueue<State>,
    pub connection: Connection,
    renderer: Option<Renderer>,
    egl: Rc<Egl>,
    scratch: Vec<Instance>,
}
impl Desktop {
    pub fn new() -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let mut queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let mut state = State {
            metrics: Metrics::new(std::env::var("STARRY_METRICS").is_ok_and(|value| value == "1")),
            ..State::default()
        };
        queue.roundtrip(&mut state)?;
        ensure!(
            state.compositor.is_some()
                && state.shell.is_some()
                && state.xdg.is_some()
                && state.viewporter.is_some(),
            "Нужны wl_compositor, wlr-layer-shell, xdg-output и viewporter (поддерживаются Hyprland)"
        );
        state.sync_outputs(&queue.handle());
        queue.roundtrip(&mut state)?;
        let egl = Egl::new(&connection)?;
        Ok(Self {
            state,
            queue,
            connection,
            renderer: None,
            egl,
            scratch: Vec::with_capacity(10768),
        })
    }
    pub fn dispatch(&mut self) -> Result<()> {
        self.queue.dispatch_pending(&mut self.state)?;
        self.state.sync_outputs(&self.queue.handle());
        Ok(())
    }
    // Backpressure must never turn into either an exit or a busy loop.
    pub fn flush(&self) -> Result<bool> {
        match self.connection.flush() {
            Ok(()) => Ok(false),
            Err(wayland_client::backend::WaylandError::Io(e))
                if e.kind() == std::io::ErrorKind::WouldBlock =>
            {
                Ok(true)
            }
            Err(e) => Err(e.into()),
        }
    }
    pub fn output_count(&self) -> usize {
        self.state.outputs.len()
    }
    pub fn needs_redraw(&self) -> bool {
        self.state.outputs.values().any(|o| {
            o.overlay
                .as_ref()
                .is_some_and(|l| l.configured && !l.frame_pending && (l.dirty || l.painted))
        })
    }
    pub fn draw(&mut self, instances: &[Instance], glow: f32) -> Result<()> {
        let qh = self.queue.handle();
        for (id, output) in &mut self.state.outputs {
            let Some(l) = &mut output.overlay else {
                continue;
            };
            if !l.configured || l.frame_pending || output.logical[0] <= 0 {
                continue;
            }
            let logical = [l.size[0] as f32, l.size[1] as f32];
            let origin = [output.position[0] as f32, output.position[1] as f32];
            self.scratch.clear();
            for v in instances {
                // Rotation-independent conservative bounds also cover comet segments.
                let r = v.extent[0].hypot(v.extent[1]);
                if v.center[0] + r >= origin[0]
                    && v.center[0] - r <= origin[0] + logical[0]
                    && v.center[1] + r >= origin[1]
                    && v.center[1] - r <= origin[1] + logical[1]
                {
                    self.scratch.push(*v);
                }
            }
            if self.scratch.is_empty() && !l.painted && !l.dirty {
                continue;
            }
            let width = (logical[0] * l.scale).ceil().max(1.) as i32;
            let height = (logical[1] * l.scale).ceil().max(1.) as i32;
            l.viewport
                .set_destination(l.size[0] as i32, l.size[1] as i32);
            if let Some(w) = &mut l.window {
                w.resize(width, height);
            } else {
                l.window = Some(Window::new(self.egl.clone(), &l.surface, width, height)?);
            }
            let window = l.window.as_ref().unwrap();
            if self.renderer.is_none() {
                self.renderer = Some(Renderer::new(window)?);
            }
            l.surface.frame(&qh, *id);
            l.frame_pending = true;
            l.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            let measured = self.state.metrics.enabled.then(Instant::now);
            if let Some(presentation) = &self.state.presentation {
                presentation.feedback(
                    &l.surface,
                    &qh,
                    FrameToken {
                        output: *id,
                        epoch: self.state.metrics.epoch,
                    },
                );
            }
            self.renderer
                .as_mut()
                .unwrap()
                .draw(window, &self.scratch, origin, logical, glow)?;
            if let Some(started) = measured {
                let now = Instant::now();
                self.state.metrics.submitted(
                    *id,
                    now,
                    now.duration_since(started).as_secs_f64() * 1000.,
                );
            }
            l.dirty = false;
            l.painted = !self.scratch.is_empty();
            self.state.frames += 1;
        }
        self.flush()?;
        Ok(())
    }
}

impl State {
    fn sync_outputs(&mut self, qh: &QueueHandle<Self>) {
        let (Some(compositor), Some(shell), Some(xdg), Some(viewporter)) =
            (&self.compositor, &self.shell, &self.xdg, &self.viewporter)
        else {
            return;
        };
        for (id, o) in &mut self.outputs {
            if o.xdg.is_none() {
                o.xdg = Some(xdg.get_xdg_output(&o.output, qh, *id));
            }
            if o.overlay.is_none() && !o.closed {
                let surface = compositor.create_surface(qh, ());
                let region = compositor.create_region(qh, ());
                // Empty, not NULL: NULL would mean the whole window accepts input.
                surface.set_input_region(Some(&region));
                region.destroy();
                let layer = shell.get_layer_surface(
                    &surface,
                    Some(&o.output),
                    zwlr_layer_shell_v1::Layer::Overlay,
                    "starry-cursor".into(),
                    qh,
                    *id,
                );
                use zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity};
                layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
                layer.set_size(0, 0);
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                let viewport = viewporter.get_viewport(&surface, qh, ());
                let fractional = self
                    .fractional
                    .as_ref()
                    .map(|f| f.get_fractional_scale(&surface, qh, *id));
                surface.commit();
                o.overlay = Some(Overlay {
                    window: None,
                    layer,
                    viewport,
                    fractional,
                    surface,
                    size: [0, 0],
                    scale: o.scale as f32,
                    configured: false,
                    frame_pending: false,
                    dirty: true,
                    painted: false,
                });
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_compositor" => s.compositor = Some(registry.bind(name, version.min(6), q, ())),
                "zwlr_layer_shell_v1" => s.shell = Some(registry.bind(name, version.min(4), q, ())),
                "zxdg_output_manager_v1" => {
                    s.xdg = Some(registry.bind(name, version.min(3), q, ()))
                }
                "wp_viewporter" => s.viewporter = Some(registry.bind(name, 1, q, ())),
                "wp_fractional_scale_manager_v1" => {
                    s.fractional = Some(registry.bind(name, 1, q, ()))
                }
                "wp_presentation" if s.metrics.enabled => {
                    s.presentation = Some(registry.bind(name, version.min(2), q, ()));
                    s.metrics.presentation_supported = true;
                }
                "wl_output" => {
                    let output = registry.bind(name, version.min(4), q, name);
                    s.outputs.insert(
                        name,
                        Output {
                            closed: false,
                            output,
                            xdg: None,
                            overlay: None,
                            position: [0, 0],
                            logical: [0, 0],
                            scale: 1,
                            name: format!("output-{name}"),
                        },
                    );
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                s.outputs.remove(&name);
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        s: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(o) = s.outputs.get_mut(id) {
            match event {
                wl_output::Event::Scale { factor } => {
                    o.scale = factor.max(1);
                    if let Some(l) = &mut o.overlay
                        && l.fractional.is_none()
                    {
                        l.scale = o.scale as f32;
                        l.dirty = true;
                    }
                }
                wl_output::Event::Name { name } => o.name = name,
                _ => {}
            }
        }
    }
}
impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for State {
    fn event(
        s: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(o) = s.outputs.get_mut(id) {
            match event {
                zxdg_output_v1::Event::LogicalPosition { x, y } => o.position = [x, y],
                zxdg_output_v1::Event::LogicalSize { width, height } => o.logical = [width, height],
                zxdg_output_v1::Event::Name { name } => o.name = name,
                _ => {}
            }
            if let Some(l) = &mut o.overlay {
                l.dirty = true;
            }
        }
    }
}
impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, u32> for State {
    fn event(
        s: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(o) = s.outputs.get_mut(id) {
            match event {
                zwlr_layer_surface_v1::Event::Configure {
                    serial,
                    width,
                    height,
                } => {
                    layer.ack_configure(serial);
                    if let Some(l) = &mut o.overlay {
                        l.size = [width.max(1), height.max(1)];
                        l.configured = true;
                        l.dirty = true;
                    }
                }
                zwlr_layer_surface_v1::Event::Closed => {
                    o.closed = true;
                    o.overlay.take();
                }
                _ => {}
            }
        }
    }
}
impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, u32> for State {
    fn event(
        s: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(l) = s.outputs.get_mut(id).and_then(|o| o.overlay.as_mut())
        {
            l.scale = (scale as f32 / 120.).max(0.25);
            l.dirty = true;
        }
    }
}
impl Dispatch<wl_callback::WlCallback, u32> for State {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(l) = s.outputs.get_mut(id).and_then(|o| o.overlay.as_mut()) {
            l.frame_pending = false;
        }
    }
}
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(State: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore wp_viewport::WpViewport);
delegate_noop!(State: ignore wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);

impl Dispatch<wp_presentation::WpPresentation, ()> for State {
    fn event(
        s: &mut Self,
        _: &wp_presentation::WpPresentation,
        event: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            s.metrics.clock_id = Some(clk_id);
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, FrameToken> for State {
    fn event(
        s: &mut Self,
        _: &wp_presentation_feedback::WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        token: &FrameToken,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                flags,
                ..
            } => {
                let seconds = ((tv_sec_hi as u64) << 32) | tv_sec_lo as u64;
                let flags = match flags {
                    wayland_client::WEnum::Value(v) => v.bits(),
                    wayland_client::WEnum::Unknown(v) => v,
                };
                s.metrics.presented(
                    *token,
                    seconds
                        .saturating_mul(1_000_000_000)
                        .saturating_add(tv_nsec as u64),
                    refresh,
                    flags,
                );
            }
            wp_presentation_feedback::Event::Discarded => s.metrics.discarded(*token),
            _ => {}
        }
    }
}
