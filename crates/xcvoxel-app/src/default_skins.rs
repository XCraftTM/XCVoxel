//! The skins that come with Minecraft.
//!
//! They belong to Mojang, so they are not part of the launcher. It loads them from Mojang's server.

use uuid::Uuid;

const TEXTURES: &str = "https://textures.minecraft.net/texture/";

/// A character, with one texture for each width of the arms.
#[derive(Debug, PartialEq, Eq)]
pub struct DefaultSkin {
    pub name: &'static str,
    /// How the character usually looks.
    pub slim: bool,
    wide_texture: &'static str,
    slim_texture: &'static str,
}

/// In the order of the game, which [`default_skin`] depends on.
pub static DEFAULT_SKINS: [DefaultSkin; 9] = [
    DefaultSkin {
        name: "Alex",
        slim: true,
        wide_texture: "1abc803022d8300ab7578b189294cce39622d9a404cdc00d3feacfdf45be6981",
        slim_texture: "46acd06e8483b176e8ea39fc12fe105eb3a2a4970f5100057e9d84d4b60bdfa7",
    },
    DefaultSkin {
        name: "Ari",
        slim: false,
        wide_texture: "4c05ab9e07b3505dc3ec11370c3bdce5570ad2fb2b562e9b9dd9cf271f81aa44",
        slim_texture: "6ac6ca262d67bcfb3dbc924ba8215a18195497c780058a5749de674217721892",
    },
    DefaultSkin {
        name: "Efe",
        slim: true,
        wide_texture: "daf3d88ccb38f11f74814e92053d92f7728ddb1a7955652a60e30cb27ae6659f",
        slim_texture: "fece7017b1bb13926d1158864b283b8b930271f80a90482f174cca6a17e88236",
    },
    DefaultSkin {
        name: "Kai",
        slim: false,
        wide_texture: "e5cdc3243b2153ab28a159861be643a4fc1e3c17d291cdd3e57a7f370ad676f3",
        slim_texture: "226c617fde5b1ba569aa08bd2cb6fd84c93337532a872b3eb7bf66bdd5b395f8",
    },
    DefaultSkin {
        name: "Makena",
        slim: true,
        wide_texture: "dc0fcfaf2aa040a83dc0de4e56058d1bbb2ea40157501f3e7d15dc245e493095",
        slim_texture: "7cb3ba52ddd5cc82c0b050c3f920f87da36add80165846f479079663805433db",
    },
    DefaultSkin {
        name: "Noor",
        slim: true,
        wide_texture: "90e75cd429ba6331cd210b9bd19399527ee3bab467b5a9f61cb8a27b177f6789",
        slim_texture: "6c160fbd16adbc4bff2409e70180d911002aebcfa811eb6ec3d1040761aea6dd",
    },
    DefaultSkin {
        name: "Steve",
        slim: false,
        wide_texture: "31f477eb1a7beee631c2ca64d06f8f68fa93a3386d04452ab27f43acdf1b60cb",
        slim_texture: "d5c4ee5ce20aed9e33e866c66caa37178606234b3721084bf01d13320fb2eb3f",
    },
    DefaultSkin {
        name: "Sunny",
        slim: false,
        wide_texture: "a3bd16079f764cd541e072e888fe43885e711f98658323db0f9a6045da91ee7a",
        slim_texture: "b66bc80f002b10371e2fa23de6f230dd5e2f3affc2e15786f65bc9be4c6eb71a",
    },
    DefaultSkin {
        name: "Zuri",
        slim: false,
        wide_texture: "f5dddb41dcafef616e959c2817808e0be741c89ffbfed39134a13e75b811863d",
        slim_texture: "eee522611005acf256dbd152e992c60c0bb7978cb0f3127807700e478ad97664",
    },
];

impl DefaultSkin {
    pub fn url(&self, slim: bool) -> String {
        format!("{TEXTURES}{}", if slim { self.slim_texture } else { self.wide_texture })
    }

    /// Which character the address of a texture belongs to, as position and "slim arms".
    pub fn find(url: &str) -> Option<(usize, bool)> {
        let texture = url.rsplit('/').next()?;
        DEFAULT_SKINS.iter().enumerate().find_map(|(ix, skin)| match texture {
            _ if texture == skin.wide_texture => Some((ix, false)),
            _ if texture == skin.slim_texture => Some((ix, true)),
            _ => None,
        })
    }
}

/// How the game (since 1.19.3) shows players without a skin of their own, as position in
/// [`DEFAULT_SKINS`] and "slim arms".
pub fn default_skin(player: Uuid) -> (usize, bool) {
    let (high, low) = player.as_u64_pair();
    let mixed = high ^ low;
    // The hash code that Java gives to an UUID.
    let hash = ((mixed >> 32) as u32 ^ mixed as u32) as i32;
    let count = DEFAULT_SKINS.len();
    let index = hash.rem_euclid(2 * count as i32) as usize;
    (index % count, index < count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn players_look_like_in_the_game() {
        // Computed with Java: Math.floorMod(uuid.hashCode(), 18)
        for (player, index) in [
            ("9c22a2c4-6e9f-355d-9baf-a6e29a9dbb91", 10),
            ("b50ad385-829d-3141-a216-7e7d7539ba7f", 4),
            ("5627dd98-e6be-3c21-b8a8-e92344183641", 11),
            ("a01e3843-e521-3998-958a-f459800e4d11", 13),
            ("4d258a81-2358-3084-8166-05b9faccad80", 2),
        ] {
            let player = Uuid::parse_str(player).expect("uuid");
            assert_eq!(default_skin(player), (index % 9, index < 9), "{player}");
        }
    }

    #[test]
    fn textures_lead_back_to_their_character() {
        for (ix, skin) in DEFAULT_SKINS.iter().enumerate() {
            for slim in [false, true] {
                assert_eq!(DefaultSkin::find(&skin.url(slim)), Some((ix, slim)));
            }
        }
        let steve = "http://textures.minecraft.net/texture/31f477eb1a7beee631c2ca64d06f8f68fa93a3386d04452ab27f43acdf1b60cb";
        assert_eq!(DefaultSkin::find(steve).map(|(ix, _)| DEFAULT_SKINS[ix].name), Some("Steve"));
        assert_eq!(DefaultSkin::find("https://textures.minecraft.net/texture/abc"), None);
    }
}
