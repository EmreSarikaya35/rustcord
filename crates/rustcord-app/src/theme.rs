//! Colors and sizes: Discord's four themes. The values of Onyx are measured
//! from the official client; the others follow its published look.

use crate::i18n::t;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui_kit::{Rgba, rgb};
use serde::{Deserialize, Serialize};

/// The themes to choose from, as Discord names and orders them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Palette {
    Light,
    /// The grey one, close to how Discord looked for years.
    Ash,
    #[default]
    Dark,
    /// Black backgrounds. Settings written before it had this name called
    /// it "midnight".
    #[serde(alias = "midnight")]
    Onyx,
}

impl Palette {
    pub const ALL: [Self; 4] = [Self::Light, Self::Ash, Self::Dark, Self::Onyx];

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => t("Light"),
            Self::Ash => t("Ash"),
            Self::Dark => t("Dark"),
            Self::Onyx => t("Onyx"),
        }
    }

    pub fn is_light(self) -> bool {
        self == Self::Light
    }

    /// The chat background and the accent, to draw the theme's swatch with.
    pub fn swatch(self) -> Rgba {
        rgb([0xfbfbfb, 0x323339, 0x1a1a1e, 0x000000][self as usize])
    }
}

static PALETTE: AtomicU8 = AtomicU8::new(Palette::Dark as u8);

/// Chooses the colors everything is drawn with from now on.
pub fn set_palette(palette: Palette) {
    PALETTE.store(palette as u8, Ordering::Relaxed);
}

/// The color for the theme in use, given the light, ash, dark and onyx one.
fn pick(colors: [u32; 4]) -> Rgba {
    let index = usize::from(PALETTE.load(Ordering::Relaxed));
    rgb(colors[index.min(colors.len() - 1)])
}

/// Behind the servers and the title bar.
pub fn bg_darkest() -> Rgba {
    pick([0xf3f3f4, 0x2c2d32, 0x121214, 0x000000])
}
pub fn bg_sidebar() -> Rgba {
    pick([0xf3f3f4, 0x2c2d32, 0x121214, 0x000000])
}
pub fn bg_chat() -> Rgba {
    pick([0xfbfbfb, 0x323339, 0x1a1a1e, 0x000000])
}
pub fn bg_hover() -> Rgba {
    pick([0xe8e8eb, 0x393a41, 0x1d1d21, 0x141416])
}
pub fn bg_selected() -> Rgba {
    pick([0xdcdce0, 0x43444b, 0x2a2a2f, 0x242426])
}
pub fn bg_code() -> Rgba {
    pick([0xf0f0f2, 0x2c2d32, 0x121214, 0x0c0c0c])
}
pub fn text() -> Rgba {
    pick([0x2f3035, 0xdfe0e2, 0xdfe0e2, 0xdfe0e2])
}
pub fn text_bright() -> Rgba {
    pick([0x151517, 0xfbfbfb, 0xfbfbfb, 0xffffff])
}
pub fn text_muted() -> Rgba {
    pick([0x5f606a, 0x9b9ca3, 0x94959c, 0x868790])
}
pub fn accent() -> Rgba {
    pick([0x5865f2, 0x5865f2, 0x5865f2, 0x5865f2])
}
pub fn link() -> Rgba {
    pick([0x006ce7, 0x7bb0f5, 0x7bb0f5, 0x7bb0f5])
}
pub fn mention_bg() -> Rgba {
    pick([0xe0e3ff, 0x3c4270, 0x2c3160, 0x2c3160])
}
pub fn mention_text() -> Rgba {
    pick([0x4752c4, 0xc9cdfb, 0xc9cdfb, 0xc9cdfb])
}
pub fn danger() -> Rgba {
    pick([0xda373c, 0xf23f43, 0xf23f43, 0xf23f43])
}
pub fn online() -> Rgba {
    pick([0x2d9d55, 0x43a25a, 0x43a25a, 0x43a25a])
}
pub fn offline() -> Rgba {
    pick([0x84858d, 0x84858d, 0x84858d, 0x84858d])
}
/// Menus, dialogs and whatever else floats above the app.
pub fn bg_floating() -> Rgba {
    pick([0xffffff, 0x393a41, 0x242429, 0x121213])
}
pub fn bg_input() -> Rgba {
    pick([0xffffff, 0x393a41, 0x222327, 0x0c0c0c])
}
pub fn bg_mentioned() -> Rgba {
    pick([0xfdf3dc, 0x444037, 0x2f2a1c, 0x2b2719])
}
/// The thin lines between the parts of the window.
pub fn divider() -> Rgba {
    pick([0xe1e1e4, 0x414249, 0x28282d, 0x1e1e20])
}
pub fn bg_user_panel() -> Rgba {
    pick([0xffffff, 0x26272b, 0x202024, 0x0c0c0c])
}
pub fn bg_message_hover() -> Rgba {
    pick([0xf3f3f4, 0x2f3036, 0x1e1e23, 0x0a0a0b])
}
pub fn warning() -> Rgba {
    pick([0xc98a00, 0xf0b232, 0xf0b232, 0xf0b232])
}
/// A server without a picture, and other round or square placeholders.
pub fn bg_tile() -> Rgba {
    pick([0xe3e3e6, 0x3a3b42, 0x28292f, 0x28292f])
}
/// A card on the page, such as one of "Active Now".
pub fn bg_card() -> Rgba {
    pick([0xffffff, 0x393a41, 0x202024, 0x0c0c0c])
}
/// A quiet button drawn on the sidebar, such as the one that finds chats.
pub fn bg_button() -> Rgba {
    pick([0xe6e6e9, 0x26272b, 0x1d1d21, 0x121213])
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
pub const CHANNEL_LIST_WIDTH: f32 = 304.0;
pub const AVATAR_SIZE: f32 = 40.0;
pub const SIDE_PANEL_WIDTH: f32 = 240.0;
/// The strip at the top that names what is shown and moves the window.
pub const TITLE_BAR_HEIGHT: f32 = 32.0;
/// The header above the chat, the friends and the channel list.
pub const HEADER_HEIGHT: f32 = 48.0;
pub const ACTIVE_NOW_WIDTH: f32 = 358.0;
