//! Minecraft's own pictures of items and blocks, for the look of instances.
//!
//! They belong to Mojang, so they are not part of the launcher. They come from the game's file,
//! which everybody who plays needs anyway.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use image::imageops::{self, FilterType};
use image::{ImageFormat, RgbaImage};
use serde_json::{Map, Value};
use xcvoxel_core::{McVersion, ZipReader, in_parallel};
use xcvoxel_launch::client_file;
use xcvoxel_meta::{MojangMetaClient, VersionDetails};
use xcvoxel_net::DownloadProgress;

use crate::error::{AppError, AppResult, blocking};
use crate::instances::icon_file_name;
use crate::launcher::Launcher;
use crate::render::{Face, View, draw, scaled, unfold};

/// First version whose file describes how items look.
const FIRST_VERSION: &str = "1.21.4";
/// Pixels per side in a list, and of a picture that is kept.
const SMALL: u32 = 64;
const LARGE: u32 = 128;
/// Seconds the names in another language are kept.
const KEEP_NAMES: i64 = 90 * 24 * 60 * 60;
/// Green of grass and leaves, which the game chooses by the biome.
const GRASS: i64 = 0x7C_BD_6B;

/// Items that make good icons and come first.
const FAVORITES: &str = "grass_block crafting_table furnace chest ender_chest bookshelf tnt \
    diamond_ore diamond emerald netherite_ingot diamond_sword diamond_pickaxe bow \
    enchanted_golden_apple ender_pearl ender_eye nether_star blaze_powder totem_of_undying elytra \
    redstone observer sticky_piston command_block beacon end_crystal creeper_head \
    skeleton_skull zombie_head player_head beehive carved_pumpkin melon campfire lantern map \
    compass clock";

/// Something from the game that an instance can wear.
pub struct GamePicture {
    /// `minecraft:<item>` for an item, `texture:<name>` for the side of a block.
    pub key: String,
    pub name: String,
    pub picture: RgbaImage,
}

impl Launcher {
    /// File of the newest Minecraft version that was loaded so far.
    fn game_file(&self) -> Option<PathBuf> {
        let first = FIRST_VERSION.parse::<McVersion>().ok()?;
        let folders = fs::read_dir(self.paths().cache_dir().join("versions")).ok()?.flatten();
        let versions = folders.filter_map(|folder| folder.file_name().to_str()?.parse().ok());
        versions
            .filter(|version: &McVersion| version.is_stable() && *version >= first)
            .filter_map(|version| Some((client_file(self.paths(), version.raw()).ok()?, version)))
            .filter(|(file, _)| file.is_file())
            .max_by(|(_, a), (_, b)| a.cmp(b))
            .map(|(file, _)| file)
    }

    /// All pictures of the game, items first. Loads the game's file if there is none yet.
    pub async fn game_pictures(
        &self,
        on_progress: impl Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    ) -> AppResult<Vec<GamePicture>> {
        let file = match self.game_file() {
            Some(file) => file,
            None => {
                let newest = self.newest_game().await.map_err(|_| AppError::NoGameFile)?;
                self.client_jar(&newest, on_progress).await?
            }
        };
        let draw = blocking(move || {
            let game = GameFile::open(&file)?;
            Ok((game.all(), game.json("lang/en_us").unwrap_or_default()))
        });
        let (names, drawn) = tokio::join!(self.game_names(), draw);
        let (names, (mut pictures, english)) = (names.unwrap_or_default(), drawn?);
        for picture in &mut pictures {
            let id = picture.key.split_once(':').map_or("", |(_, id)| id);
            let keys = ["item", "block"].map(|kind| format!("{kind}.minecraft.{id}"));
            let known = keys.iter().find_map(|key| names.get(key)?.as_str());
            let known = known.or_else(|| keys.iter().find_map(|key| english[key].as_str()));
            picture.name = known.map_or_else(|| id.replace('_', " "), str::to_string);
        }
        let favorites: Vec<_> = FAVORITES.split_whitespace().collect();
        pictures.sort_by_cached_key(|GamePicture { key, name, .. }| {
            let item = key.strip_prefix("minecraft:");
            let place = favorites.iter().position(|id| item == Some(id));
            (item.is_none(), place.unwrap_or(favorites.len()), name.to_lowercase(), key.clone())
        });
        Ok(pictures)
    }

    async fn newest_game(&self) -> AppResult<VersionDetails> {
        let (meta, net) = (MojangMetaClient::new(), self.net());
        let newest = meta.fetch_manifest(net).await?.latest.release;
        Ok(meta.fetch_version_details(net, &newest).await?)
    }

    /// Names of items in the language of the launcher. The game's file only has English ones.
    async fn game_names(&self) -> AppResult<Map<String, Value>> {
        let locale = self.config().locale;
        if locale == "en" {
            return Ok(Map::new());
        }
        let (meta, newest) = (MojangMetaClient::new(), self.newest_game().await?);
        let objects = meta.fetch_asset_index(self.net(), &newest.asset_index).await?.objects;
        let start = format!("minecraft/lang/{locale}_");
        let mut found: Vec<_> =
            objects.iter().filter(|(name, _)| name.starts_with(&start)).collect();
        // `de_de` before `de_at`.
        found.sort_by_key(|(name, _)| (!name.ends_with(&format!("_{locale}.json")), *name));
        let Some((_, object)) = found.first() else {
            return Ok(Map::new());
        };
        let url = object.download_url();
        Ok(self.net().get_json_cached(&url, KEEP_NAMES, Some(&object.hash)).await?)
    }

    /// Save the picture of a key, so it shows without the game's file.
    pub fn keep_game_picture(&self, key: &str) -> AppResult<()> {
        let file = self.game_file().ok_or(AppError::NoGameFile)?;
        self.save_game_picture(&GameFile::open(&file)?, key)
    }

    fn save_game_picture(&self, game: &GameFile, key: &str) -> AppResult<()> {
        let missing = || AppError::NoGameFile;
        let picture = match key.split_once(':').ok_or_else(missing)? {
            ("minecraft", item) => game.item(item, LARGE),
            (_, name) => game.texture(&format!("block/{name}")),
        };
        let path = self.paths().icons_dir().join(icon_file_name(key).ok_or_else(missing)?);
        let picture = picture.ok_or_else(missing)?;
        picture
            .save_with_format(&path, ImageFormat::Png)
            .map_err(|err| AppError::Other(format!("could not write {}: {err}", path.display())))
    }

    /// Draw pictures of the game that instances use but that are not saved yet, because the
    /// game's file was not there. Returns the keys of the new ones.
    pub fn draw_missing_pictures(&self) -> Vec<String> {
        let instances = self.db().list_instances().unwrap_or_default();
        let mut missing: Vec<String> = instances
            .into_iter()
            .flat_map(|inst| [inst.icon_key, inst.plate, inst.banner])
            .chain(["minecraft:grass_block".to_string()])
            .filter(|key| key.starts_with("minecraft:") || key.starts_with("texture:"))
            .filter(|key| self.icon_file(key).is_none())
            .collect();
        missing.sort_unstable();
        missing.dedup();
        if !missing.is_empty() {
            let game = self.game_file().and_then(|file| GameFile::open(&file).ok());
            let Some(game) = game else {
                return Vec::new();
            };
            missing.retain(|key| self.save_game_picture(&game, key).is_ok());
        }
        missing
    }
}

/// Where the game's file has its pictures, and what of that is needed.
const ASSETS: &str = "assets/minecraft/";
const NEEDED: [&str; 6] =
    ["items/", "models/", "textures/block/", "textures/item/", "textures/entity/", "lang/en_us"];

/// Models and textures from the game's file.
struct GameFile(HashMap<String, Vec<u8>>);

/// How an item is put together, with everything it takes over from its parents.
#[derive(Default)]
struct Model {
    textures: Map<String, Value>,
    /// Boxes. Items without any are flat.
    elements: Vec<Value>,
    /// Angles in the inventory.
    angles: Option<[f32; 3]>,
}

fn plain(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

fn numbers<const N: usize>(value: &Value) -> Option<[f32; N]> {
    let numbers = value.as_array()?.iter().map(|n| n.as_f64().map(|n| n as f32));
    numbers.collect::<Option<Vec<_>>>()?.try_into().ok()
}

/// What an item shows while nobody uses it.
fn parts(definition: &Value) -> Vec<&Value> {
    match plain(definition["type"].as_str().unwrap_or_default()) {
        "model" | "special" => vec![definition],
        "composite" => {
            definition["models"].as_array().into_iter().flatten().flat_map(parts).collect()
        }
        "condition" => parts(&definition["on_false"]),
        "" => Vec::new(),
        _ => {
            let first = |list: &str| definition[list].get(0).map(|entry| &entry["model"]);
            let model = definition.get("fallback").or(first("cases")).or(first("entries"));
            model.map(parts).unwrap_or_default()
        }
    }
}

/// Color of a part that has none in its texture.
fn tint(part: &Value, face: &Value) -> [f32; 3] {
    let tint = face["tintindex"].as_u64().map(|ix| &part["tints"][ix as usize]);
    let color = tint.and_then(|tint| match plain(tint["type"].as_str()?) {
        "grass" => Some(GRASS),
        _ => tint["value"].as_i64().or(tint["default"].as_i64()),
    });
    let [_, r, g, b] = color.map_or([255; 4], |color| (color as u32).to_be_bytes());
    [r, g, b].map(|part| f32::from(part) / 255.0)
}

/// Items the game draws like creatures: their texture and boxes.
fn boxes(part: &Value) -> Option<(String, Vec<Face>)> {
    let model = &part["model"];
    let texture = plain(model["texture"].as_str().unwrap_or_default());
    // These stand on their head in their texture.
    let turned = |mut faces: Vec<Face>| {
        faces.iter_mut().flat_map(|face| &mut face.shape).for_each(|[x, y, _]| {
            (*x, *y) = (-*x, -*y);
        });
        faces
    };
    let head =
        |grow| unfold([-4., -4., -4.], [8.; 3], [if grow > 0. { 32. } else { 0. }, 0.], grow);
    let (texture, faces) = match plain(model["type"].as_str()?) {
        "chest" => {
            let boxes = [
                unfold([-15., -10., 1.], [14., 10., 14.], [0., 19.], 0.),
                unfold([-15., -14., 1.], [14., 5., 14.], [0., 0.], 0.),
                unfold([-9., -11., 15.], [2., 4., 1.], [0., 0.], 0.),
            ];
            (format!("chest/{texture}"), turned(boxes.concat()))
        }
        "shulker_box" => {
            let lid = unfold([-8., 4., -8.], [16., 12., 16.], [0., 0.], 0.);
            let base = unfold([-8., 0., -8.], [16., 8., 16.], [0., 28.], 0.);
            (format!("shulker/{texture}"), [lid, base].concat())
        }
        "player_head" => ("player/wide/steve".to_string(), [head(0.), head(0.25)].concat()),
        "head" => match model["kind"].as_str()? {
            "creeper" => ("creeper/creeper".to_string(), head(0.)),
            "zombie" => ("zombie/zombie".to_string(), head(0.)),
            kind @ ("skeleton" | "wither_skeleton") => (format!("skeleton/{kind}"), head(0.)),
            _ => return None,
        },
        _ => return None,
    };
    Some((format!("entity/{texture}"), faces))
}

/// Name of a side, its shape and its usual place in the texture.
type Side = (&'static str, [[f32; 3]; 3], [f32; 4]);

fn sides([from, to]: [[f32; 3]; 2]) -> [Side; 6] {
    let ([x0, y0, z0], [x1, y1, z1]) = (from, to);
    let (dx, dy, dz) = (x1 - x0, y1 - y0, z1 - z0);
    let (top, bottom) = (16. - y1, 16. - y0);
    [
        ("up", [[x0, y1, z0], [dx, 0., 0.], [0., 0., dz]], [x0, z0, x1, z1]),
        ("down", [[x0, y0, z1], [dx, 0., 0.], [0., 0., -dz]], [x0, 16. - z1, x1, 16. - z0]),
        ("north", [[x1, y1, z0], [-dx, 0., 0.], [0., -dy, 0.]], [16. - x1, top, 16. - x0, bottom]),
        ("south", [[x0, y1, z1], [dx, 0., 0.], [0., -dy, 0.]], [x0, top, x1, bottom]),
        ("west", [[x0, y1, z0], [0., 0., dz], [0., -dy, 0.]], [z0, top, z1, bottom]),
        ("east", [[x1, y1, z1], [0., 0., -dz], [0., -dy, 0.]], [16. - z1, top, 16. - z0, bottom]),
    ]
}

/// Draw faces as large as they fit, with the light of the inventory from the upper left.
fn draw_fitting(mut faces: Vec<Face>, images: &[RgbaImage], view: View, size: u32) -> RgbaImage {
    faces.retain_mut(|face| {
        let [_, [ax, ay, az], [bx, by, bz]] = face.shape;
        let [x, y, z] = view.turn([by * az - bz * ay, bz * ax - bx * az, bx * ay - by * ax]);
        let upright = ay != 0.0 || by != 0.0;
        let shade = match (upright, y > 0.0, x < 0.0) {
            (false, true, _) => 1.0,
            (false, false, _) => 0.5,
            (true, _, true) => 0.8,
            (true, _, false) => 0.6,
        };
        face.light = face.light.map(|light| light * shade);
        z > 0.0
    });
    let corners = faces.iter().flat_map(|face| {
        let [origin, right, down] = face.shape.map(|point| view.turn(point));
        [(0., 0.), (1., 0.), (0., 1.), (1., 1.)]
            .map(|(s, t)| [0, 1].map(|axis| origin[axis] + s * right[axis] + t * down[axis]))
    });
    let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for corner in corners {
        for axis in [0, 1] {
            low[axis] = low[axis].min(corner[axis]);
            high[axis] = high[axis].max(corner[axis]);
        }
    }
    // Drawn larger first, which makes smooth edges.
    let canvas = size * 2;
    let half = canvas as f32 / 2.0;
    let scale = canvas as f32 * 0.98 / (high[0] - low[0]).max(high[1] - low[1]);
    let center = [half - (low[0] + high[0]) / 2.0 * scale, half + (low[1] + high[1]) / 2.0 * scale];
    let images: Vec<_> = images.iter().collect();
    let large = draw(&faces, &images, view, center, scale, (canvas, canvas));
    scaled(large, (size, size), FilterType::Triangle)
}

impl GameFile {
    fn open(file: &Path) -> AppResult<Self> {
        let mut zip = ZipReader::open(file)?;
        let is_needed = |name: &&str| {
            let name = name.strip_prefix(ASSETS).unwrap_or_default();
            NEEDED.iter().any(|start| name.starts_with(start))
        };
        let names: Vec<_> = zip.files().filter(is_needed).map(str::to_string).collect();
        let read = |name: String| Ok((name[ASSETS.len()..].to_string(), zip.read(&name)?));
        names.into_iter().map(read).collect::<AppResult<_>>().map(Self)
    }

    fn json(&self, name: &str) -> Option<Value> {
        serde_json::from_slice(self.0.get(&format!("{name}.json"))?).ok()
    }

    /// A texture, or its first picture if it moves.
    fn texture(&self, name: &str) -> Option<RgbaImage> {
        let raw = self.0.get(&format!("textures/{}.png", plain(name)))?;
        let texture = image::load_from_memory_with_format(raw, ImageFormat::Png).ok()?;
        let width = texture.width();
        let is_film = texture.height() > width && texture.height().is_multiple_of(width);
        Some(if is_film { texture.crop_imm(0, 0, width, width) } else { texture }.into_rgba8())
    }

    fn model(&self, name: &str) -> Model {
        let mut model = Model::default();
        let mut next = Some(name.to_string());
        while let Some(json) = next.and_then(|name| self.json(&format!("models/{}", plain(&name))))
        {
            for (name, texture) in json["textures"].as_object().into_iter().flatten() {
                model.textures.entry(name).or_insert(texture.clone());
            }
            if model.elements.is_empty() {
                model.elements = json["elements"].as_array().cloned().unwrap_or_default();
            }
            model.angles = model.angles.or(numbers(&json["display"]["gui"]["rotation"]));
            next = json["parent"].as_str().map(str::to_string);
        }
        model
    }

    /// The texture a face names, maybe through other names.
    fn face_texture(&self, model: &Model, name: &str) -> Option<RgbaImage> {
        let mut name = name.to_string();
        for _ in 0..8 {
            let Some(key) = name.strip_prefix('#') else {
                return self.texture(&name);
            };
            let value = model.textures.get(key)?;
            name = value.as_str().or(value["sprite"].as_str())?.to_string();
        }
        None
    }

    /// Draw an item like in the inventory.
    fn item(&self, name: &str, size: u32) -> Option<RgbaImage> {
        let definition = self.json(&format!("items/{name}"))?;
        let (mut faces, mut images, mut angles) = (Vec::new(), Vec::new(), None);
        for part in parts(&definition["model"]) {
            if let Some((texture, boxes)) = boxes(part) {
                images.push(self.texture(&texture)?);
                faces.extend(boxes.into_iter().map(|face| Face { light: [1.0; 3], ..face }));
                angles = Some([30., -45., 0.]);
                continue;
            }
            let model = self.model(part["model"].as_str()?);
            if model.elements.is_empty() {
                return self.flat_item(&model, part, size);
            }
            angles = angles.or(model.angles);
            let mut known = HashMap::new();
            for element in &model.elements {
                let sides = sides([numbers(&element["from"])?, numbers(&element["to"])?]);
                for (side, shape, place) in sides {
                    let face = &element["faces"][side];
                    let Some(texture) = face["texture"].as_str() else {
                        continue;
                    };
                    let image = match known.get(texture) {
                        Some(image) => *image,
                        None => {
                            images.push(self.face_texture(&model, texture)?);
                            known.insert(texture, images.len() - 1);
                            images.len() - 1
                        }
                    };
                    let [u0, v0, u1, v1] = numbers(&face["uv"]).unwrap_or(place).map(|n| n / 16.0);
                    let mut corners = [[u0, v0], [u0, v1], [u1, v1], [u1, v0]];
                    corners.rotate_left(face["rotation"].as_u64().unwrap_or(0) as usize / 90 % 4);
                    let [origin, below, _, beside] = corners;
                    let edge = |to: [f32; 2]| [to[0] - origin[0], to[1] - origin[1]];
                    let texture = [origin, edge(beside), edge(below)];
                    faces.push(Face { shape, texture, image, light: tint(part, face) });
                }
            }
        }
        if faces.is_empty() {
            return None;
        }
        let [pitch, yaw, _] = angles.unwrap_or([30., 225., 0.]).map(f32::to_radians);
        Some(draw_fitting(faces, &images, View::new(yaw, pitch), size))
    }

    /// Items that are a stack of pictures.
    fn flat_item(&self, model: &Model, part: &Value, size: u32) -> Option<RgbaImage> {
        let mut picture = self.face_texture(model, "#layer0")?;
        for layer in 0..5 {
            let Some(mut texture) = self.face_texture(model, &format!("#layer{layer}")) else {
                break;
            };
            let light = tint(part, &serde_json::json!({ "tintindex": layer }));
            for pixel in texture.pixels_mut() {
                for (color, light) in pixel.0.iter_mut().zip(light) {
                    *color = (f32::from(*color) * light) as u8;
                }
            }
            match layer {
                0 => picture = texture,
                _ => imageops::overlay(&mut picture, &texture, 0, 0),
            }
        }
        Some(imageops::resize(&picture, size, size, FilterType::Nearest))
    }

    /// The picture of a file, if it describes an item or is the full side of a block.
    fn picture(&self, file: &str) -> Option<GamePicture> {
        let id = |folder: &str, end: &str| {
            file.strip_prefix(folder)?.strip_suffix(end).filter(|id| !id.contains('/'))
        };
        let (key, picture) = if let Some(id) = id("items/", ".json") {
            (format!("minecraft:{id}"), self.item(id, SMALL)?)
        } else {
            let id = id("textures/block/", ".png")?;
            let texture = self.texture(&format!("block/{id}"))?;
            if texture.dimensions() != (16, 16) || texture.pixels().any(|pixel| pixel.0[3] < 255) {
                return None;
            }
            let larger = imageops::resize(&texture, SMALL, SMALL, FilterType::Nearest);
            (format!("texture:{id}"), larger)
        };
        Some(GamePicture { key, name: String::new(), picture })
    }

    fn all(&self) -> Vec<GamePicture> {
        let files: Vec<_> = self.0.keys().collect();
        in_parallel(&files, |part| part.iter().filter_map(|file| self.picture(file)).collect())
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use xcvoxel_core::ZipBuilder;

    use super::*;

    fn png(pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let picture = RgbaImage::from_fn(16, 16, |x, y| Rgba(pixel(x, y)));
        picture.write_to(&mut bytes, ImageFormat::Png).expect("png");
        bytes.into_inner()
    }

    fn game(dir: &std::path::Path, files: &[(&str, Vec<u8>)]) -> GameFile {
        let path = dir.join("game.jar");
        let mut zip = ZipBuilder::create(&path).expect("jar");
        for (name, bytes) in files {
            zip.add_bytes(&format!("assets/minecraft/{name}"), bytes).expect("entry");
        }
        zip.finish().expect("jar");
        GameFile::open(&path).expect("game")
    }

    #[test]
    fn blocks_show_three_sides_and_the_light_comes_from_the_left() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let sides = |[r, g, b]: [u8; 3]| png(move |_, _| [r, g, b, 255]);
        let game = game(
            tmp.path(),
            &[
                ("items/lamp.json", br#"{"model": {"type": "minecraft:select", "cases": [],
                    "fallback": {"type": "minecraft:model", "model": "minecraft:block/lamp"}}}"#.to_vec()),
                ("models/block/lamp.json", br##"{"parent": "block/cube",
                    "textures": {"top": "block/top", "side": "#all", "all": "minecraft:block/side"}}"##.to_vec()),
                ("models/block/cube.json", br##"{"elements": [{"from": [0, 0, 0], "to": [16, 16, 16],
                    "faces": {"up": {"texture": "#top"}, "north": {"texture": "#side"},
                              "east": {"texture": "#side"}, "down": {"texture": "#top"}}}]}"##.to_vec()),
                ("textures/block/top.png", sides([200, 0, 0])),
                ("textures/block/side.png", sides([0, 0, 200])),
            ],
        );
        let lamp = game.item("lamp", 64).expect("picture");
        let color = |x, y| lamp.get_pixel(x, y).0;
        assert_eq!(color(0, 0)[3], 0);
        assert_eq!(color(32, 16), [200, 0, 0, 255]);
        assert_eq!((color(14, 40), color(50, 40)), ([0, 0, 160, 255], [0, 0, 120, 255]));
        assert!(game.item("unknown", 64).is_none());
    }

    #[test]
    fn flat_items_are_stacked_and_colored() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let game = game(
            tmp.path(),
            &[
                (
                    "items/potion.json",
                    br#"{"model": {"type": "minecraft:model", "model": "item/potion",
                    "tints": [{"type": "minecraft:constant", "value": -16711936}]}}"#
                        .to_vec(),
                ),
                (
                    "models/item/potion.json",
                    br#"{"parent": "item/generated",
                    "textures": {"layer0": "item/fluid", "layer1": "item/bottle"}}"#
                        .to_vec(),
                ),
                ("textures/item/fluid.png", png(|_, _| [255; 4])),
                (
                    "textures/item/bottle.png",
                    png(|x, _| if x == 0 { [9, 9, 9, 255] } else { [0; 4] }),
                ),
            ],
        );
        let potion = game.item("potion", 32).expect("picture");
        assert_eq!(potion.get_pixel(1, 5).0, [9, 9, 9, 255]);
        assert_eq!(potion.get_pixel(2, 5).0, [0, 255, 0, 255]);
    }
}
