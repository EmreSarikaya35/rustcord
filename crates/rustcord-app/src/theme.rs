//! Colors and sizes. A dark palette close to the familiar one.

use gpui_kit::{Rgba, rgb};

pub fn bg_darkest() -> Rgba {
    rgb(0x1e1f22)
}
pub fn bg_sidebar() -> Rgba {
    rgb(0x2b2d31)
}
pub fn bg_chat() -> Rgba {
    rgb(0x313338)
}
pub fn bg_hover() -> Rgba {
    rgb(0x35373c)
}
pub fn bg_selected() -> Rgba {
    rgb(0x404249)
}
pub fn bg_code() -> Rgba {
    rgb(0x2b2d31)
}
pub fn text() -> Rgba {
    rgb(0xdbdee1)
}
pub fn text_bright() -> Rgba {
    rgb(0xf2f3f5)
}
pub fn text_muted() -> Rgba {
    rgb(0x949ba4)
}
pub fn accent() -> Rgba {
    rgb(0x5865f2)
}
pub fn link() -> Rgba {
    rgb(0x00a8fc)
}
pub fn mention_bg() -> Rgba {
    rgb(0x3c4270)
}
pub fn mention_text() -> Rgba {
    rgb(0xc9cdfb)
}
pub fn danger() -> Rgba {
    rgb(0xf23f43)
}
pub fn online() -> Rgba {
    rgb(0x23a55a)
}
pub fn offline() -> Rgba {
    rgb(0x80848e)
}
pub fn bg_floating() -> Rgba {
    rgb(0x111214)
}
pub fn bg_input() -> Rgba {
    rgb(0x383a40)
}
pub fn bg_mentioned() -> Rgba {
    rgb(0x444037)
}
pub fn divider() -> Rgba {
    rgb(0x3f4147)
}
pub fn bg_user_panel() -> Rgba {
    rgb(0x232428)
}
pub fn bg_message_hover() -> Rgba {
    rgb(0x2e3035)
}
pub fn warning() -> Rgba {
    rgb(0xf0b232)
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
