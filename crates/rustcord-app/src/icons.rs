//! The app's own icons, embedded as SVG and served to the renderer next to
//! the component library's.

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

macro_rules! icons {
    ($($name:ident => $file:literal, $body:literal;)+) => {
        /// An icon drawn with the current text color.
        // Some icons wait for the features that will show them.
        #[allow(dead_code)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($name,)+ }

        impl Icon {
            pub fn path(self) -> &'static str {
                match self { $(Self::$name => concat!("rustcord/", $file, ".svg"),)+ }
            }
        }

        fn svg(path: &str) -> Option<&'static str> {
            match path {
                $(concat!("rustcord/", $file, ".svg") => Some(concat!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
                    $body,
                    "</svg>"
                )),)+
                _ => None,
            }
        }
    };
}

icons! {
    Play => "play", r#"<path fill="currentColor" stroke="none" d="M8 5v14l11-7z"/>"#;
    Forward => "forward", r#"<path d="m15 14 5-5-5-5M4 20v-7a4 4 0 0 1 4-4h12"/>"#;
    Music => "music", r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#;
    Hash => "hash", r#"<path d="M4 9h16M4 15h16M10 3 8 21M16 3l-2 18"/>"#;
    Volume => "volume", r#"<path d="M11 5 6 9H2v6h4l5 4zM15.5 8.5a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14"/>"#;
    Megaphone => "megaphone", r#"<path d="m3 11 18-5v12L3 14v-3zM11.6 16.8a3 3 0 1 1-5.8-1.6"/>"#;
    Thread => "thread", r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2zM8 9h8M8 13h5"/>"#;
    Forum => "forum", r#"<path d="M14 9a2 2 0 0 1-2 2H6l-4 4V4a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2zM18 9h2a2 2 0 0 1 2 2v11l-4-4h-6a2 2 0 0 1-2-2v-1"/>"#;
    ChevronDown => "chevron-down", r#"<path d="m6 9 6 6 6-6"/>"#;
    ChevronRight => "chevron-right", r#"<path d="m9 18 6-6-6-6"/>"#;
    MessageFill => "message-fill", r#"<path fill="currentColor" stroke="none" d="M12 3a9 9 0 0 0-7.900 13.300L3 21l4.800-1.100A9 9 0 1 0 12 3z"/>"#;
    MoreVertical => "more-vertical", r#"<g fill="currentColor" stroke="none"><circle cx="12" cy="5" r="1.900"/><circle cx="12" cy="12" r="1.900"/><circle cx="12" cy="19" r="1.900"/></g>"#;
    FriendsFill => "friends-fill", r#"<g fill="currentColor" stroke="none"><circle cx="10" cy="7.500" r="4"/><path d="M2 21a8 8 0 0 1 16 0z"/></g><path stroke-width="2.600" d="m16.500 3.500 3.500 4.500"/>"#;
    MessagePlus => "message-plus", r#"<path fill="currentColor" stroke="none" d="M11 4a8.500 8.500 0 0 0-7.400 12.600L2.500 21l4.600-1A8.500 8.500 0 0 0 19.400 11H17V8h-3V4.600A8.500 8.500 0 0 0 11 4z"/><path stroke-width="2.200" d="M19.500 2v6M16.500 5h6"/>"#;
    Folder => "folder", r#"<path fill="currentColor" stroke="none" d="M4 4h5.200l2 2.400H20a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z"/>"#;
    Plus => "plus", r#"<path d="M5 12h14M12 5v14"/>"#;
    Close => "close", r#"<path d="M18 6 6 18M6 6l12 12"/>"#;
    Nitro => "nitro", r#"<circle cx="12" cy="12" r="9"/><path fill="currentColor" stroke="none" d="m12 6.5 1.6 3.9 3.9 1.6-3.9 1.6-1.6 3.9-1.6-3.9-3.9-1.6 3.9-1.6z"/>"#;
    Shop => "shop", r#"<path d="M4 9.5V20h16V9.5"/><path d="M2.5 9.5 4.5 4h15l2 5.5a3.2 3.2 0 0 1-6.3 0 3.2 3.2 0 0 1-6.4 0 3.2 3.2 0 0 1-6.3 0z"/><path d="M9.5 20v-5.5h5V20"/>"#;
    Quests => "quests", r#"<circle cx="12" cy="12" r="9"/><path fill="currentColor" stroke="none" d="m15.9 8.1-2.3 5.5-5.5 2.3 2.3-5.5z"/>"#;
    Search => "search", r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#;
    Pin => "pin", r#"<path d="M12 17v5M9 10.8a2 2 0 0 1-1.1 1.8l-1.8.9A2 2 0 0 0 5 15.2V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.8a2 2 0 0 0-1.1-1.8l-1.8-.9A2 2 0 0 1 15 10.8V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#;
    Users => "users", r#"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.9M16 3.1a4 4 0 0 1 0 7.8"/>"#;
    Settings => "settings", r#"<path d="M12.2 2h-.4a2 2 0 0 0-2 2v.2a2 2 0 0 1-1 1.7l-.4.3a2 2 0 0 1-2 0l-.2-.1a2 2 0 0 0-2.7.7l-.2.4a2 2 0 0 0 .7 2.7l.2.1a2 2 0 0 1 1 1.7v.5a2 2 0 0 1-1 1.8l-.2.1a2 2 0 0 0-.7 2.7l.2.4a2 2 0 0 0 2.7.7l.2-.1a2 2 0 0 1 2 0l.4.3a2 2 0 0 1 1 1.7v.2a2 2 0 0 0 2 2h.4a2 2 0 0 0 2-2v-.2a2 2 0 0 1 1-1.7l.4-.3a2 2 0 0 1 2 0l.2.1a2 2 0 0 0 2.7-.7l.2-.4a2 2 0 0 0-.7-2.7l-.2-.1a2 2 0 0 1-1-1.8v-.5a2 2 0 0 1 1-1.7l.2-.1a2 2 0 0 0 .7-2.7l-.2-.4a2 2 0 0 0-2.7-.7l-.2.1a2 2 0 0 1-2 0l-.4-.3a2 2 0 0 1-1-1.7V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"#;
    Mic => "mic", r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3zM19 10v2a7 7 0 0 1-14 0v-2M12 19v3"/>"#;
    MicOff => "mic-off", r#"<path d="m2 2 20 20M18.9 13.2A7 7 0 0 0 19 12v-2M5 10v2a7 7 0 0 0 12 5M15 9.3V5a3 3 0 0 0-5.7-1.3M9 9v3a3 3 0 0 0 5.1 2.1M12 19v3"/>"#;
    Headphones => "headphones", r#"<path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 18 0v7a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3"/>"#;
    HeadphonesOff => "headphones-off", r#"<path d="M21 14h-1.3M9.1 3.5A9 9 0 0 1 21 12v3.3M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 2.6-6.4M2 2l20 20"/>"#;
    PhoneOff => "phone-off", r#"<path d="M10.7 13.3a16 16 0 0 0 4.2 3 2 2 0 0 0 2.2-.4l.8-.8a2 2 0 0 1 2-.5c.9.3 1.8.5 2.8.6a2 2 0 0 1 1.7 2v3a2 2 0 0 1-2.2 2A19.8 19.8 0 0 1 2.1 4.200 2 2 0 0 1 4.100 2h3a2 2 0 0 1 2 1.700c.1 1 .3 1.900.6 2.800M22 2 2 22"/>"#;
    Phone => "phone", r#"<path d="M22 16.900v3a2 2 0 0 1-2.200 2 19.800 19.800 0 0 1-8.600-3.100 19.500 19.500 0 0 1-6-6A19.800 19.800 0 0 1 2.100 4.200 2 2 0 0 1 4.100 2h3a2 2 0 0 1 2 1.700c.1 1 .4 1.900.7 2.800a2 2 0 0 1-.5 2.100L8.100 9.900a16 16 0 0 0 6 6l1.300-1.300a2 2 0 0 1 2.100-.400c.9.300 1.800.600 2.800.700a2 2 0 0 1 1.700 2z"/>"#;
    Video => "video", r#"<path d="m16 13 5.200 3.500a.5.500 0 0 0 .800-.400V7.900a.5.500 0 0 0-.800-.400L16 11"/><rect x="2" y="6" width="14" height="12" rx="2"/>"#;
    VideoOff => "video-off", r#"<path d="M10.700 6H14a2 2 0 0 1 2 2v3.300l5.200-3.500a.5.500 0 0 1 .800.400v8M16 16a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2M2 2l20 20"/>"#;
    ScreenOff => "screen-off", r#"<path d="M17 17H4a2 2 0 0 1-2-2V5c0-.600.200-1.100.600-1.400M22 15V5a2 2 0 0 0-2-2H9M8 21h8M12 17v4M2 2l20 20"/>"#;
    Signal => "signal", r#"<path d="M2 20h.01M7 20v-4M12 20v-8M17 20V8M22 4v16"/>"#;
    Screen => "screen", r#"<rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8M12 17v4"/>"#;
    Reply => "reply", r#"<path d="M9 17 4 12l5-5M20 18v-2a4 4 0 0 0-4-4H4"/>"#;
    Edit => "edit", r#"<path d="M12 20h9M16.400 3.600a2.100 2.100 0 0 1 3 3L7 19l-4 1 1-4z"/>"#;
    Trash => "trash", r#"<path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>"#;
    Smile => "smile", r#"<circle cx="12" cy="12" r="10"/><path d="M8 14s1.500 2 4 2 4-2 4-2M9 9h.01M15 9h.01"/>"#;
    More => "more", r#"<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>"#;
    Paperclip => "paperclip", r#"<path d="m21.400 11.100-9.200 9.200a6 6 0 0 1-8.500-8.500l8.600-8.600a4 4 0 0 1 5.700 5.700l-8.600 8.500a2 2 0 0 1-2.800-2.800l8.500-8.500"/>"#;
    File => "file", r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7zM14 2v4a2 2 0 0 0 2 2h4"/>"#;
    Download => "download", r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3"/>"#;
    Bell => "bell", r#"<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.300 21a1.900 1.900 0 0 0 3.400 0"/>"#;
    BellOff => "bell-off", r#"<path d="M8.700 3A6 6 0 0 1 18 8c0 2.500.400 4.400.900 5.800M17 17H3s3-2 3-9a4.700 4.700 0 0 1 .100-.900M10.300 21a1.900 1.900 0 0 0 3.400 0M2 2l20 20"/>"#;
    Friends => "friends", r#"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M19 8v6M22 11h-6"/>"#;
    At => "at", r#"<circle cx="12" cy="12" r="4"/><path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8"/>"#;
    Check => "check", r#"<path d="M20 6 9 17l-5-5"/>"#;
    Logout => "logout", r#"<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9"/>"#;
    Lock => "lock", r#"<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>"#;
    Send => "send", r#"<path d="M14.500 21.700a.5.500 0 0 0 .900 0l6.500-19a.5.500 0 0 0-.600-.600l-19 6.500a.5.500 0 0 0 0 .900l7.900 3.200a2 2 0 0 1 1.100 1.100zM21.900 2.100 10.900 13.100"/>"#;
    Copy => "copy", r#"<rect x="8" y="8" width="14" height="14" rx="2"/><path d="M4 16c-1.100 0-2-.900-2-2V4c0-1.100.900-2 2-2h10c1.100 0 2 .900 2 2"/>"#;
    Link => "link", r#"<path d="M10 13a5 5 0 0 0 7.500.500l3-3a5 5 0 0 0-7.100-7.100l-1.700 1.700M14 11a5 5 0 0 0-7.500-.500l-3 3a5 5 0 0 0 7.100 7.100l1.700-1.700"/>"#;
    UserCircle => "user-circle", r#"<circle cx="12" cy="12" r="10"/><circle cx="12" cy="10" r="3"/><path d="M6.200 18.200a6 6 0 0 1 11.600 0"/>"#;
    IdCard => "id-card", r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M8 9v6M11.500 9v6h1.500a3 3 0 0 0 0-6z"/>"#;
    ArrowLeft => "arrow-left", r#"<path d="M19 12H5M12 19l-7-7 7-7"/>"#;
    ArrowRight => "arrow-right", r#"<path d="M5 12h14M12 5l7 7-7 7"/>"#;
    Help => "help", r#"<circle cx="12" cy="12" r="10"/><path d="M9.100 9a3 3 0 0 1 5.800 1c0 2-3 3-3 3M12 17h.010"/>"#;
    Inbox => "inbox", r#"<path d="M22 12h-6l-2 3h-4l-2-3H2"/><path d="M5.500 5.100 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.500-6.900A2 2 0 0 0 16.800 4H7.200a2 2 0 0 0-1.700 1.100z"/>"#;
    UserPlus => "user-plus", r#"<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M19 8v6M22 11h-6"/>"#;
    Shield => "shield", r#"<path d="M20 13c0 5-3.500 7.500-7.700 8.900a1 1 0 0 1-.700 0C7.500 20.500 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.500-1.200 6.200-2.700a1.200 1.200 0 0 1 1.500 0C14.500 3.800 17 5 19 5a1 1 0 0 1 1 1z"/>"#;
    Ban => "ban", r#"<circle cx="12" cy="12" r="10"/><path d="m4.900 4.900 14.200 14.200"/>"#;
    List => "list", r#"<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>"#;
    Gif => "gif", r#"<rect x="2" y="4" width="20" height="16" rx="3"/><path d="M9.500 10H7.500a1 1 0 0 0-1 1v2a1 1 0 0 0 1 1h2v-2M12.500 10v4M18 10h-2.500v4M15.500 12.200h2"/>"#;
    Puzzle => "puzzle", r#"<path d="M15.4 20.200a1 1 0 0 1-.7.300H10v-2.100a2.400 2.400 0 1 0-4 0V20.500H3.500a1 1 0 0 1-1-1V15h2.100a2.400 2.400 0 1 0 0-4H2.500V7.500a1 1 0 0 1 1-1H8V4.400a2.400 2.400 0 1 1 4 0V6.500h4.500a1 1 0 0 1 1 1V12h2.100a2.400 2.400 0 1 1 0 4H17.500v3.500a1 1 0 0 1-.3.700z"/>"#;
    Sticker => "sticker", r#"<path d="M15.500 3H5a2 2 0 0 0-2 2v14c0 1.100.900 2 2 2h14a2 2 0 0 0 2-2V8.500L15.500 3z"/><path d="M14 3v4a2 2 0 0 0 2 2h4M8 13h.01M16 13h.01M10 16s.800 1 2 1c1.300 0 2-1 2-1"/>"#;
    Message => "message", r#"<path d="M7.900 20A9 9 0 1 0 4 16.100L2 22z"/>"#;
}

/// Serves the app's icons and falls back to the component library's assets.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match svg(path) {
            Some(svg) => Ok(Some(Cow::Borrowed(svg.as_bytes()))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}
