use crate::config::{Config, Effect};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}
impl Point {
    pub fn distance(self, b: Self) -> f32 {
        (self.x - b.x).hypot(self.y - b.y)
    }
    pub fn lerp(self, b: Self, t: f32) -> Self {
        Self {
            x: self.x + (b.x - self.x) * t,
            y: self.y + (b.y - self.y) * t,
        }
    }
}

#[derive(Clone, Copy)]
struct Particle {
    pos: Point,
    velocity: Point,
    age: f32,
    life: f32,
    size: f32,
    angle: f32,
    spin: f32,
    gravity: f32,
    color: [f32; 3],
    kind: f32,
    phase: f32,
}
#[derive(Clone, Copy)]
struct Trail {
    pos: Point,
    age: f32,
    speed: f32,
}

// Exactly 12 floats, uploaded once and drawn with instancing. No PNGs/textures.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Instance {
    pub center: [f32; 2],
    pub extent: [f32; 2],
    pub color: [f32; 4],
    pub kind: f32,
    pub angle: f32,
    pub radius: f32,
    pub extra: f32,
}

pub struct Engine {
    pub config: Config,
    particles: Vec<Particle>,
    trail: VecDeque<Trail>,
    pub instances: Vec<Instance>,
    cursor: Option<Point>,
    motion_time: f64,
    last_click: Option<(f64, Point, u32)>,
    idle: f32,
    speed: f32,
    emission: f32,
    ambient: f32,
    rng: u64,
    pub total_motion: u64,
    pub total_clicks: u64,
    pub peak_particles: usize,
}

impl Engine {
    pub fn new(config: Config) -> Self {
        let cap = config.max_particles;
        Self {
            config,
            particles: Vec::with_capacity(cap),
            trail: VecDeque::with_capacity(384),
            instances: Vec::with_capacity(cap + 768),
            cursor: None,
            motion_time: 0.,
            last_click: None,
            idle: 100.,
            speed: 0.,
            emission: 0.,
            ambient: 0.,
            rng: 0x196512acdfa751,
            total_motion: 0,
            total_clicks: 0,
            peak_particles: 0,
        }
    }
    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 40) as f32 / 16777216.
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.random()
    }
    pub fn has(&self, effect: Effect) -> bool {
        self.config.effects.contains(&effect)
    }
    pub fn reconfigure(&mut self, config: Config) {
        self.config = config;
        self.particles.truncate(self.config.max_particles);
        if self.particles.capacity() < self.config.max_particles {
            self.particles
                .reserve(self.config.max_particles - self.particles.len());
        }
        if !self.config.enabled {
            self.clear();
        }
    }
    pub fn clear(&mut self) {
        self.particles.clear();
        self.trail.clear();
        self.instances.clear();
        self.idle = 100.;
        self.cursor = None;
        self.emission = 0.;
        self.ambient = 0.;
    }
    pub fn count(&self) -> usize {
        self.particles.len()
    }
    pub fn active(&self) -> bool {
        !self.particles.is_empty()
            || !self.trail.is_empty()
            || (self.idle < 0.35
                && self.config.enabled
                && (self.has(Effect::Sparkle) || self.has(Effect::FallingStars)))
    }

    fn spawn(&mut self, at: Point, kind: f32, burst: Option<(f32, f32)>) {
        if self.particles.len() >= self.config.max_particles {
            return;
        }
        let index = (self.random() * self.config.colors.len() as f32) as usize;
        let color = self.config.colors[index];
        let mut p = Particle {
            pos: Point {
                x: at.x + self.range(-5., 5.),
                y: at.y + self.range(-5., 5.),
            },
            velocity: Point {
                x: self.range(-18., 18.),
                y: self.range(-14., 12.),
            },
            age: 0.,
            life: self.config.lifetime * self.range(0.65, 1.3),
            size: self.config.particle_size * self.range(0.5, 1.25),
            angle: self.range(0., std::f32::consts::TAU),
            spin: self.config.rotation_speed * self.range(-1., 1.),
            gravity: 0.,
            color,
            kind,
            phase: self.range(0., std::f32::consts::TAU),
        };
        match kind as u32 {
            1 => {
                p.size *= 0.52;
                p.life *= 0.65;
            } // four-ray sparkle
            2 => {
                p.size *= 0.2;
                p.life *= 1.25;
                p.velocity.x *= 0.6;
            } // dust
            3 => {
                p.size *= 1.4;
                p.life = 0.32;
                p.pos = at;
                p.velocity = Point::default();
            } // ring
            _ => {}
        }
        if let Some((angle, speed)) = burst {
            p.velocity = Point {
                x: angle.cos() * speed,
                y: angle.sin() * speed,
            };
            p.gravity = self.config.gravity * 0.35;
        }
        self.particles.push(p);
        self.peak_particles = self.peak_particles.max(self.particles.len());
    }

    pub fn motion(&mut self, at: Point, seconds: f64) {
        self.total_motion += 1;
        if !self.config.enabled {
            self.cursor = Some(at);
            self.motion_time = seconds;
            return;
        }
        if let Some(prev) = self.cursor {
            let distance = prev.distance(at);
            let dt = (seconds - self.motion_time).clamp(0.001, 0.1) as f32;
            self.speed = self.speed * 0.55 + (distance / dt).min(8000.) * 0.45;
            if distance > 1500. {
                self.trail.clear();
                self.emission = 0.;
            } else if distance > 0.01 {
                let rate = self.config.particle_count;
                self.emission +=
                    rate * (distance / 480.) * (0.5 + self.config.mouse_speed_influence * 0.7);
                let count = (self.emission as usize).min(80);
                self.emission -= count as f32;
                // Sample the full trajectory, not just the newest input coordinate.
                for i in 0..count {
                    let p = prev.lerp(at, (i as f32 + self.random()) / count as f32);
                    if self.has(Effect::StarTrail) {
                        self.spawn(p, 0., None);
                    }
                    if self.has(Effect::MagicDust) {
                        self.spawn(p, 2., None);
                    }
                }
                if self.has(Effect::CometTrail) && self.speed > 220. {
                    if self.trail.is_empty() {
                        self.trail.push_back(Trail {
                            pos: prev,
                            age: dt,
                            speed: self.speed,
                        });
                    }
                    if self.trail.len() >= 384 {
                        self.trail.pop_front();
                    }
                    self.trail.push_back(Trail {
                        pos: at,
                        age: 0.,
                        speed: self.speed,
                    });
                }
            }
        }
        self.cursor = Some(at);
        self.motion_time = seconds;
        self.idle = 0.;
    }

    pub fn click(&mut self, at: Point, seconds: f64, button: u32) {
        self.total_clicks += 1;
        if !self.config.enabled || !self.has(Effect::ClickBurst) {
            return;
        }
        let double = self
            .last_click
            .is_some_and(|(t, p, b)| seconds - t < 0.3 && at.distance(p) < 12. && b == button);
        self.last_click = Some((seconds, at, button));
        let count = if double { 26 } else { 15 };
        for i in 0..count {
            let angle = (i as f32 + self.random() * 0.6) / count as f32 * std::f32::consts::TAU;
            let speed = self.range(45., if double { 210. } else { 140. });
            self.spawn(at, if i % 3 == 0 { 1. } else { 0. }, Some((angle, speed)));
        }
        self.spawn(at, 3., None);
    }

    pub fn update(&mut self, dt: f32) {
        // Clamp after a stall; never let physics explode or catch up indefinitely.
        let dt = dt.clamp(0., 0.1);
        self.idle += dt;
        if self.config.enabled
            && self.idle < 0.35
            && let Some(at) = self.cursor
        {
            self.ambient += dt * self.config.particle_count * 0.4 * (1. - self.idle / 0.35);
            let n = (self.ambient as usize).min(24);
            self.ambient -= n as f32;
            for _ in 0..n {
                let p = Point {
                    x: at.x + self.range(-16., 16.),
                    y: at.y + self.range(-12., 12.),
                };
                if self.has(Effect::Sparkle) {
                    self.spawn(p, 1., None);
                }
                if self.has(Effect::FallingStars) {
                    let before = self.particles.len();
                    self.spawn(p, 0., None);
                    if self.particles.len() > before
                        && let Some(last) = self.particles.last_mut()
                    {
                        last.gravity = self.config.gravity;
                        last.velocity.y = 12.;
                    }
                }
            }
        }
        for p in &mut self.particles {
            p.age += dt;
            p.pos.x += p.velocity.x * dt + (p.age * 3. + p.phase).sin() * dt * 3.;
            p.pos.y += p.velocity.y * dt + p.gravity * dt * dt * 0.5;
            p.velocity.y += p.gravity * dt;
            let drag = (-1.1 * dt).exp();
            p.velocity.x *= drag;
            p.angle += p.spin * dt;
        }
        let mut i = 0;
        while i < self.particles.len() {
            if self.particles[i].age >= self.particles[i].life {
                self.particles.swap_remove(i);
            } else {
                i += 1;
            }
        }
        for t in &mut self.trail {
            t.age += dt;
        }
        while self
            .trail
            .front()
            .is_some_and(|t| t.age > self.config.trail_length)
        {
            self.trail.pop_front();
        }
        if self.trail.len() == 1 && self.idle > 0.05 {
            self.trail.clear();
        }
    }

    pub fn prepare_instances(&mut self) {
        self.instances.clear();
        let pad = if self.config.glow_intensity > 0. {
            10.
        } else {
            2.
        };
        // Round-capped segments with smooth widths and two nested layers form the comet.
        for i in 1..self.trail.len() {
            let a = self.trail[i - 1];
            let b = self.trail[i];
            let length = a.pos.distance(b.pos);
            if length < 0.1 {
                continue;
            }
            let fade = (1. - b.age / self.config.trail_length).max(0.);
            let width = (b.speed / 900.).clamp(0.6, 3.8) * fade;
            let c = self.config.colors[0];
            self.instances.push(Instance {
                center: [(a.pos.x + b.pos.x) * 0.5, (a.pos.y + b.pos.y) * 0.5],
                extent: [length * 0.5 + width + pad, width + pad],
                color: [c[0], c[1], c[2], fade * 0.65],
                kind: 4.,
                angle: (b.pos.y - a.pos.y).atan2(b.pos.x - a.pos.x),
                radius: width,
                extra: length * 0.5,
            });
        }
        for p in &self.particles {
            let t = p.age / p.life;
            let fade = (1. - t).powf(1.65) * (p.age / 0.025).min(1.);
            let pulse = if p.kind == 1. {
                0.4 + 0.6 * (p.age * 18. + p.phase).sin().abs().powf(3.)
            } else {
                1.
            };
            let size = if p.kind == 3. {
                p.size * (0.6 + t * 3.6)
            } else {
                p.size * (1. - 0.55 * t) * (1. + 0.06 * (t * 9. + p.phase).sin())
            };
            let extent = size + pad;
            self.instances.push(Instance {
                center: [p.pos.x, p.pos.y],
                extent: [extent, extent],
                color: [
                    p.color[0],
                    p.color[1],
                    p.color[2],
                    fade * pulse * if p.kind == 2. { 0.5 } else { 1. },
                ],
                kind: p.kind,
                angle: p.angle,
                radius: size,
                extra: 0.,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::FileConfig;
    fn engine() -> Engine {
        Engine::new(
            FileConfig {
                preset: Some("custom".into()),
                max_particles: Some(64),
                ..Default::default()
            }
            .resolve()
            .unwrap(),
        )
    }
    #[test]
    fn bounded_pool_and_finite_geometry() {
        let mut e = engine();
        for i in 0..6000 {
            e.motion(
                Point {
                    x: (i % 600) as f32,
                    y: 100.,
                },
                i as f64 / 500.,
            );
            if i % 30 == 0 {
                e.click(Point::default(), i as f64 / 500., 272);
            }
            e.update(0.002);
            assert!(e.count() <= 64);
        }
        assert!(e.count() > 0);
        e.prepare_instances();
        for v in &e.instances {
            assert!(
                v.center
                    .iter()
                    .chain(v.extent.iter())
                    .chain(v.color.iter())
                    .all(|n| n.is_finite())
            );
        }
        for _ in 0..600 {
            e.update(0.016);
        }
        assert_eq!(e.count(), 0);
        assert!(!e.active());
    }
    #[test]
    fn each_effect_generates() {
        for effect in [
            Effect::StarTrail,
            Effect::FallingStars,
            Effect::Sparkle,
            Effect::ClickBurst,
            Effect::CometTrail,
            Effect::MagicDust,
        ] {
            let mut e = engine();
            e.config.effects = vec![effect];
            for i in 0..30 {
                e.motion(
                    Point {
                        x: i as f32 * 12.,
                        y: 100.,
                    },
                    i as f64 * 0.016,
                );
                e.update(0.016);
            }
            e.click(Point { x: 360., y: 100. }, 0.5, 272);
            e.update(0.016);
            e.prepare_instances();
            assert!(!e.instances.is_empty(), "{effect:?}");
        }
    }
    #[test]
    fn falling_has_gravity() {
        let mut e = engine();
        e.config.effects = vec![Effect::FallingStars];
        e.motion(Point::default(), 1.);
        e.update(0.1);
        assert!(e.particles.iter().any(|p| p.gravity > 0.));
    }
    #[test]
    fn disabled_is_empty() {
        let mut e = engine();
        e.config.enabled = false;
        e.motion(Point::default(), 1.);
        e.click(Point::default(), 1., 272);
        e.update(0.02);
        assert_eq!(e.count(), 0);
    }
    #[test]
    fn double_click_is_stronger() {
        let mut e = engine();
        e.click(Point::default(), 1., 272);
        let first = e.count();
        e.click(Point::default(), 1.15, 272);
        assert!(e.count() - first > first);
    }
}
