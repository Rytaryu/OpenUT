//! Tracker geometry from the approved setup mock. Coordinates are in millimetres.

use std::array;
use std::cell::Cell;
use std::f64::consts::TAU;
use std::sync::LazyLock;

use eframe::egui::epaint::tessellator::Path;
use eframe::egui::{self, Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use openut_space::{Quat, Vec3};

const SEGMENTS: usize = 112;
const HALF_WIDTH: f64 = 38.5;
const HALF_HEIGHT: f64 = 29.3;
const FRONT: Vec3 = Vec3::new(0.0, 0.0, -1.0);
const BACK: Vec3 = Vec3::new(0.0, 0.0, 1.0);
const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const BODY_RINGS: [[f64; 3]; 8] = [
    [13.65, 3.0, 3.0],
    [12.4, 0.7, 0.7],
    [11.4, 0.0, 0.0],
    [1.6, 0.0, 0.0],
    [0.4, 0.25, 0.2],
    [-3.5, 1.6, 1.0],
    [-7.0, 5.0, 2.2],
    [-10.3, 11.5, 4.2],
];
const BAND_STRIPS: usize = 3;
const PX_PER_MM: f64 = 2.0;
const EYE: Vec3 = Vec3::new(0.0, 0.0, 760.0);
const LIGHT: Vec3 = Vec3::new(-0.38, 0.66, 0.65);

type Rgb = [u8; 3];

struct Palette {
    shell: Rgb,
    band: Rgb,
    plate: Rgb,
    mark: f64,
    back: Rgb,
    bevel: Rgb,
    window: Rgb,
    bezel: Rgb,
    glass: Rgb,
    pins: Rgb,
    dark: Rgb,
    led: Rgb,
}

const ON: Palette = Palette {
    shell: [158, 166, 180],
    band: [146, 153, 166],
    plate: [190, 196, 207],
    mark: 0.62,
    back: [128, 134, 146],
    bevel: [172, 179, 192],
    window: [26, 29, 36],
    bezel: [58, 63, 74],
    glass: [6, 7, 10],
    pins: [206, 212, 222],
    dark: [36, 40, 48],
    led: [198, 204, 214],
};

const MUTED: Palette = Palette {
    shell: [168, 170, 176],
    band: [158, 160, 166],
    plate: [180, 182, 188],
    mark: 0.75,
    back: [140, 142, 148],
    bevel: [178, 180, 186],
    window: [64, 66, 72],
    bezel: [84, 86, 92],
    glass: [40, 42, 46],
    pins: [196, 198, 204],
    dark: [80, 82, 88],
    led: [139, 148, 164],
};

struct Face {
    points: Vec<Vec3>,
    center: Vec3,
    normal: Vec3,
}

impl Face {
    fn new(points: Vec<Vec3>, normal: Vec3) -> Self {
        let center =
            points.iter().copied().fold(Vec3::ZERO, |sum, p| sum + p) * (1.0 / points.len() as f64);
        Self {
            points,
            center,
            normal,
        }
    }
}

struct Camera {
    bevel: Vec<Face>,
    window: Face,
    bezel: Vec<Vec3>,
    glass: Vec<Vec3>,
    glint: Vec<Vec3>,
}

struct Geometry {
    body: [Vec<Face>; BODY_RINGS.len() - 1],
    front: Face,
    back: Face,
    seam: Vec<Vec3>,
    plate_sides: Vec<Face>,
    plate: Face,
    mark: Vec<Vec3>,
    cameras: [Camera; 2],
    led: Face,
    usb: Face,
    contact_slot: Vec<Vec3>,
    pins: [Vec<Vec3>; 6],
    holes: [Vec<Vec3>; 4],
}

static GEOMETRY: LazyLock<Geometry> = LazyLock::new(Geometry::new);

impl Geometry {
    fn new() -> Self {
        let rings = BODY_RINGS
            .map(|[z, x, y]| outline(HALF_WIDTH - x, HALF_HEIGHT - y, 3.4, 0.04, SEGMENTS, 0.0, z));
        let front_z = BODY_RINGS[BODY_RINGS.len() - 1][0];
        let back_z = BODY_RINGS[0][0] + 0.05;
        let plate_base = outline(23.5, 22.5, 3.6, 0.05, SEGMENTS, 0.5, front_z);
        let plate_top = outline(22.7, 21.7, 3.6, 0.05, SEGMENTS, 0.5, front_z - 2.6);
        let led_normal = unit(Vec3::new(0.0, 1.0, -0.1));
        let led_center = Vec3::new(0.0, HALF_HEIGHT - body_inset(-1.0, 2) + 0.05, -1.0);
        let usb = outline(4.5, 1.6, 4.0, 0.0, 24, 0.0, 0.0)
            .into_iter()
            .map(|point| Vec3::new(point.x, -HALF_HEIGHT - 0.05, 7.5 + point.y))
            .collect();
        Self {
            body: array::from_fn(|i| strip(&rings[i], &rings[i + 1])),
            front: Face::new(rings[rings.len() - 1].clone(), FRONT),
            back: Face::new(rings[0].clone(), BACK),
            seam: rings[BAND_STRIPS].clone(),
            plate_sides: strip(&plate_base, &plate_top),
            plate: Face::new(plate_top, FRONT),
            mark: triangle_mark(front_z - 2.65),
            cameras: [-1.0, 1.0].map(camera),
            led: Face::new(disc(led_center, led_normal, 1.4, 16), led_normal),
            usb: Face::new(usb, UP * -1.0),
            contact_slot: outline(12.0, 3.5, 4.0, 0.0, 32, 0.0, back_z),
            pins: array::from_fn(|i| {
                let x = (i as f64 - 2.5) * 3.4;
                outline(0.8, 0.8, 6.0, 0.0, 8, 0.0, back_z + 0.05)
                    .into_iter()
                    .map(|p| p + Vec3::new(x, 0.0, 0.0))
                    .collect()
            }),
            holes: [(-27.0, 17.0), (27.0, 17.0), (-27.0, -17.0), (27.0, -17.0)]
                .map(|(x, y)| disc(Vec3::new(x, y, back_z), BACK, 2.2, 16)),
        }
    }
}

fn unit(v: Vec3) -> Vec3 {
    v * v.norm().recip()
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}

fn angles(samples: usize) -> impl Iterator<Item = f64> {
    (0..samples).map(move |i| TAU * i as f64 / samples as f64)
}

fn outline(a: f64, b: f64, n: f64, taper: f64, samples: usize, y0: f64, z: f64) -> Vec<Vec3> {
    angles(samples)
        .map(|theta| {
            let (sin, cos) = theta.sin_cos();
            let y = sin.signum() * sin.abs().powf(2.0 / n) * b;
            let x = cos.signum() * cos.abs().powf(2.0 / n) * a;
            Vec3::new(x * (1.0 - taper * (b - y) / (2.0 * b)), y + y0, z)
        })
        .collect()
}

fn strip(ring: &[Vec3], next: &[Vec3]) -> Vec<Face> {
    (0..ring.len())
        .map(|i| {
            let j = (i + 1) % ring.len();
            // The outlines advance counter-clockwise in model space, and the
            // strips go from the rear ring to the front ring.
            let normal = unit(cross(next[i] - ring[i], ring[j] - ring[i]));
            Face::new(vec![ring[i], ring[j], next[j], next[i]], normal)
        })
        .collect()
}

fn disc(center: Vec3, normal: Vec3, radius: f64, samples: usize) -> Vec<Vec3> {
    let axis = if normal.y.abs() < 0.9 {
        UP
    } else {
        Vec3::new(1.0, 0.0, 0.0)
    };
    let u = unit(cross(normal, axis));
    let v = cross(normal, u);
    angles(samples)
        .map(|theta| center + u * (radius * theta.cos()) + v * (radius * theta.sin()))
        .collect()
}

fn triangle_mark(z: f64) -> Vec<Vec3> {
    let radius = 2.2;
    let center_distance = 12.0 / 3.0_f64.sqrt() - 2.0 * radius;
    [90.0_f64, 210.0, 330.0]
        .into_iter()
        .flat_map(|angle| {
            let angle = angle.to_radians();
            let center = Vec3::new(
                center_distance * angle.cos(),
                8.0 + center_distance * angle.sin(),
                z,
            );
            (0..=8).map(move |i| {
                let t = angle + (15.0 * f64::from(i) - 60.0).to_radians();
                center + Vec3::new(radius * t.cos(), radius * t.sin(), 0.0)
            })
        })
        .collect()
}

fn body_inset(z: f64, axis: usize) -> f64 {
    for pair in BODY_RINGS.windows(2) {
        let [rear, front] = [pair[0], pair[1]];
        if z >= front[0] {
            let t = ((rear[0] - z) / (rear[0] - front[0])).max(0.0);
            return rear[axis] + (front[axis] - rear[axis]) * t;
        }
    }
    BODY_RINGS[BODY_RINGS.len() - 1][axis]
}

// The lenses conform to the sloping shoulders. Solve the superellipse for its
// x coordinate at the given height and depth, including the bottom taper.
fn shoulder(y: f64, z: f64) -> f64 {
    let a = HALF_WIDTH - body_inset(z, 1);
    let b = HALF_HEIGHT - body_inset(z, 2);
    a * (1.0 - (y / b).abs().powf(3.4)).max(0.0).powf(1.0 / 3.4)
        * (1.0 - 0.04 * (b - y) / (2.0 * b))
}

fn surface(side: f64, y: f64, z: f64, lift: f64) -> (Vec3, Vec3) {
    let h = 0.05;
    let dy = (shoulder(y + h, z) - shoulder(y - h, z)) / (2.0 * h);
    let dz = (shoulder(y, z + h) - shoulder(y, z - h)) / (2.0 * h);
    let normal = unit(Vec3::new(side, -dy, -dz));
    (
        Vec3::new(side * shoulder(y, z), y, z) + normal * lift,
        normal,
    )
}

fn camera_depth(y: f64, distance: f64) -> f64 {
    let mut z = -7.0;
    let mut traveled = 0.0;
    let step = 0.05 * distance.signum();
    while traveled < distance.abs() && z + step > -10.1 && z + step < 13.65 {
        traveled += (shoulder(y, z + step) - shoulder(y, z)).hypot(step);
        z += step;
    }
    z
}

fn camera_ring(side: f64, a: f64, b: f64, lift: f64, samples: usize, dy: f64) -> Vec<Vec3> {
    angles(samples)
        .map(|theta| {
            let y = 3.0 + dy + b * theta.sin();
            surface(side, y, camera_depth(y, a * theta.cos()), lift).0
        })
        .collect()
}

fn camera(side: f64) -> Camera {
    let (center, normal) = surface(side, 3.0, -7.0, 0.0);
    let outer = camera_ring(side, 6.2, 5.5, 0.05, 32, 0.0);
    let inner = camera_ring(side, 5.0, 4.3, 0.05, 32, 0.0);
    let bevel = (0..outer.len())
        .map(|i| {
            let j = (i + 1) % outer.len();
            let points = vec![outer[i], outer[j], inner[j], inner[i]];
            let offset = (outer[i] + outer[j] + inner[j] + inner[i]) * 0.25 - center;
            let tangent = unit(offset - normal * offset.dot(normal));
            Face::new(points, unit(normal - tangent))
        })
        .collect();
    Camera {
        bevel,
        window: Face::new(inner, normal),
        bezel: camera_ring(side, 3.1, 3.1, 0.1, 32, 0.0),
        glass: camera_ring(side, 2.1, 2.1, 0.15, 32, 0.0),
        glint: camera_ring(side, 0.7, 0.7, 0.2, 10, 0.9),
    }
}

struct Projection {
    center: Pos2,
    scale: f32,
    orientation: Quat,
    pitch: (f64, f64),
    light: Vec3,
    muted: bool,
    bounds: Cell<Rect>,
}

impl Projection {
    fn new(center: Pos2, scale: f32, orientation: Quat, muted: bool) -> Self {
        Self {
            center,
            scale,
            orientation: orientation.normalized().unwrap_or(Quat::IDENTITY),
            pitch: 12.0_f64.to_radians().sin_cos(),
            light: unit(LIGHT),
            muted,
            bounds: Cell::new(Rect::NOTHING),
        }
    }

    fn view(&self, vector: Vec3) -> Vec3 {
        let Vec3 { x, y, z } = self.orientation.rotate(vector);
        let (sin, cos) = self.pitch;
        // Reflect depth in the mirror before the viewing pitch. Lights and
        // face normals get the same reflection and pitch as the vertices.
        Vec3::new(x, y * cos + z * sin, y * sin - z * cos)
    }

    fn screen(&self, point: Vec3) -> Pos2 {
        let point = self.view(point) * PX_PER_MM;
        let depth = EYE.z / (EYE.z - point.z);
        self.center + egui::vec2((point.x * depth) as f32, (-point.y * depth) as f32) * self.scale
    }

    fn to_eye(&self, face: &Face) -> Vec3 {
        EYE - self.view(face.center) * PX_PER_MM
    }

    fn visible(&self, face: &Face) -> bool {
        self.view(face.normal).dot(self.to_eye(face)) > 0.0
    }

    fn shade(&self, face: &Face) -> (f64, f64) {
        let normal = self.view(face.normal);
        let diffuse = normal.dot(self.light).max(0.0);
        if self.muted {
            (0.62 + 0.2 * diffuse, 0.0)
        } else {
            let halfway = unit(self.light + unit(self.to_eye(face)));
            let highlight = 0.22 * normal.dot(halfway).max(0.0).powi(14);
            (0.48 + 0.56 * diffuse, highlight)
        }
    }

    fn path(&self, points: &[Vec3]) -> Vec<Pos2> {
        let points: Vec<_> = points.iter().map(|&point| self.screen(point)).collect();
        let mut bounds = self.bounds.get();
        for &point in &points {
            bounds.extend_with(point);
        }
        self.bounds.set(bounds);
        points
    }

    fn fill(&self, painter: &Painter, points: &[Vec3], fill: Color32) {
        paint_closed_path(
            painter,
            &self.path(points),
            fill,
            Stroke::new(0.7 * self.scale, fill),
        );
    }

    fn face(&self, painter: &Painter, face: &Face, albedo: Rgb) {
        let (diffuse, specular) = self.shade(face);
        self.fill(painter, &face.points, color(albedo, diffuse, specular));
    }
}

// Near edge-on faces turn almost 180 degrees at a corner. Limit the joined
// normals before egui expands the path for its stroke and antialiasing fringe.
// The ordinary joins, projected geometry, and seam-covering stroke stay intact.
fn paint_closed_path(painter: &Painter, points: &[Pos2], fill: Color32, stroke: Stroke) {
    if points.len() < 2 {
        return;
    }
    const MITER_LIMIT: f32 = 2.0;
    let mut path = Path::default();
    for (index, &point) in points.iter().enumerate() {
        let previous = points[(index + points.len() - 1) % points.len()];
        let next = points[(index + 1) % points.len()];
        let mut incoming = (point - previous).normalized().rot90();
        let mut outgoing = (next - point).normalized().rot90();
        if incoming == Vec2::ZERO {
            incoming = outgoing;
        } else if outgoing == Vec2::ZERO {
            outgoing = incoming;
        }
        let normal = (incoming + outgoing) * 0.5;
        let length_sq = normal.length_sq();
        let joined = if length_sq >= MITER_LIMIT.recip().powi(2) {
            normal / length_sq
        } else {
            normal.normalized() * MITER_LIMIT
        };
        path.add_point(point, joined);
    }
    let options = painter.ctx().tessellation_options(|options| *options);
    let feathering = if options.feathering {
        options.feathering_size_in_pixels / painter.ctx().pixels_per_point()
    } else {
        0.0
    };
    let mut mesh = Mesh::default();
    path.fill_and_stroke(feathering, fill, &stroke.into(), &mut mesh);
    painter.add(Shape::mesh(mesh));
}

fn color(rgb: Rgb, diffuse: f64, specular: f64) -> Color32 {
    let [r, g, b] = rgb.map(|value| (f64::from(value) * diffuse + 255.0 * specular).round() as u8);
    Color32::from_rgb(r, g, b)
}

fn tint(rgb: Rgb) -> Color32 {
    let [r, g, b] = rgb;
    Color32::from_rgb(r, g, b)
}

/// Paints in the approved 400-pixel frame, scaled to the panel. The orientation
/// is in the area-relative model frame, where the camera points along -Z at rest.
pub(super) fn paint(
    painter: &Painter,
    center: Pos2,
    scale: f32,
    orientation: Quat,
    muted: bool,
) -> Rect {
    let g = &*GEOMETRY;
    let palette = if muted { &MUTED } else { &ON };
    let view = Projection::new(center, scale, orientation, muted);

    for (i, strip) in g.body.iter().enumerate() {
        let albedo = if i < BAND_STRIPS {
            palette.band
        } else {
            palette.shell
        };
        for face in strip.iter().filter(|face| view.visible(face)) {
            view.face(painter, face, albedo);
        }
    }
    if view.visible(&g.front) {
        view.face(painter, &g.front, palette.shell);
    }
    if view.visible(&g.back) {
        view.face(painter, &g.back, palette.back);
    }
    let dark = tint(palette.dark);
    let seam_stroke = Stroke::new(0.6 * PX_PER_MM as f32 * scale, dark);
    for (i, &point) in g.seam.iter().enumerate() {
        if view.visible(&g.body[BAND_STRIPS - 1][i]) || view.visible(&g.body[BAND_STRIPS][i]) {
            let next = g.seam[(i + 1) % g.seam.len()];
            painter.line_segment([view.screen(point), view.screen(next)], seam_stroke);
        }
    }
    if view.visible(&g.back) {
        view.fill(painter, &g.contact_slot, dark);
        for pins in &g.pins {
            view.fill(painter, pins, tint(palette.pins));
        }
        for hole in &g.holes {
            view.fill(painter, hole, dark);
        }
    }
    if view.visible(&g.front) {
        for face in g.plate_sides.iter().filter(|face| view.visible(face)) {
            view.face(painter, face, palette.plate);
        }
        if view.visible(&g.plate) {
            view.face(painter, &g.plate, palette.plate);
            let (diffuse, specular) = view.shade(&g.plate);
            paint_closed_path(
                painter,
                &view.path(&g.mark),
                Color32::TRANSPARENT,
                Stroke::new(
                    1.4 * PX_PER_MM as f32 * scale,
                    color(palette.plate, diffuse * palette.mark, specular),
                ),
            );
        }
    }
    for camera in &g.cameras {
        if view
            .view(camera.window.normal)
            .dot(unit(view.to_eye(&camera.window)))
            <= 0.2
        {
            continue;
        }
        for face in &camera.bevel {
            view.face(painter, face, palette.bevel);
        }
        let (diffuse, specular) = view.shade(&camera.window);
        view.fill(
            painter,
            &camera.window.points,
            color(palette.window, diffuse, specular),
        );
        view.fill(
            painter,
            &camera.bezel,
            color(palette.bezel, diffuse, specular),
        );
        view.fill(
            painter,
            &camera.glass,
            color(palette.glass, 1.0, specular * 0.6),
        );
        paint_closed_path(
            painter,
            &view.path(&camera.glint),
            Color32::from_rgb(236, 239, 244).gamma_multiply((0.3 + specular) as f32),
            Stroke::NONE,
        );
    }
    if view.visible(&g.led) {
        view.fill(painter, &g.led.points, tint(palette.led));
    }
    if view.visible(&g.usb) {
        view.fill(painter, &g.usb.points, dark);
    }
    view.bounds.get()
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI};

    use super::*;

    #[test]
    fn tracker_shows_the_plate_front_on_and_the_mount_when_turned_around() {
        for (angle, front, back) in [
            (0.0, true, false),
            (FRAC_PI_2, false, false),
            (-FRAC_PI_2, false, false),
            (PI, false, true),
        ] {
            let view = Projection::new(Pos2::ZERO, 1.0, Quat::yaw(angle), false);
            assert_eq!(view.visible(&GEOMETRY.front), front, "yaw={angle}");
            assert_eq!(view.visible(&GEOMETRY.plate), front, "yaw={angle}");
            assert_eq!(view.visible(&GEOMETRY.back), back, "yaw={angle}");
        }
    }

    #[test]
    fn mirror_keeps_the_side_of_the_tracker_swing() {
        for angle in [-FRAC_PI_2, 0.0, FRAC_PI_2] {
            let rotation = Quat::yaw(angle);
            let view = Projection::new(Pos2::ZERO, 1.0, rotation, false);
            let forward = FRONT * 20.0;
            let expected = rotation.rotate(forward).x;
            let x = f64::from(view.screen(forward).x);
            assert_eq!(x < 0.0, expected < 0.0);
            assert_eq!(x > 0.0, expected > 0.0);
        }
    }
}

#[cfg(test)]
#[path = "tracker/tests.rs"]
mod render_tests;
