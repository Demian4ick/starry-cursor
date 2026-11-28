//! Real virtual-pointer workload. Refuses to connect outside an explicitly
//! marked private /tmp/opencode runtime, so it cannot move the desktop cursor.
use anyhow::{Context, Result, ensure};
use std::{
    path::PathBuf,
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

fn main() -> Result<()> {
    let runtime = PathBuf::from(std::env::var("XDG_RUNTIME_DIR")?);
    let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")?;
    ensure!(
        runtime.parent() == Some(std::path::Path::new("/tmp/opencode")),
        "Benchmark requires a private runtime under /tmp/opencode"
    );
    ensure!(
        std::env::var("STARRY_BENCH_RUNTIME")? == runtime.to_string_lossy(),
        "Runtime isolation marker mismatch"
    );
    ensure!(
        std::fs::read_to_string(runtime.join("benchmark-ok"))?.trim() == signature,
        "Compositor isolation marker mismatch"
    );
    ensure!(
        runtime
            .join("hypr")
            .join(&signature)
            .join(".socket.sock")
            .exists(),
        "Private compositor socket missing"
    );
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        args.len() == 4,
        "benchmark_pointer SECONDS HZ CLICK_HZ STATIONARY(0|1)"
    );
    let seconds: f64 = args[0].parse()?;
    let hz: f64 = args[1].parse()?;
    let click_hz: f64 = args[2].parse()?;
    let stationary = args[3] == "1";
    ensure!(
        (0.1..=900.).contains(&seconds)
            && (15.0..=4000.).contains(&hz)
            && (0.0..=50.).contains(&click_hz),
        "Invalid workload parameters"
    );
    let monitors: serde_json::Value = serde_json::from_slice(
        &Command::new("hyprctl")
            .args(["-j", "monitors"])
            .output()?
            .stdout,
    )?;
    let monitors = monitors.as_array().context("Missing virtual monitor")?;
    ensure!(
        monitors.len() == 1 && monitors[0]["hardwareDetails"]["backend"] == "wayland",
        "Not a single nested Wayland output"
    );
    let width = monitors[0]["width"].as_f64().context("width")?;
    let height = monitors[0]["height"].as_f64().context("height")?;
    let conn = Connection::connect_to_env()?;
    let mut queue = conn.new_event_queue();
    let q = queue.handle();
    let mut state = State::default();
    conn.display().get_registry(&q, ());
    queue.roundtrip(&mut state)?;
    let pointer = state
        .manager
        .as_ref()
        .context("Virtual pointer unavailable")?
        .create_virtual_pointer(None, &q, ());
    queue.roundtrip(&mut state)?;
    let moved = Command::new("hyprctl")
        .args([
            "dispatch",
            &format!(
                "hl.dsp.cursor.move({{x={},y={}}})",
                (width / 2.) as i32,
                (height / 2.) as i32
            ),
        ])
        .output()?;
    ensure!(moved.status.success(), "Cursor setup failed");
    let start = Instant::now();
    let mut previous = (0., 0.);
    let mut motions = 0u64;
    let mut clicks = 0u64;
    let mut late = 0u64;
    let mut next_click = if click_hz > 0. {
        1. / click_hz
    } else {
        f64::INFINITY
    };
    let mut tick = 0u64;
    while start.elapsed().as_secs_f64() < seconds {
        let t = start.elapsed().as_secs_f64();
        let millis = (t * 1000.) as u32;
        if !stationary {
            let current = (
                (t * 3.7).sin() * width * 0.34,
                (t * 5.3).sin() * height * 0.25,
            );
            pointer.motion(millis, current.0 - previous.0, current.1 - previous.1);
            pointer.frame();
            previous = current;
            motions += 1;
        }
        if t >= next_click {
            pointer.button(millis, 272, wl_pointer::ButtonState::Pressed);
            pointer.frame();
            pointer.button(millis, 272, wl_pointer::ButtonState::Released);
            pointer.frame();
            clicks += 1;
            next_click = t + 1. / click_hz;
        }
        conn.flush()?;
        tick += 1;
        let target = Duration::from_secs_f64(tick as f64 / hz);
        let elapsed = start.elapsed();
        if elapsed > target + Duration::from_secs_f64(1. / hz) {
            late += 1;
            tick = (elapsed.as_secs_f64() * hz) as u64 + 1;
        }
        std::thread::sleep(target.saturating_sub(elapsed));
    }
    pointer.destroy();
    conn.flush()?;
    println!(
        "{}",
        serde_json::json!({"seconds":start.elapsed().as_secs_f64(),"motions_sent":motions,"clicks_sent":clicks,"late_ticks":late,"requested_hz":hz,"click_hz":click_hz})
    );
    Ok(())
}
