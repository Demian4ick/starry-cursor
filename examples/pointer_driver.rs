//! Opt-in live integration helper. Moves the REAL cursor; clicks only with --click.
//! Not used by the application. Run via tests/live_smoke.py, not over user windows.
use anyhow::{Context, Result, ensure};
use std::{
    process::Command,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{wl_pointer, wl_registry},
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1,
};

#[derive(Default)]
struct State {
    manager: Option<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1>,
}
impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = e
            && interface == "zwlr_virtual_pointer_manager_v1"
        {
            s.manager = Some(r.bind(name, version.min(2), q, ()));
        }
    }
}
delegate_noop!(State: ignore zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ignore zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1);

struct Restore(i64, i64);
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = Command::new("hyprctl")
            .args([
                "dispatch",
                &format!("hl.dsp.cursor.move({{x={},y={}}})", self.0, self.1),
            ])
            .output();
    }
}
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    ensure!(
        args.len() >= 3,
        "pointer_driver X Y SECONDS [--click]: moves real cursor; only click inside owned test window!"
    );
    let x: f64 = args[0].parse()?;
    let y: f64 = args[1].parse()?;
    let seconds: f64 = args[2].parse()?;
    ensure!((0.5..=120.).contains(&seconds), "duration 0.5..120 seconds");
    let old: serde_json::Value = serde_json::from_slice(
        &Command::new("hyprctl")
            .args(["-j", "cursorpos"])
            .output()?
            .stdout,
    )?;
    let _restore = Restore(
        old["x"].as_i64().context("cursor x")?,
        old["y"].as_i64().context("cursor y")?,
    );
    let conn = Connection::connect_to_env()?;
    let mut queue = conn.new_event_queue();
    let q = queue.handle();
    let mut state = State::default();
    conn.display().get_registry(&q, ());
    queue.roundtrip(&mut state)?;
    let pointer = state
        .manager
        .as_ref()
        .context("No virtual pointer protocol")?
        .create_virtual_pointer(None, &q, ());
    queue.roundtrip(&mut state)?;
    let moved = Command::new("hyprctl")
        .args([
            "dispatch",
            &format!("hl.dsp.cursor.move({{x={},y={}}})", x as i64, y as i64),
        ])
        .output()?;
    ensure!(
        moved.status.success(),
        "Cannot move cursor: {}",
        String::from_utf8_lossy(&moved.stdout)
    );
    let start = Instant::now();
    let mut previous = (0., 0.);
    let mut frame = 0;
    while start.elapsed().as_secs_f64() < seconds {
        let t = frame as f64 / 60.;
        let current = ((t * 4.5).sin() * 140., (t * 6.).sin() * 85.);
        let millis = start.elapsed().as_millis() as u32;
        pointer.motion(millis, current.0 - previous.0, current.1 - previous.1);
        pointer.frame();
        if args.iter().any(|s| s == "--click") && frame % 30 == 20 {
            conn.flush()?;
            queue.roundtrip(&mut state)?;
            let active: serde_json::Value = serde_json::from_slice(
                &Command::new("hyprctl")
                    .args(["-j", "activewindow"])
                    .output()?
                    .stdout,
            )?;
            ensure!(
                active["class"].as_str() == Some("org.starry.Probe"),
                "Focus left input probe: refusing click"
            );
            let pos: serde_json::Value = serde_json::from_slice(
                &Command::new("hyprctl")
                    .args(["-j", "cursorpos"])
                    .output()?
                    .stdout,
            )?;
            let px = pos["x"].as_f64().context("cursor x")?;
            let py = pos["y"].as_f64().context("cursor y")?;
            let wx = active["at"][0].as_f64().context("window x")?;
            let wy = active["at"][1].as_f64().context("window y")?;
            ensure!(
                px > wx + 10.
                    && py > wy + 10.
                    && px < wx + active["size"][0].as_f64().unwrap_or(0.) - 10.
                    && py < wy + active["size"][1].as_f64().unwrap_or(0.) - 10.,
                "Cursor left input probe: refusing click"
            );
            pointer.button(millis, 272, wl_pointer::ButtonState::Pressed);
            pointer.frame();
            pointer.button(millis + 1, 272, wl_pointer::ButtonState::Released);
            pointer.frame();
        }
        conn.flush()?;
        queue.roundtrip(&mut state)?;
        previous = current;
        frame += 1;
        let next = Duration::from_secs_f64(frame as f64 / 60.);
        std::thread::sleep(next.saturating_sub(start.elapsed()));
    }
    pointer.destroy();
    conn.flush()?;
    println!("real pointer frames={frame}");
    Ok(())
}
