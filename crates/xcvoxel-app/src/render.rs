//! Draws the game's box models: players with their skin, and blocks for icons.
//!
//! Without perspective, every face of a model is a parallelogram on screen, so a texture is
//! mapped with two divisions per pixel. That is fast enough to redraw while dragging.

use image::imageops::{self, FilterType};
use image::{Rgba, RgbaImage};

type Vec3 = [f32; 3];

/// A flat piece of a model.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Face {
    /// Top left corner and the edges from there to the right and down.
    pub shape: [Vec3; 3],
    /// The same three in the texture, as parts of its width.
    pub texture: [[f32; 2]; 3],
    /// Which of the textures it is.
    pub image: usize,
    /// How much of each color is left.
    pub light: Vec3,
}

/// The direction a model is looked at from: turned sideways, then tilted.
#[derive(Clone, Copy)]
pub(crate) struct View {
    yaw: (f32, f32),
    pitch: (f32, f32),
}

impl View {
    /// Angles in radians.
    pub fn new(yaw: f32, pitch: f32) -> Self {
        Self { yaw: yaw.sin_cos(), pitch: pitch.sin_cos() }
    }

    /// `x` points to the right of the screen, `y` up and `z` to the viewer.
    pub fn turn(&self, [x, y, z]: Vec3) -> Vec3 {
        let ((yaw_sin, yaw_cos), (pitch_sin, pitch_cos)) = (self.yaw, self.pitch);
        let (x, z) = (x * yaw_cos + z * yaw_sin, z * yaw_cos - x * yaw_sin);
        [x, y * pitch_cos - z * pitch_sin, z * pitch_cos + y * pitch_sin]
    }
}

/// Faces of a box with the textures laid out like those of the game's creatures: right, front,
/// left, back in a row, top and bottom above. `texture` is its place in a sheet of 64 pixels.
pub(crate) fn unfold(min: Vec3, size: Vec3, texture: [f32; 2], grow: f32) -> Vec<Face> {
    let ([w, h, d], [u, v]) = (size, texture);
    let [x0, y0, z0] = min.map(|low| low - grow);
    let [dx, dy, dz] = size.map(|length| length + 2.0 * grow);
    let (x1, y1, z1) = (x0 + dx, y0 + dy, z0 + dz);
    let face = |shape: [Vec3; 3], [u, v, w, h]: [f32; 4], shade: f32| Face {
        shape,
        texture: [[u, v], [w, 0.], [0., h]].map(|point| point.map(|length| length / 64.0)),
        image: 0,
        light: [shade; 3],
    };
    vec![
        face([[x0, y1, z1], [dx, 0., 0.], [0., -dy, 0.]], [u + d, v + d, w, h], 1.0),
        face([[x1, y1, z0], [-dx, 0., 0.], [0., -dy, 0.]], [u + d + w + d, v + d, w, h], 1.0),
        face([[x0, y1, z0], [0., 0., dz], [0., -dy, 0.]], [u, v + d, d, h], 0.82),
        face([[x1, y1, z1], [0., 0., -dz], [0., -dy, 0.]], [u + d + w, v + d, d, h], 0.82),
        face([[x0, y1, z0], [dx, 0., 0.], [0., 0., dz]], [u + d, v, w, d], 1.08),
        face([[x0, y0, z1], [dx, 0., 0.], [0., 0., -dz]], [u + d + w, v + d, w, -d], 0.65),
    ]
}

/// Draw faces. `center` is the place of the model's origin in the picture, `scale` the pixels
/// per unit.
pub(crate) fn draw(
    faces: &[Face],
    images: &[&RgbaImage],
    view: View,
    center: [f32; 2],
    scale: f32,
    (width, height): (u32, u32),
) -> RgbaImage {
    let mut picture = RgbaImage::new(width, height);
    let mut depth = vec![f32::NEG_INFINITY; (width * height) as usize];
    for face in faces {
        let [origin, right, down] = face.shape.map(|point| view.turn(point));
        let (ox, oy) = (center[0] + origin[0] * scale, center[1] - origin[1] * scale);
        let (ax, ay) = (right[0] * scale, -right[1] * scale);
        let (bx, by) = (down[0] * scale, -down[1] * scale);
        let area = ax * by - ay * bx;
        if area.abs() < 0.01 {
            continue;
        }
        let source = images[face.image];
        // Textures may come in higher resolutions than their layout.
        let texture = face.texture.map(|point| point.map(|part| part * source.width() as f32));
        let corners_x = [ox, ox + ax, ox + bx, ox + ax + bx];
        let corners_y = [oy, oy + ay, oy + by, oy + ay + by];
        let range = |values: [f32; 4], limit: u32| {
            let low = values.iter().copied().fold(f32::INFINITY, f32::min).floor().max(0.0);
            let high = values.iter().copied().fold(0.0, f32::max).ceil().min(limit as f32);
            low as u32..high as u32
        };
        for y in range(corners_y, height) {
            for x in range(corners_x, width) {
                let (px, py) = (x as f32 + 0.5 - ox, y as f32 + 0.5 - oy);
                let s = (px * by - py * bx) / area;
                let t = (py * ax - px * ay) / area;
                if !(0.0..1.0).contains(&s) || !(0.0..1.0).contains(&t) {
                    continue;
                }
                let z = origin[2] + right[2] * s + down[2] * t;
                let index = (y * width + x) as usize;
                if z <= depth[index] {
                    continue;
                }
                let [from, along, across] = texture;
                let [u, v] = [0, 1].map(|axis| from[axis] + s * along[axis] + t * across[axis]);
                let Some(texel) = source.get_pixel_checked(u as u32, v as u32) else { continue };
                let [r, g, b, alpha] = texel.0;
                if alpha < 100 {
                    continue;
                }
                let lit =
                    |color: u8, axis: usize| (f32::from(color) * face.light[axis]).min(255.0) as u8;
                depth[index] = z;
                picture.put_pixel(x, y, Rgba([lit(r, 0), lit(g, 1), lit(b, 2), 255]));
            }
        }
    }
    picture
}

/// Rotate a set of box faces around the X axis at `pivot` (used for arm/leg walking swing).
fn rotate_x_around(faces: &mut [Face], pivot: Vec3, angle: f32) {
    if angle.abs() < 1e-4 {
        return;
    }
    let (s, c) = angle.sin_cos();
    let rot_vec = |[x, y, z]: Vec3| [x, y * c - z * s, y * s + z * c];
    for face in faces {
        let rel =
            [face.shape[0][0] - pivot[0], face.shape[0][1] - pivot[1], face.shape[0][2] - pivot[2]];
        let moved = rot_vec(rel);
        face.shape[0] = [moved[0] + pivot[0], moved[1] + pivot[1], moved[2] + pivot[2]];
        face.shape[1] = rot_vec(face.shape[1]);
        face.shape[2] = rot_vec(face.shape[2]);
    }
}

/// The whole player. The origin is between the feet, `z` points to the front.
fn player(slim: bool, legacy: bool, walk_phase: f32) -> Vec<Face> {
    let arm = if slim { 3.0 } else { 4.0 };
    let (body, limb, head, arm_size) = ([8., 12., 4.], [4., 12., 4.], [8., 8., 8.], [arm, 12., 4.]);
    let swing = walk_phase.sin() * 0.55;
    let shoulder: Vec3 = [0.0, 22.0, 0.0];
    let hip: Vec3 = [0.0, 12.0, 0.0];

    let mut head_faces = unfold([-4., 24., -4.], head, [0., 0.], 0.);
    head_faces.extend(unfold([-4., 24., -4.], head, [32., 0.], 0.5));
    let mut body_faces = unfold([-4., 12., -2.], body, [16., 16.], 0.);
    let mut right_arm = unfold([-4. - arm, 12., -2.], arm_size, [40., 16.], 0.);
    let mut right_leg = unfold([-4., 0., -2.], limb, [0., 16.], 0.);
    let mut left_arm;
    let mut left_leg;

    if legacy {
        // Old skins have one arm and one leg. The other side shows them mirrored.
        left_arm = right_arm.clone();
        left_arm.iter_mut().flat_map(|face| &mut face.shape).for_each(|[x, ..]| *x = -*x);
        left_leg = right_leg.clone();
        left_leg.iter_mut().flat_map(|face| &mut face.shape).for_each(|[x, ..]| *x = -*x);
    } else {
        body_faces.extend(unfold([-4., 12., -2.], body, [16., 32.], 0.25));
        right_arm.extend(unfold([-4. - arm, 12., -2.], arm_size, [40., 32.], 0.25));
        right_leg.extend(unfold([-4., 0., -2.], limb, [0., 32.], 0.25));
        left_arm = unfold([4., 12., -2.], arm_size, [32., 48.], 0.);
        left_arm.extend(unfold([4., 12., -2.], arm_size, [48., 48.], 0.25));
        left_leg = unfold([0., 0., -2.], limb, [16., 48.], 0.);
        left_leg.extend(unfold([0., 0., -2.], limb, [0., 48.], 0.25));
    }

    rotate_x_around(&mut right_arm, shoulder, swing);
    rotate_x_around(&mut left_arm, shoulder, -swing);
    rotate_x_around(&mut right_leg, hip, -swing);
    rotate_x_around(&mut left_leg, hip, swing);

    [head_faces, body_faces, right_arm, left_arm, right_leg, left_leg]
        .into_iter()
        .flatten()
        .collect()
}

/// Draw a player. `yaw` turns the player in radians: 0 looks at the viewer.
pub fn render_player(
    skin: &RgbaImage,
    cape: Option<&RgbaImage>,
    slim: bool,
    yaw: f32,
    size: (u32, u32),
) -> RgbaImage {
    render_player_posed(skin, cape, slim, yaw, 0.0, size)
}

/// Draw a player with an optional walk-cycle phase (`0.0` = standing still).
pub fn render_player_posed(
    skin: &RgbaImage,
    cape: Option<&RgbaImage>,
    slim: bool,
    yaw: f32,
    walk_phase: f32,
    (width, height): (u32, u32),
) -> RgbaImage {
    let legacy = skin.height() < 64;
    let mut faces = player(slim && !legacy, legacy, walk_phase);
    let mut images = vec![skin];
    if let Some(cape) = cape {
        // The cape hangs from the shoulders, gently fluttering while walking.
        images.push(cape);
        let sway = walk_phase.sin().abs() * 2.2;
        faces.push(Face {
            shape: [[5., 24., -2.6], [-10., 0., 0.], [0., -15.6, -3.2 - sway]],
            texture: [[1., 1.], [10., 0.], [0., 16.]].map(|point| point.map(|length| length / 64.)),
            image: 1,
            light: [1.0; 3],
        });
    }
    let scale = (width as f32 / 21.0).min(height as f32 / 36.5);
    let center = [width as f32 / 2.0, height as f32 / 2.0 + 16.2 * scale];
    draw(&faces, &images, View::new(yaw, 0.18), center, scale, (width, height))
}

/// Change the size of a picture. Its empty pixels do not make the edges next to them darker.
pub fn scaled(
    mut picture: RgbaImage,
    (width, height): (u32, u32),
    filter: FilterType,
) -> RgbaImage {
    for Rgba([colors @ .., alpha]) in picture.pixels_mut() {
        for color in colors {
            *color = (u16::from(*color) * u16::from(*alpha) / 255) as u8;
        }
    }
    let mut picture = imageops::resize(&picture, width, height, filter);
    for Rgba([colors @ .., alpha]) in picture.pixels_mut().filter(|pixel| pixel.0[3] > 0) {
        for color in colors {
            *color = (u32::from(*color) * 255 / u32::from(*alpha)).min(255) as u8;
        }
    }
    picture
}

/// The face of a player with the hat, as a square picture.
pub fn draw_head(skin: &RgbaImage, size: u32) -> RgbaImage {
    let detail = (skin.width() / 64).max(1);
    let face = 8 * detail;
    RgbaImage::from_fn(size, size, |x, y| {
        let (u, v) = (x * face / size, face + y * face / size);
        match skin.get_pixel_checked(5 * face + u, v) {
            Some(hat) if hat.0[3] >= 128 => *hat,
            _ => {
                let [r, g, b, _] = skin.get_pixel_checked(face + u, v).map_or([0; 4], |c| c.0);
                Rgba([r, g, b, 255])
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;

    use super::*;

    /// A skin whose head is red in front and blue at the back.
    fn skin(height: u32) -> RgbaImage {
        RgbaImage::from_fn(64, height, |x, y| match (x, y) {
            (8..16, 8..16) => Rgba([255, 0, 0, 255]),
            (24..32, 8..16) => Rgba([0, 0, 255, 255]),
            // The outer layer is empty.
            (32.., 0..16) | (_, 32..48) => Rgba([0, 0, 0, 0]),
            _ => Rgba([0, 255, 0, 255]),
        })
    }

    #[test]
    fn the_player_can_be_seen_from_all_sides() {
        for height in [64, 32] {
            let skin = skin(height);
            let head = |yaw: f32| {
                let picture = render_player(&skin, None, false, yaw, (210, 365));
                *picture.get_pixel(105, 50)
            };
            assert_eq!(head(0.0), Rgba([255, 0, 0, 255]));
            assert_eq!(head(PI), Rgba([0, 0, 255, 255]));
        }
        assert!(draw_head(&skin(64), 24).pixels().all(|pixel| pixel.0 == [255, 0, 0, 255]));
        let mut hat = skin(64);
        hat.put_pixel(40, 8, Rgba([9, 9, 9, 255]));
        let head = draw_head(&hat, 16);
        assert_eq!(head.get_pixel(1, 1).0, [9, 9, 9, 255]);
        assert_eq!(head.get_pixel(2, 1).0, [255, 0, 0, 255]);

        let picture = render_player(&skin(64), None, true, 0.5, (105, 183));
        assert_eq!(picture.get_pixel(0, 0).0[3], 0);
        let drawn = picture.pixels().filter(|pixel| pixel.0[3] > 0).count();
        assert!(drawn > 105 * 183 / 4, "{drawn}");
    }

    #[test]
    fn old_skins_have_two_mirrored_arms() {
        // The right arm is white at the side away from the body.
        let skin = RgbaImage::from_fn(64, 32, |x, y| match (x, y) {
            (44, 20..32) => Rgba([255, 255, 255, 255]),
            (32.., 0..16) => Rgba([0, 0, 0, 0]),
            _ => Rgba([0, 0, 0, 255]),
        });
        let picture = render_player(&skin, None, false, 0.0, (210, 365));
        let row: Vec<_> = (0..210).filter(|x| picture.get_pixel(*x, 180).0[0] == 255).collect();
        assert!(row.first() < Some(&35) && row.last() > Some(&175), "{row:?}");
    }
}
