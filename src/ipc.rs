use crate::{
    config,
    engine::{Engine, Point},
    wayland::Desktop,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::CString,
    fs::OpenOptions,
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            net::UnixDatagram,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAGIC: u32 = 0x53545259;
pub struct Input {
    pub position: Point,
    pub seconds: f64,
    pub button: u32,
}
pub fn decode(bytes: &[u8]) -> Option<Input> {
    if bytes.len() != 32 || u32::from_ne_bytes(bytes[0..4].try_into().ok()?) != MAGIC {
        return None;
    }
    let x = f64::from_ne_bytes(bytes[8..16].try_into().ok()?);
    let y = f64::from_ne_bytes(bytes[16..24].try_into().ok()?);
    if !x.is_finite() || !y.is_finite() || x.abs() > 1e7 || y.abs() > 1e7 {
        return None;
    }
    Some(Input {
        position: Point {
            x: x as f32,
            y: y as f32,
        },
        seconds: u64::from_ne_bytes(bytes[24..32].try_into().ok()?) as f64 / 1e9,
        button: u32::from_ne_bytes(bytes[4..8].try_into().ok()?),
    })
}

struct Runtime {
    path: PathBuf,
}
impl Runtime {
    fn new() -> Result<Self> {
        let runtime = std::env::var("XDG_RUNTIME_DIR")
            .context("Нет XDG_RUNTIME_DIR: запускайте в сеансе Hyprland")?;
        let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .context("Нет HYPRLAND_INSTANCE_SIGNATURE")?;
        let hash = signature.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        });
        let path = PathBuf::from(runtime).join(format!("starry-{hash:016x}"));
        match std::fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        let m = std::fs::symlink_metadata(&path)?;
        ensure!(
            m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0,
            "Небезопасный runtime-каталог: {}",
            path.display()
        );
        ensure!(
            path.join("control.sock").as_os_str().len() < 108,
            "Слишком длинный путь Unix-сокета"
        );
        Ok(Self { path })
    }
    fn request(&self, command: &str) -> Result<String> {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = self
            .path
            .join(format!("c-{}-{unique:x}", std::process::id()));
        let socket = UnixDatagram::bind(&path)?;
        let _cleanup = RemoveSocket(path);
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket
            .connect(self.path.join("control.sock"))
            .context("Приложение не запущено")?;
        socket.send(command.as_bytes())?;
        let mut buf = [0; 8192];
        let n = socket.recv(&mut buf)?;
        let reply = String::from_utf8_lossy(&buf[..n]).into_owned();
        ensure!(
            !reply.starts_with("error "),
            "{}",
            reply.trim_start_matches("error ")
        );
        Ok(reply)
    }
}
struct RemoveSocket(PathBuf);
impl Drop for RemoveSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn bind_server(path: &Path) -> Result<(UnixDatagram, RemoveSocket)> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(
                m.file_type().is_socket() && m.uid() == unsafe { libc::geteuid() },
                "Не буду удалять посторонний файл {}",
                path.display()
            );
            std::fs::remove_file(path)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let socket = UnixDatagram::bind(path)?;
    socket.set_nonblocking(true)?;
    Ok((socket, RemoveSocket(path.to_owned())))
}

fn bridge_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("STARRY_BRIDGE") {
        return std::fs::canonicalize(p).context("STARRY_BRIDGE");
    }
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("Нет каталога программы")?;
    for p in [
        dir.join("../lib/starry-cursor/starry-bridge.so"),
        dir.join("../../build/starry-bridge.so"),
    ] {
        if p.is_file() {
            return Ok(std::fs::canonicalize(p)?);
        }
    }
    bail!(
        "Не найден starry-bridge.so. Выполните make или make install; можно указать STARRY_BRIDGE"
    )
}
struct Bridge {
    owned: Option<PathBuf>,
    loaded: bool,
}
impl Bridge {
    fn load(skip: bool) -> Result<Self> {
        if skip {
            eprintln!("ВНИМАНИЕ: --no-plugin: только overlay, глобальные события отсутствуют");
            return Ok(Self {
                owned: None,
                loaded: false,
            });
        }
        let list = Command::new("hyprctl").args(["plugins", "list"]).output()?;
        if String::from_utf8_lossy(&list.stdout).contains("starry-cursor-bridge") {
            return Ok(Self {
                owned: None,
                loaded: true,
            });
        }
        let path = bridge_path()?;
        let output = Command::new("hyprctl")
            .args(["plugin", "load"])
            .arg(&path)
            .output()?;
        ensure!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "ok",
            "Hyprland не загрузил bridge: {} {}. После обновления Hyprland пересоберите плагин.",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(Self {
            owned: Some(path),
            loaded: true,
        })
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(p) = &self.owned {
            let _ = Command::new("hyprctl")
                .args(["plugin", "unload"])
                .arg(p)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

pub fn cli() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "hotkey") {
        ensure!(args.len() == 1, "hotkey не принимает аргументы");
        let runtime = Runtime::new()?;
        match crate::hotkey::detect(&runtime.path)? {
            crate::hotkey::Action::Gui => args[0] = "gui".into(),
            crate::hotkey::Action::Toggle => {
                println!("{}", runtime.request("toggle")?);
                return Ok(());
            }
            crate::hotkey::Action::None => return Ok(()),
        }
    }
    let command = args.first().map(String::as_str).unwrap_or("help");
    match command {
        "help" | "--help" | "-h" => {
            println!(
                "Starry Cursor\n\ngui                               Открыть настройки\nstart [--foreground] [--no-plugin]  Запустить\nstop                              Остановить\ntoggle                            Включить / выключить эффекты\npreset <name>                     osu-classic, dreamy, cyber-neon, minimal, custom\npresets [list]                    Список своих пресетов (JSON)\npresets save <имя> [--overwrite]   Сохранить текущий стиль\npresets apply <имя>               Выбрать свой пресет\npresets rename <имя> <новое имя>   Переименовать свой пресет\npresets delete <имя>              Удалить свой пресет\nreload                            Перечитать config.toml\nstatus                            Состояние и счётчики\nmetrics [reset]                   Диагностика кадров (STARRY_METRICS=1)\ninit-config                       Создать конфигурацию, не перезаписывая существующую\ncheck-config                      Проверить конфигурацию\ndoctor                            Диагностика окружения\nconfig-json                       Настройки и revision (JSON API для GUI)\nconfigure                         Изменения JSON из stdin (для GUI)\n\n--no-plugin предназначен только для диагностики overlay, без эффектов."
            );
            println!(
                "\nhotkey                            Бинд: GUI / двойное нажатие за 300 мс — toggle"
            );
        }
        "--version" | "version" => println!("starry-cursor {}", env!("CARGO_PKG_VERSION")),
        "gui" => {
            ensure!(args.len() == 1, "gui не принимает аргументы");
            let exe = std::env::current_exe()?;
            let dir = exe.parent().context("Нет каталога приложения")?;
            let script = [
                dir.join("../share/starry-cursor/gui/starry_settings.py"),
                dir.join("../../gui/starry_settings.py"),
            ]
            .into_iter()
            .find(|p| p.is_file())
            .context("Не найден GUI. Выполните make install.")?;
            use std::os::unix::process::CommandExt;
            return Err(Command::new("python")
                .arg("-B")
                .arg(script)
                .arg("--binary")
                .arg(exe)
                .exec()
                .into());
        }
        "config-json" => {
            ensure!(args.len() == 1, "Лишние аргументы");
            let path = config::path()?;
            config::initialize(&path)?;
            println!("{}", serde_json::to_string(&config::snapshot(&path)?)?);
        }
        "configure" => {
            ensure!(args.len() == 1, "Изменения передаются в stdin");
            use std::io::Read;
            let mut input = String::new();
            std::io::stdin().take(65537).read_to_string(&mut input)?;
            ensure!(input.len() <= 65536, "Слишком большой запрос настроек");
            let request: config::Update = serde_json::from_str(&input)?;
            println!(
                "{}",
                serde_json::to_string(&config::update(&config::path()?, request)?)?
            );
        }
        "presets" => {
            let path = config::path()?;
            config::initialize(&path)?;
            let snapshot = config::snapshot(&path)?;
            let usage = "presets [list | save <имя> [--overwrite] | apply <имя> | rename <имя> <новое имя> | delete <имя>]";
            let mut request = config::Update {
                revision: snapshot.revision,
                set: Default::default(),
                reset: false,
                preset_action: None,
            };
            match args.get(1).map(String::as_str).unwrap_or("list") {
                "list" => {
                    ensure!(args.len() <= 2, "{usage}");
                    println!(
                        "{}",
                        serde_json::to_string(
                            &snapshot.file.saved_presets.keys().collect::<Vec<_>>()
                        )?
                    );
                    return Ok(());
                }
                "save" => {
                    ensure!(
                        args.len() == 3 || (args.len() == 4 && args[3] == "--overwrite"),
                        "{usage}"
                    );
                    request.preset_action = Some(config::PresetAction::Save {
                        name: args[2].clone(),
                        overwrite: args.len() == 4,
                    });
                }
                "apply" => {
                    ensure!(args.len() == 3, "{usage}");
                    request.set = config::saved_preset_changes(&args[2]);
                }
                "rename" => {
                    ensure!(args.len() == 4, "{usage}");
                    request.preset_action = Some(config::PresetAction::Rename {
                        name: args[2].clone(),
                        new_name: args[3].clone(),
                    });
                }
                "delete" => {
                    ensure!(args.len() == 3, "{usage}");
                    request.preset_action = Some(config::PresetAction::Delete {
                        name: args[2].clone(),
                    });
                }
                _ => bail!("{usage}"),
            }
            println!(
                "{}",
                serde_json::to_string(&config::update(&path, request)?)?
            );
        }
        "init-config" => {
            let p = config::path()?;
            config::initialize(&p)?;
            println!("{}", p.display());
        }
        "check-config" => {
            let p = config::path()?;
            let (_, c) = config::load(&p)?;
            println!(
                "OK: {}, preset={}, effects={:?}",
                p.display(),
                c.preset,
                c.effects
            );
        }
        "doctor" => {
            for key in [
                "WAYLAND_DISPLAY",
                "HYPRLAND_INSTANCE_SIGNATURE",
                "XDG_RUNTIME_DIR",
            ] {
                println!("{key}={}", std::env::var(key).unwrap_or_default());
            }
            let o = Command::new("hyprctl").arg("version").output()?;
            print!("{}", String::from_utf8_lossy(&o.stdout));
            println!("bridge={}", bridge_path()?.display());
            println!("config={}", config::path()?.display());
            println!("runtime={}", Runtime::new()?.path.display());
        }
        "start" => {
            ensure!(
                args[1..]
                    .iter()
                    .all(|a| a == "--foreground" || a == "--no-plugin"),
                "Неизвестный флаг start"
            );
            let rt = Runtime::new()?;
            if let Ok(reply) = rt.request("status") {
                println!("Уже запущено: {reply}");
                return Ok(());
            }
            let p = config::path()?;
            config::initialize(&p)?;
            config::load(&p)?;
            if args.iter().any(|a| a == "--foreground") {
                return run(args.iter().any(|a| a == "--no-plugin"));
            }
            let log = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(rt.path.join("starry.log"))?;
            let mut cmd = Command::new(std::env::current_exe()?);
            cmd.arg("daemon");
            if args.iter().any(|a| a == "--no-plugin") {
                cmd.arg("--no-plugin");
            }
            // New session: closing the starting terminal must not kill the daemon.
            use std::os::unix::process::CommandExt;
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let mut child = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::from(log.try_clone()?))
                .stderr(Stdio::from(log))
                .spawn()?;
            for _ in 0..50 {
                if let Some(status) = child.try_wait()? {
                    bail!(
                        "Запуск завершился ({status}); журнал: {}",
                        rt.path.join("starry.log").display()
                    );
                }
                if let Ok(reply) = rt.request("status") {
                    println!(
                        "Запущено: {reply}\nЖурнал: {}",
                        rt.path.join("starry.log").display()
                    );
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            bail!(
                "Приложение ещё не ответило; проверьте {}",
                rt.path.join("starry.log").display()
            );
        }
        "daemon" => return run(args.iter().any(|a| a == "--no-plugin")),
        "stop" | "toggle" | "reload" | "status" => {
            ensure!(args.len() == 1, "Лишние аргументы");
            let runtime = Runtime::new()?;
            let reply = runtime.request(command)?;
            if command == "stop" {
                // Wait for RAII cleanup, including plugin unload, before reporting stopped.
                let lock = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(runtime.path.join("daemon.lock"))?;
                let start = Instant::now();
                loop {
                    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0
                    {
                        break;
                    }
                    ensure!(
                        start.elapsed() < Duration::from_secs(5),
                        "Остановка ещё не завершена; проверьте журнал"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            println!("{reply}");
        }
        "preset" => {
            ensure!(
                args.len() == 2,
                "preset <osu-classic|dreamy|cyber-neon|minimal|custom>"
            );
            let name = config::preset_name(&args[1])?;
            println!("{}", Runtime::new()?.request(&format!("preset {name}"))?);
        }
        "metrics" => {
            ensure!(
                args.len() == 1 || (args.len() == 2 && args[1] == "reset"),
                "metrics [reset]"
            );
            println!(
                "{}",
                Runtime::new()?.request(if args.len() == 2 {
                    "metrics reset"
                } else {
                    "metrics"
                })?
            );
        }
        _ => bail!("Неизвестная команда {command}; см. --help"),
    }
    Ok(())
}

fn signal_fd() -> Result<OwnedFd> {
    unsafe {
        let mut mask = std::mem::zeroed();
        libc::sigemptyset(&mut mask);
        libc::sigaddset(&mut mask, libc::SIGINT);
        libc::sigaddset(&mut mask, libc::SIGTERM);
        ensure!(
            libc::pthread_sigmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut()) == 0,
            "pthread_sigmask failed"
        );
        let fd = libc::signalfd(-1, &mask, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC);
        ensure!(fd >= 0, "signalfd: {}", io::Error::last_os_error());
        Ok(OwnedFd::from_raw_fd(fd))
    }
}
fn watch_config(path: &Path) -> Result<OwnedFd> {
    use std::os::unix::ffi::OsStrExt;
    unsafe {
        let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
        ensure!(fd >= 0, "inotify_init: {}", io::Error::last_os_error());
        let fd = OwnedFd::from_raw_fd(fd);
        let dir = CString::new(
            path.parent()
                .context("Нет каталога конфигурации")?
                .as_os_str()
                .as_bytes(),
        )?;
        ensure!(
            libc::inotify_add_watch(
                fd.as_raw_fd(),
                dir.as_ptr(),
                libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO
            ) >= 0,
            "inotify_add_watch failed"
        );
        Ok(fd)
    }
}
fn reload(engine: &mut Engine, path: &Path) -> Result<()> {
    let (_, c) = config::load(path)?;
    engine.reconfigure(c);
    Ok(())
}

fn run(skip_plugin: bool) -> Result<()> {
    let rt = Runtime::new()?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(rt.path.join("daemon.lock"))?;
    ensure!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
        "Starry Cursor уже запущен"
    );
    let (input, _input_cleanup) = bind_server(&rt.path.join("input.sock"))?;
    let p = config::path()?;
    config::initialize(&p)?;
    let (_, c) = config::load(&p)?;
    let mut engine = Engine::new(c);
    // Block before Mesa starts worker threads, which inherit the signal mask.
    let signal = signal_fd()?;
    let mut desktop = Desktop::new()?;
    desktop.draw(&[], engine.config.glow_intensity)?;
    let bridge = Bridge::load(skip_plugin)?;
    let watcher = watch_config(&p)?;
    let (control, _control_cleanup) = bind_server(&rt.path.join("control.sock"))?;
    let mut running = true;
    let mut last_update = Instant::now();
    let mut next_frame = Instant::now();
    let mut last_input: Option<Instant> = None;
    eprintln!(
        "Starry Cursor {} готов: {} мониторов, preset={}",
        env!("CARGO_PKG_VERSION"),
        desktop.output_count(),
        engine.config.preset
    );
    while running {
        desktop.dispatch()?;
        // Drain a bounded number of events so a 8 kHz mouse cannot starve control/render.
        let mut buf = [0u8; 4096];
        for _ in 0..1024 {
            match input.recv(&mut buf) {
                Ok(n) => {
                    if let Some(event) = decode(&buf[..n]) {
                        last_input = Some(Instant::now());
                        if event.button == 0 {
                            engine.motion(event.position, event.seconds);
                        } else {
                            engine.click(event.position, event.seconds, event.button);
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        for _ in 0..32 {
            match control.recv_from(&mut buf) {
                Ok((n, from)) => {
                    let command = String::from_utf8_lossy(&buf[..n]);
                    let result = (|| -> Result<String> {
                        match command.trim() {
                            "status" => Ok(serde_json::json!({
                                "pid": std::process::id(),
                                "config_path": p,
                                "enabled": engine.config.enabled,
                                "preset": engine.config.preset,
                                "effects": engine.config.effects,
                                "fps_limit": engine.config.fps_limit,
                                "particle_count": engine.config.particle_count,
                                "particle_size": engine.config.particle_size,
                                "lifetime": engine.config.lifetime,
                                "gravity": engine.config.gravity,
                                "glow_intensity": engine.config.glow_intensity,
                                "particles": engine.count(),
                                "peak_particles": engine.peak_particles,
                                "max_particles": engine.config.max_particles,
                                "motion_events": engine.total_motion,
                                "click_events": engine.total_clicks,
                                "frames": desktop.state.frames,
                                "outputs": desktop.output_count(),
                                "bridge": bridge.loaded,
                                "last_input_ms": last_input.map(|t| t.elapsed().as_millis())
                            })
                            .to_string()),
                            "metrics" => Ok(desktop.state.metrics.report().to_string()),
                            "metrics reset" => {
                                ensure!(
                                    desktop.state.metrics.enabled,
                                    "Диагностика отключена: запустите тестовую копию с STARRY_METRICS=1"
                                );
                                desktop.state.metrics.reset();
                                Ok("ok metrics reset".into())
                            }
                            "stop" => {
                                running = false;
                                Ok("ok stopped".into())
                            }
                            "reload" => {
                                reload(&mut engine, &p)?;
                                Ok("ok reloaded".into())
                            }
                            "toggle" => {
                                config::set_key(
                                    &p,
                                    "enabled",
                                    if engine.config.enabled {
                                        "false"
                                    } else {
                                        "true"
                                    },
                                )?;
                                reload(&mut engine, &p)?;
                                Ok(format!("ok enabled={}", engine.config.enabled))
                            }
                            cmd if cmd.starts_with("preset ") => {
                                let name = config::preset_name(&cmd[7..])?;
                                config::set_key(&p, "preset", &format!("\"{name}\""))?;
                                reload(&mut engine, &p)?;
                                Ok(format!("ok preset={name}"))
                            }
                            _ => bail!("Неизвестная команда"),
                        }
                    })();
                    let reply = result.unwrap_or_else(|e| format!("error {e:#}"));
                    if let Some(path) = from.as_pathname() {
                        let _ = control.send_to(reply.as_bytes(), path);
                    }
                    next_frame = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        let mut watchbuf = [0u8; 8192];
        let n = unsafe {
            libc::read(
                watcher.as_raw_fd(),
                watchbuf.as_mut_ptr().cast(),
                watchbuf.len(),
            )
        };
        if n > 0 {
            let mut offset = 0;
            while offset + std::mem::size_of::<libc::inotify_event>() <= n as usize {
                let event = unsafe {
                    std::ptr::read_unaligned(
                        watchbuf.as_ptr().add(offset).cast::<libc::inotify_event>(),
                    )
                };
                let start = offset + std::mem::size_of::<libc::inotify_event>();
                let end = start + event.len as usize;
                if end > n as usize {
                    break;
                }
                if watchbuf[start..end].split(|b| *b == 0).next() == Some(b"config.toml") {
                    match reload(&mut engine, &p) {
                        Ok(()) => eprintln!("Конфигурация обновлена"),
                        Err(e) => eprintln!("Конфигурация отклонена, оставлена предыдущая: {e:#}"),
                    }
                    next_frame = Instant::now();
                }
                offset = end;
            }
        }
        let now = Instant::now();
        if now >= next_frame {
            engine.update(now.duration_since(last_update).as_secs_f32());
            last_update = now;
            engine.prepare_instances();
            desktop.state.metrics.particles(engine.count());
            desktop.draw(&engine.instances, engine.config.glow_intensity)?;
            let interval = Duration::from_secs_f64(1. / engine.config.fps_limit as f64);
            next_frame += interval;
            if next_frame <= now {
                next_frame = now + interval;
            }
        }
        if !running {
            break;
        }
        let writable = desktop.flush()?;
        let Some(guard) = desktop.queue.prepare_read() else {
            continue;
        };
        let timeout = if engine.active() || desktop.needs_redraw() {
            next_frame
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32
                + 1
        } else {
            -1
        };
        let mut fds = [
            pollfd(guard.connection_fd().as_raw_fd()),
            pollfd(input.as_raw_fd()),
            pollfd(control.as_raw_fd()),
            pollfd(watcher.as_raw_fd()),
            pollfd(signal.as_raw_fd()),
        ];
        if writable {
            fds[0].events |= libc::POLLOUT;
        }
        let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if result < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                drop(guard);
                continue;
            }
            return Err(e.into());
        }
        if fds[4].revents != 0 {
            drop(guard);
            break;
        }
        if fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            bail!("Wayland отключён; завершение. Для нового сеанса используйте exec-once.");
        }
        if fds[0].revents & libc::POLLIN != 0 {
            guard.read()?;
        } else {
            drop(guard);
        }
    }
    eprintln!(
        "Завершение: пик частиц={}, событий движения={}, кликов={}",
        engine.peak_particles, engine.total_motion, engine.total_clicks
    );
    // Drop order: overlays/GPU first, bridge then sockets, and finally daemon lock.
    drop(desktop);
    drop(bridge);
    Ok(())
}
fn pollfd(fd: i32) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protocol_rejects_bad_data() {
        assert!(decode(&[0; 32]).is_none());
        assert!(decode(&[]).is_none());
        let mut b = [0; 32];
        b[..4].copy_from_slice(&MAGIC.to_ne_bytes());
        b[8..16].copy_from_slice(&f64::NAN.to_ne_bytes());
        assert!(decode(&b).is_none());
    }
    #[test]
    fn protocol_roundtrip() {
        let mut b = [0; 32];
        b[..4].copy_from_slice(&MAGIC.to_ne_bytes());
        b[4..8].copy_from_slice(&272u32.to_ne_bytes());
        b[8..16].copy_from_slice(&(-42f64).to_ne_bytes());
        b[16..24].copy_from_slice(&100f64.to_ne_bytes());
        let p = decode(&b).unwrap();
        assert_eq!(p.position.x, -42.);
        assert_eq!(p.button, 272);
    }
    #[test]
    fn instance_layout() {
        assert_eq!(std::mem::size_of::<crate::engine::Instance>(), 48);
    }
}
