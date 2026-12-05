//! Colors and sizes. Palettes close to the familiar ones.

use std::sync::atomic::{AtomicU8, Ordering};

use gpui_kit::{Rgba, rgb};
use serde::{Deserialize, Serialize};

/// The sets of colors to choose from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Palette {
    #[default]
    Dark,
    Light,
    /// Black backgrounds, for screens that turn black pixels off.
    Midnight,
}

impl Palette {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::Midnight];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::Midnight => "Midnight",
        }
    }
}

static PALETTE: AtomicU8 = AtomicU8::new(0);

/// Chooses the colors everything is drawn with from now on.
pub fn set_palette(palette: Palette) {
    PALETTE.store(palette as u8, Ordering::Relaxed);
}

/// The color for the palette in use, given the dark, light and midnight one.
fn pick(colors: [u32; 3]) -> Rgba {
    let index = usize::from(PALETTE.load(Ordering::Relaxed));
    rgb(colors[index.min(colors.len() - 1)])
}

pub fn bg_darkest() -> Rgba {
    pick([0x1e1f22, 0xe3e5e8, 0x000000])
}
pub fn bg_sidebar() -> Rgba {
    pick([0x2b2d31, 0xf2f3f5, 0x0e0e10])
}
pub fn bg_chat() -> Rgba {
    pick([0x313338, 0xffffff, 0x070709])
}
pub fn bg_hover() -> Rgba {
    pick([0x35373c, 0xe6e7ea, 0x1a1b1f])
}
pub fn bg_selected() -> Rgba {
    pick([0x404249, 0xd7d9dd, 0x26272c])
}
pub fn bg_code() -> Rgba {
    pick([0x2b2d31, 0xf2f3f5, 0x111214])
}
pub fn text() -> Rgba {
    pick([0xdbdee1, 0x313338, 0xdbdee1])
}
pub fn text_bright() -> Rgba {
    pick([0xf2f3f5, 0x060607, 0xffffff])
}
pub fn text_muted() -> Rgba {
    pick([0x949ba4, 0x5c5e66, 0x949ba4])
}
pub fn accent() -> Rgba {
    pick([0x5865f2, 0x5865f2, 0x5865f2])
}
pub fn link() -> Rgba {
    pick([0x00a8fc, 0x006ce7, 0x00a8fc])
}
pub fn mention_bg() -> Rgba {
    pick([0x3c4270, 0xe0e3ff, 0x2c3160])
}
pub fn mention_text() -> Rgba {
    pick([0xc9cdfb, 0x4752c4, 0xc9cdfb])
}
pub fn danger() -> Rgba {
    pick([0xf23f43, 0xda373c, 0xf23f43])
}
pub fn online() -> Rgba {
    pick([0x23a55a, 0x23a55a, 0x23a55a])
}
pub fn offline() -> Rgba {
    pick([0x80848e, 0x80848e, 0x80848e])
}
pub fn bg_floating() -> Rgba {
    pick([0x111214, 0xffffff, 0x18191c])
}
pub fn bg_input() -> Rgba {
    pick([0x383a40, 0xebedef, 0x1a1b1f])
}
pub fn bg_mentioned() -> Rgba {
    pick([0x444037, 0xfdf3dc, 0x2b2719])
}
pub fn divider() -> Rgba {
    pick([0x3f4147, 0xdcdde1, 0x26272c])
}
pub fn bg_user_panel() -> Rgba {
    pick([0x232428, 0xebedef, 0x050506])
}
pub fn bg_message_hover() -> Rgba {
    pick([0x2e3035, 0xf5f5f6, 0x101113])
}
pub fn warning() -> Rgba {
    pick([0xf0b232, 0xc98a00, 0xf0b232])
}
/// Text on a colored button or badge, whatever the palette.
pub fn on_color() -> Rgba {
    rgb(0xffffff)
}

/// Background colors for avatars drawn as initials.
const AVATAR_COLORS: [u32; 6] = [0x5865f2, 0x3ba55d, 0xfaa81a, 0xed4245, 0xeb459e, 0x747f8d];

pub fn avatar_color(seed: u64) -> Rgba {
    // Ids created close together differ only in their low bits; mix them so
    // neighbors get different colors.
    let mixed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
    rgb(AVATAR_COLORS[(mixed % AVATAR_COLORS.len() as u64) as usize])
}

pub const GUILD_BAR_WIDTH: f32 = 72.0;
pub const CHANNEL_LIST_WIDTH: f32 = 240.0;
pub const AVATAR_SIZE: f32 = 40.0;
pub const SIDE_PANEL_WIDTH: f32 = 240.0;
