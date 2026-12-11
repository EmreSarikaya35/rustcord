//! Addresses of pictures on the content delivery network.

use rustcord_proto::Id;
use rustcord_proto::model::{Attachment, Emoji, User};

/// Pictures are requested at twice their drawn size so they stay sharp on
/// high-density displays, rounded up to a size the CDN accepts.
fn cdn_size(points: u32) -> u32 {
    (points * 2).next_power_of_two().clamp(16, 1024)
}

/// The picture of a user; one of Discord's stock pictures for a user without their own.
pub fn avatar(cdn: &str, user: &User, points: u32) -> Option<String> {
    let Some(hash) = user.avatar.as_deref() else {
        // Accounts with the newer unique usernames are spread by id, older ones by tag.
        let index = match user
            .discriminator
            .as_deref()
            .and_then(|tag| tag.parse::<u64>().ok())
        {
            Some(tag) if tag != 0 => tag % 5,
            _ => (user.id.0 >> 22) % 6,
        };
        return Some(format!("{cdn}/embed/avatars/{index}.png"));
    };
    Some(format!(
        "{cdn}/avatars/{}/{hash}.webp?size={}",
        user.id,
        cdn_size(points)
    ))
}

pub fn banner(cdn: &str, user: Id, hash: &str) -> String {
    format!("{cdn}/banners/{user}/{hash}.webp?size=600")
}

pub fn guild_icon(cdn: &str, guild: Id, hash: &str, points: u32) -> String {
    format!("{cdn}/icons/{guild}/{hash}.webp?size={}", cdn_size(points))
}

pub fn group_icon(cdn: &str, channel: Id, hash: &str, points: u32) -> String {
    format!(
        "{cdn}/channel-icons/{channel}/{hash}.webp?size={}",
        cdn_size(points)
    )
}

pub fn emoji(cdn: &str, emoji: &Emoji, points: u32) -> Option<String> {
    let id = emoji.id?;
    Some(format!("{cdn}/emojis/{id}.webp?size={}", cdn_size(points)))
}

/// A server emoji by its id alone, as found in message text.
pub fn emoji_by_id(cdn: &str, id: Id, points: u32) -> String {
    format!("{cdn}/emojis/{id}.webp?size={}", cdn_size(points))
}

pub fn sticker(cdn: &str, id: Id) -> String {
    format!("{cdn}/stickers/{id}.png?size=320")
}

/// A sticker as a picture for the picker. Animated GIF stickers live on the
/// media host only.
pub fn sticker_picture(cdn: &str, sticker: &rustcord_proto::model::Sticker) -> String {
    if sticker.format_type == 4 {
        let host = if cdn == "https://cdn.discordapp.com" {
            "https://media.discordapp.net"
        } else {
            cdn
        };
        format!("{host}/stickers/{}.gif", sticker.id)
    } else {
        format!("{cdn}/stickers/{}.png?size=160", sticker.id)
    }
}

/// The address of an attachment scaled down by the media proxy to at most
/// the given size in device pixels.
pub fn attachment_preview(attachment: &Attachment, width: u32, height: u32) -> String {
    let url = attachment.proxy_url.as_deref().unwrap_or(&attachment.url);
    scaled(url, width, height)
}

pub fn scaled(url: &str, width: u32, height: u32) -> String {
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}format=webp&width={width}&height={height}")
}

/// Fits a picture of the given size into a box, keeping its proportions and
/// never enlarging it.
pub fn fit(width: u32, height: u32, max_width: f32, max_height: f32) -> (f32, f32) {
    if width == 0 || height == 0 {
        return (max_width, max_height);
    }
    let (w, h) = (width as f32, height as f32);
    let scale = (max_width / w).min(max_height / h).min(1.0);
    ((w * scale).round(), (h * scale).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_proportions_and_never_enlarges() {
        assert_eq!(fit(800, 600, 400.0, 300.0), (400.0, 300.0));
        assert_eq!(fit(1000, 200, 400.0, 300.0), (400.0, 80.0));
        assert_eq!(fit(100, 50, 400.0, 300.0), (100.0, 50.0));
        assert_eq!(fit(0, 0, 400.0, 300.0), (400.0, 300.0));
    }

    #[test]
    fn scaled_appends_to_existing_query() {
        assert_eq!(
            scaled("https://x/a.png", 10, 20),
            "https://x/a.png?format=webp&width=10&height=20"
        );
        assert!(scaled("https://x/a.png?ex=1", 10, 20).contains("?ex=1&format=webp"));
    }

    #[test]
    fn sizes_are_powers_of_two() {
        assert_eq!(cdn_size(40), 128);
        assert_eq!(cdn_size(16), 32);
    }
}
