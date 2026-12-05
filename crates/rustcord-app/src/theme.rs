//! Colors and sizes: Discord's four themes, as measured from the official
//! client. Its translucent greys are written here already laid over the
//! surface they sit on.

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
    pick([0xe8e8ea, 0x25262a, 0x070709, 0x000000])
}
pub fn bg_sidebar() -> Rgba {
    pick([0xfbfbfb, 0x323339, 0x1a1a1e, 0x000000])
}
pub fn bg_chat() -> Rgba {
    pick([0xffffff, 0x393a41, 0x222327, 0x101013])
}
pub fn bg_hover() -> Rgba {
    pick([0xefeff0, 0x3e3f45, 0x29292d, 0x121213])
}
pub fn bg_selected() -> Rgba {
    pick([0xe3e3e5, 0x46474d, 0x333338, 0x242426])
}
pub fn bg_code() -> Rgba {
    pick([0xf8f9fe, 0x3b3d4f, 0x262837, 0x161725])
}
pub fn text() -> Rgba {
    pick([0x2e2e34, 0xf3f3f4, 0xefeff1, 0xd4d5d8])
}
pub fn text_bright() -> Rgba {
    pick([0x28282d, 0xffffff, 0xfbfbfb, 0xdcdcdf])
}
pub fn text_muted() -> Rgba {
    pick([0x6c6d76, 0xabacb2, 0x96979e, 0x81828a])
}
pub fn accent() -> Rgba {
    pick([0x5865f2, 0x5865f2, 0x5865f2, 0x5865f2])
}
pub fn link() -> Rgba {
    pick([0x006dd4, 0x76aff6, 0x4d96ee, 0x2781e7])
}
pub fn mention_bg() -> Rgba {
    pick([0xd7dafc, 0x40446b, 0x2f3358, 0x212449])
}
pub fn mention_text() -> Rgba {
    pick([0x2e3c88, 0xcdd7ff, 0xa9bbff, 0x8ca0fd])
}
pub fn danger() -> Rgba {
    pick([0xd6363f, 0xda3e44, 0xda3e44, 0xda3e44])
}
pub fn online() -> Rgba {
    pick([0x269153, 0x3d9e60, 0x3d9e60, 0x3d9e60])
}
pub fn offline() -> Rgba {
    pick([0x84858d, 0x84858d, 0x84858d, 0x84858d])
}
/// Menus, dialogs and whatever else floats above the app.
pub fn bg_floating() -> Rgba {
    pick([0xffffff, 0x393a41, 0x242429, 0x0a0a0c])
}
pub fn bg_input() -> Rgba {
    pick([0xebeced, 0x393a41, 0x393a41, 0x131416])
}
pub fn bg_mentioned() -> Rgba {
    pick([0xe4e6fd, 0x3e415d, 0x2b2e47, 0x1c1e37])
}
/// The thin lines between the parts of the window.
pub fn divider() -> Rgba {
    pick([0xe2e2e4, 0x44454c, 0x303135, 0x2b2b2f])
}
pub fn bg_user_panel() -> Rgba {
    pick([0xf3f3f4, 0x2c2d32, 0x121214, 0x000000])
}
pub fn bg_message_hover() -> Rgba {
    pick([0xf9f9f9, 0x3f4047, 0x292a2e, 0x18181b])
}
pub fn warning() -> Rgba {
    pick([0xbb7300, 0xfdb833, 0xfdb833, 0xfdb833])
}
/// Right-click menus.
pub fn bg_menu() -> Rgba {
    pick([0xffffff, 0x3c3d45, 0x28282d, 0x121214])
}
/// Words that warn: a menu entry that deletes or leaves.
pub fn text_danger() -> Rgba {
    pick([0xb92733, 0xffa09b, 0xf87e7a, 0xeb5f5e])
}
/// Names and labels that are neither read nor selected: channels, headings.
pub fn text_channel() -> Rgba {
    pick([0x666770, 0x999aa1, 0x81828a, 0x7a7b83])
}
/// Icons and labels of things to press, before the pointer is on them.
pub fn text_subtle() -> Rgba {
    pick([0x595a63, 0xc5c6ca, 0xabacb2, 0x96979e])
}
/// A server without a picture, and other round or square placeholders.
pub fn bg_tile() -> Rgba {
    pick([0xdedee1, 0x333438, 0x18181b, 0x121213])
}
/// A card on the page, such as one of "Active Now".
pub fn bg_card() -> Rgba {
    pick([0xffffff, 0x3f4048, 0x2c2d32, 0x17181b])
}
/// A quiet button drawn on the sidebar, such as the one that finds chats.
pub fn bg_button() -> Rgba {
    pick([0xefeff0, 0x3e3f45, 0x29292d, 0x121213])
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
pub const SIDE_PANEL_WIDTH: f32 = 264.0;
/// The strip at the top that names what is shown and moves the window.
pub const TITLE_BAR_HEIGHT: f32 = 32.0;
/// The header above the chat, the friends and the channel list.
pub const HEADER_HEIGHT: f32 = 48.0;
pub const ACTIVE_NOW_WIDTH: f32 = 358.0;
