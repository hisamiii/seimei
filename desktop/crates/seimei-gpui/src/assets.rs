//! Embedded fonts (decompressed from web/fonts/) and SVG icons matching web/index.html, web/pages.js, and web/agents.js.

use std::borrow::Cow;

use gpui::{App, AssetSource, Hsla, Result, SharedString, Styled, Svg, px, svg};

pub(crate) const FONT_GOOGLE_SANS_LATIN: &[u8] = include_bytes!("../assets/fonts/google-sans-flex-latin.ttf");
pub(crate) const FONT_ROBOTO_FLEX_CYR: &[u8] = include_bytes!("../assets/fonts/roboto-flex-cyrillic.ttf");
pub(crate) const FONT_ROBOTO_MONO_LATIN: &[u8] = include_bytes!("../assets/fonts/roboto-mono-latin.ttf");
pub(crate) const FONT_ROBOTO_MONO_CYR: &[u8] = include_bytes!("../assets/fonts/roboto-mono-cyrillic.ttf");

const ICON_MARK: &[u8] = include_bytes!("../assets/icons/mark.svg");

/// Registers web/'s bundled Google Sans Flex, Roboto Flex, and Roboto Mono fonts in GPUI.
pub fn load_fonts(cx: &mut App) {
    let fonts = vec![
        Cow::Borrowed(FONT_GOOGLE_SANS_LATIN),
        Cow::Borrowed(FONT_ROBOTO_FLEX_CYR),
        Cow::Borrowed(FONT_ROBOTO_MONO_LATIN),
        Cow::Borrowed(FONT_ROBOTO_MONO_CYR),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("seimei-gpui: failed to load bundled fonts: {e}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Mark,
    Menu,
    Compose,
    Voice,
    Search,
    Thread,
    Archive,
    Files,
    Settings,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Back,
    Close,
    Check,
    Send,
    Attach,
    Mic,
    MicOff,
    Reply,
    Lock,
    Spark,
    Question,
    Review,
    Laptop,
    List,
    Download,
    Copy,
    Expand,
    Clock,
    Timer,
    Bell,
    Webhook,
    Terminal,
    Reboot,
    Eye,
    EyeOff,
    Code,
    OpenDot,
    Info,
    Key,
    StopSquare,
    Interrupted,
    Alert,
    Theme,
    Server,
    Phone,
    Audit,
    Logout,
    FileDoc,
    FileArchive,
    FileAudio,
    FileVideo,
    FileImage,
}

impl Icon {
    pub fn path(self) -> &'static str {
        match self {
            Icon::Mark => "icons/mark.svg",
            Icon::Menu => "icons/menu.svg",
            Icon::Compose => "icons/compose.svg",
            Icon::Voice => "icons/voice.svg",
            Icon::Search => "icons/search.svg",
            Icon::Thread => "icons/thread.svg",
            Icon::Archive => "icons/archive.svg",
            Icon::Files => "icons/files.svg",
            Icon::Settings => "icons/settings.svg",
            Icon::ChevronRight => "icons/chev-right.svg",
            Icon::ChevronDown => "icons/chev-down.svg",
            Icon::ChevronUp => "icons/chev-up.svg",
            Icon::Back => "icons/back.svg",
            Icon::Close => "icons/close.svg",
            Icon::Check => "icons/check.svg",
            Icon::Send => "icons/send.svg",
            Icon::Attach => "icons/attach.svg",
            Icon::Mic => "icons/mic.svg",
            Icon::MicOff => "icons/mic-off.svg",
            Icon::Reply => "icons/reply.svg",
            Icon::Lock => "icons/lock.svg",
            Icon::Spark => "icons/spark.svg",
            Icon::Question => "icons/question.svg",
            Icon::Review => "icons/review.svg",
            Icon::Laptop => "icons/laptop.svg",
            Icon::List => "icons/list.svg",
            Icon::Download => "icons/download.svg",
            Icon::Copy => "icons/copy.svg",
            Icon::Expand => "icons/expand.svg",
            Icon::Clock => "icons/clock.svg",
            Icon::Timer => "icons/timer.svg",
            Icon::Bell => "icons/bell.svg",
            Icon::Webhook => "icons/webhook.svg",
            Icon::Terminal => "icons/terminal.svg",
            Icon::Reboot => "icons/reboot.svg",
            Icon::Eye => "icons/eye.svg",
            Icon::EyeOff => "icons/eye-off.svg",
            Icon::Code => "icons/code.svg",
            Icon::OpenDot => "icons/open-dot.svg",
            Icon::Info => "icons/info.svg",
            Icon::Key => "icons/key.svg",
            Icon::StopSquare => "icons/stop-square.svg",
            Icon::Interrupted => "icons/interrupted.svg",
            Icon::Alert => "icons/alert.svg",
            Icon::Theme => "icons/theme.svg",
            Icon::Server => "icons/server.svg",
            Icon::Phone => "icons/phone.svg",
            Icon::Audit => "icons/audit.svg",
            Icon::Logout => "icons/logout.svg",
            Icon::FileDoc => "icons/file-doc.svg",
            Icon::FileArchive => "icons/file-archive.svg",
            Icon::FileAudio => "icons/file-audio.svg",
            Icon::FileVideo => "icons/file-video.svg",
            Icon::FileImage => "icons/file-image.svg",
        }
    }
}

pub fn icon(kind: Icon, size: f32, color: Hsla) -> Svg {
    svg().path(kind.path()).size(px(size)).text_color(color).flex_none()
}

macro_rules! stroke_svg {
    ($body:expr, $w:expr) => {
        Cow::Borrowed(
            concat!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width=""##,
                $w,
                r##"" stroke-linecap="round" stroke-linejoin="round">"##,
                $body,
                "</svg>"
            )
            .as_bytes(),
        )
    };
}

const ALL_ICON_PATHS: &[&str] = &[
    "icons/mark.svg",
    "icons/menu.svg",
    "icons/compose.svg",
    "icons/voice.svg",
    "icons/search.svg",
    "icons/thread.svg",
    "icons/archive.svg",
    "icons/files.svg",
    "icons/settings.svg",
    "icons/chev-right.svg",
    "icons/chev-down.svg",
    "icons/chev-up.svg",
    "icons/back.svg",
    "icons/close.svg",
    "icons/check.svg",
    "icons/send.svg",
    "icons/attach.svg",
    "icons/mic.svg",
    "icons/mic-off.svg",
    "icons/reply.svg",
    "icons/lock.svg",
    "icons/spark.svg",
    "icons/question.svg",
    "icons/review.svg",
    "icons/laptop.svg",
    "icons/list.svg",
    "icons/download.svg",
    "icons/copy.svg",
    "icons/expand.svg",
    "icons/clock.svg",
    "icons/timer.svg",
    "icons/bell.svg",
    "icons/webhook.svg",
    "icons/terminal.svg",
    "icons/reboot.svg",
    "icons/eye.svg",
    "icons/eye-off.svg",
    "icons/code.svg",
    "icons/open-dot.svg",
    "icons/info.svg",
    "icons/key.svg",
    "icons/stop-square.svg",
    "icons/interrupted.svg",
    "icons/alert.svg",
    "icons/theme.svg",
    "icons/server.svg",
    "icons/phone.svg",
    "icons/audit.svg",
    "icons/logout.svg",
    "icons/file-doc.svg",
    "icons/file-archive.svg",
    "icons/file-audio.svg",
    "icons/file-video.svg",
    "icons/file-image.svg",
];

pub struct EmbeddedAssets;

impl AssetSource for EmbeddedAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes: Option<Cow<'static, [u8]>> = match path {
            "icons/mark.svg" => Some(Cow::Borrowed(ICON_MARK)),
            "icons/menu.svg" => Some(stroke_svg!(r#"<path d="M4 7h16M4 12h16M4 17h16"/>"#, "2")),
            "icons/compose.svg" => Some(stroke_svg!(
                r#"<path d="M12 4H6.5A2.5 2.5 0 0 0 4 6.5v11A2.5 2.5 0 0 0 6.5 20h11a2.5 2.5 0 0 0 2.5-2.5V12M17.6 3.9a1.9 1.9 0 0 1 2.7 2.7L12.5 14.4 9 15l.6-3.5z"/>"#,
                "1.8"
            )),
            "icons/voice.svg" => Some(stroke_svg!(r#"<path d="M4 10v4M8 6v12M12 9v6M16 4v16M20 10v4"/>"#, "2")),
            "icons/search.svg" => {
                Some(stroke_svg!(r#"<path d="M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-3.5-3.5"/>"#, "2"))
            }
            // Exact web/threads.js THR path.
            "icons/thread.svg" => Some(stroke_svg!(
                r#"<path d="M4.5 4.5h9A1.5 1.5 0 0 1 15 6v5.5A1.5 1.5 0 0 1 13.5 13H8.5L5 16v-3h-.5A1.5 1.5 0 0 1 3 11.5V6a1.5 1.5 0 0 1 1.5-1.5zM18 8.5h1.5A1.5 1.5 0 0 1 21 10v5.5a1.5 1.5 0 0 1-1.5 1.5H19v3l-3.5-3h-4A1.5 1.5 0 0 1 10 15.5V16"/>"#,
                "2"
            )),
            "icons/archive.svg" => {
                Some(stroke_svg!(r#"<path d="M3 4h18v4H3zM5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4"/>"#, "2"))
            }
            "icons/files.svg" => Some(stroke_svg!(
                r#"<path d="M5 4h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4 16l4.5-4.5 4 4 2.5-2.5L20 18M15.5 8.5v.01"/>"#,
                "2"
            )),
            "icons/settings.svg" => Some(stroke_svg!(
                r#"<path d="M4 7h9M17 7h3M4 17h3M11 17h9M15 5a2 2 0 1 1 0 4 2 2 0 0 1 0-4zM9 15a2 2 0 1 1 0 4 2 2 0 0 1 0-4z"/>"#,
                "2"
            )),
            "icons/chev-right.svg" => Some(stroke_svg!(r#"<path d="M9 6l6 6-6 6"/>"#, "2")),
            "icons/chev-down.svg" => Some(stroke_svg!(r#"<path d="M6 9l6 6 6-6"/>"#, "2")),
            "icons/chev-up.svg" => Some(stroke_svg!(r#"<path d="M18 15l-6-6-6 6"/>"#, "2")),
            "icons/back.svg" => Some(stroke_svg!(r#"<path d="M15 5l-7 7 7 7"/>"#, "2")),
            "icons/close.svg" => Some(stroke_svg!(r#"<path d="M6 6l12 12M18 6L6 18"/>"#, "2")),
            "icons/check.svg" => Some(stroke_svg!(r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#, "2")),
            "icons/send.svg" => Some(stroke_svg!(r#"<path d="M12 19V5M5.5 11.5 12 5l6.5 6.5"/>"#, "2.4")),
            "icons/attach.svg" => Some(stroke_svg!(
                r#"<path d="M20 11.5l-7.8 7.8a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7l-8.5 8.5a1.7 1.7 0 0 1-2.4-2.4l7.8-7.8"/>"#,
                "1.8"
            )),
            "icons/mic.svg" => Some(stroke_svg!(
                r#"<rect x="9" y="3.5" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v2.5"/>"#,
                "1.8"
            )),
            "icons/mic-off.svg" => Some(stroke_svg!(
                r#"<path d="M15 9.5V6.5a3 3 0 0 0-5.6-1.5M9 9v2.5a3 3 0 0 0 4.6 2.5M5.5 11.5a6.5 6.5 0 0 0 10.4 5.2M18.4 13a6.5 6.5 0 0 0 .1-1.5M12 18v2.5M4 4l16 16"/>"#,
                "1.8"
            )),
            "icons/reply.svg" => Some(stroke_svg!(r#"<path d="M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>"#, "2")),
            "icons/lock.svg" => Some(stroke_svg!(
                r#"<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#,
                "2"
            )),
            "icons/spark.svg" => {
                Some(stroke_svg!(r#"<path d="M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z"/>"#, "2"))
            }
            // Exact web/agents.js Q_ICON path.
            "icons/question.svg" => Some(stroke_svg!(
                r#"<path d="M4 5h16v11H9l-5 4zM10 9.2a2 2 0 1 1 2.6 1.9c-.4.2-.6.5-.6.9M12 13.6v.1"/>"#,
                "2"
            )),
            "icons/review.svg" => Some(stroke_svg!(
                r#"<path d="M9 4h6v3H9zM6 6H5a1 1 0 0 0-1 1v13a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1V7a1 1 0 0 0-1-1h-1M9 13l2 2 4-4"/>"#,
                "2"
            )),
            "icons/laptop.svg" => Some(stroke_svg!(
                r#"<path d="M5 6.5A1.5 1.5 0 0 1 6.5 5h11A1.5 1.5 0 0 1 19 6.5V15H5zM3 18h18"/>"#,
                "2"
            )),
            "icons/list.svg" => {
                Some(stroke_svg!(r#"<path d="M8 7h11M8 12h11M8 17h7M4.5 7h.01M4.5 12h.01M4.5 17h.01"/>"#, "2"))
            }
            "icons/download.svg" => Some(stroke_svg!(r#"<path d="M12 4v11M7 10.5l5 5 5-5M5 19.5h14"/>"#, "2")),
            "icons/copy.svg" => Some(stroke_svg!(
                r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1"/>"#,
                "2"
            )),
            "icons/expand.svg" => Some(stroke_svg!(r#"<path d="M15 4h5v5M9 20H4v-5M20 4l-6 6M4 20l6-6"/>"#, "2")),
            // Exact web/agents.js CLOCK path (idle agent tile).
            "icons/clock.svg" => {
                Some(stroke_svg!(r#"<path d="M12 4a8 8 0 1 1 0 16 8 8 0 0 1 0-16zM12 8v4l2.5 2"/>"#, "2"))
            }
            // Exact web/pages.js WATCH_ICON paths.
            "icons/timer.svg" => Some(stroke_svg!(
                r#"<path d="M10 2.5h4M12 14.5V10M12 6.5a7.5 7.5 0 1 1 0 15 7.5 7.5 0 0 1 0-15z"/>"#,
                "2"
            )),
            "icons/bell.svg" => {
                Some(stroke_svg!(r#"<path d="M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15L6 16zM10 20.5a2 2 0 0 0 4 0"/>"#, "2"))
            }
            "icons/webhook.svg" => Some(stroke_svg!(
                r#"<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>"#,
                "2"
            )),
            "icons/terminal.svg" => {
                Some(stroke_svg!(r#"<path d="M4 5h16v14H4zM7.5 9.5 10 12l-2.5 2.5M12.5 15H16"/>"#, "2"))
            }
            "icons/reboot.svg" => Some(stroke_svg!(r#"<path d="M12 3v8M7 6.5a7 7 0 1 0 10 0"/>"#, "2")),
            "icons/eye.svg" => Some(stroke_svg!(
                r#"<path d="M2 12s3.5-6 10-6 10 6 10 6-3.5 6-10 6-10-6-10-6z"/><circle cx="12" cy="12" r="2.5"/>"#,
                "2"
            )),
            "icons/eye-off.svg" => Some(stroke_svg!(
                r#"<path d="M3 3l18 18M10.6 10.6a2.5 2.5 0 0 0 3.4 3.4M9.9 5.2A10.6 10.6 0 0 1 12 5c6.5 0 10 7 10 7a17 17 0 0 1-3.4 4.2M6.5 6.8C4 8.6 2 12 2 12s3.5 7 10 7c1.5 0 2.9-.3 4.1-.8"/>"#,
                "2"
            )),
            "icons/code.svg" => Some(stroke_svg!(r#"<path d="M9 8l-4 4 4 4M15 8l4 4-4 4"/>"#, "2")),
            "icons/open-dot.svg" => {
                Some(stroke_svg!(r#"<path d="M12 7.5a4.5 4.5 0 1 1 0 9 4.5 4.5 0 0 1 0-9z"/>"#, "2"))
            }
            "icons/info.svg" => {
                Some(stroke_svg!(r#"<path d="M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 11v5M12 7.5v.01"/>"#, "2"))
            }
            "icons/key.svg" => Some(stroke_svg!(
                r#"<path d="M14.5 3.5a6 6 0 1 1-5.6 8.1L3 17.5V21h3.5v-2h2v-2h2l1.9-1.9A6 6 0 0 1 14.5 3.5zM16.5 7.5h.01"/>"#,
                "2"
            )),
            "icons/stop-square.svg" => Some(stroke_svg!(r#"<path d="M7.5 7.5h9v9h-9z"/>"#, "2")),
            "icons/interrupted.svg" => Some(stroke_svg!(r#"<path d="M4 12a8 8 0 1 0 2.4-5.7M4 4.5v4h4"/>"#, "2")),
            "icons/alert.svg" => Some(stroke_svg!(r#"<path d="M12 7v6M12 17v.01"/>"#, "2")),
            // Settings icons matching web/account.js.
            "icons/theme.svg" => Some(stroke_svg!(
                r#"<path d="M12 21a9 9 0 1 1 0-18c4.97 0 9 3.58 9 8 0 2.76-2.24 4-4.5 4H15a2 2 0 0 0-1.5 3.3A1.6 1.6 0 0 1 12 21zM7.5 11.5v.01M10 7.5v.01M14.5 7.5v.01M17 11v.01"/>"#,
                "2"
            )),
            "icons/server.svg" => Some(stroke_svg!(
                r#"<path d="M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6zM4 15a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-3zM8 7.5h.01M8 16.5h.01"/>"#,
                "2"
            )),
            "icons/phone.svg" => Some(stroke_svg!(
                r#"<path d="M9 3h6a2.5 2.5 0 0 1 2.5 2.5v13A2.5 2.5 0 0 1 15 21H9a2.5 2.5 0 0 1-2.5-2.5v-13A2.5 2.5 0 0 1 9 3zM11 17.5h2"/>"#,
                "2"
            )),
            "icons/audit.svg" => Some(stroke_svg!(
                r#"<path d="M12 3 4.5 6v5.5c0 4.4 3.1 8.2 7.5 9.5 4.4-1.3 7.5-5.1 7.5-9.5V6L12 3zM9 12h6M9 15.5h4"/>"#,
                "2"
            )),
            "icons/logout.svg" => Some(stroke_svg!(
                r#"<path d="M15 4h3a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-3M10 17l-5-5 5-5M5 12h11"/>"#,
                "2"
            )),
            // File-kind icons matching web/chat.js FILE_ICON.
            "icons/file-doc.svg" => Some(stroke_svg!(r#"<path d="M6 3h9l4 4v14H6zM14 3v5h5M9 13h6M9 17h6"/>"#, "2")),
            "icons/file-archive.svg" => {
                Some(stroke_svg!(r#"<path d="M4 7.5 12 3.5l8 4v9l-8 4-8-4zM4 7.5l8 4 8-4M12 11.5v9"/>"#, "2"))
            }
            "icons/file-audio.svg" => Some(stroke_svg!(
                r#"<path d="M9 18V5.5l10-2v12.5M9 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0zM19 16a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z"/>"#,
                "2"
            )),
            "icons/file-video.svg" => Some(stroke_svg!(r#"<path d="M4 6.5h11v11H4zM15 10.5l5-3v9l-5-3"/>"#, "2")),
            "icons/file-image.svg" => Some(stroke_svg!(
                r#"<path d="M6.5 4.5h11a3 3 0 0 1 3 3v9a3 3 0 0 1-3 3h-11a3 3 0 0 1-3-3v-9a3 3 0 0 1 3-3zM20.5 15.5l-4.2-4.2a1.5 1.5 0 0 0-2.1 0L5.5 19.5"/>"#,
                "2"
            )),
            _ => None,
        };
        Ok(bytes)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.is_empty() || path == "icons" {
            Ok(ALL_ICON_PATHS.iter().map(|p| SharedString::from(*p)).collect())
        } else {
            Ok(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{FONT_MONO, FONT_MONO_CYR, FONT_SANS, FONT_SANS_CYR};

    fn ttf_table<'a>(data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
        if data.len() < 12 {
            return None;
        }
        let num_tables = u16::from_be_bytes([data[4], data[5]]) as usize;
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            if rec + 16 > data.len() {
                break;
            }
            if &data[rec..rec + 4] == tag {
                let offset = u32::from_be_bytes(data[rec + 8..rec + 12].try_into().ok()?) as usize;
                let len = u32::from_be_bytes(data[rec + 12..rec + 16].try_into().ok()?) as usize;
                return data.get(offset..offset.checked_add(len)?);
            }
        }
        None
    }

    fn ttf_family_name(data: &[u8]) -> Option<String> {
        let name = ttf_table(data, b"name")?;
        if name.len() < 6 {
            return None;
        }
        let count = u16::from_be_bytes([name[2], name[3]]) as usize;
        let string_offset = u16::from_be_bytes([name[4], name[5]]) as usize;
        for i in 0..count {
            let rec = 6 + i * 12;
            if rec + 12 > name.len() {
                break;
            }
            let platform_id = u16::from_be_bytes([name[rec], name[rec + 1]]);
            let name_id = u16::from_be_bytes([name[rec + 6], name[rec + 7]]);
            let len = u16::from_be_bytes([name[rec + 8], name[rec + 9]]) as usize;
            let off = u16::from_be_bytes([name[rec + 10], name[rec + 11]]) as usize;
            if name_id == 1 && platform_id == 3 {
                let raw = name.get(string_offset + off..string_offset + off + len)?;
                let u16s: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                return String::from_utf16(&u16s).ok();
            }
        }
        None
    }

    fn ttf_cmap_has_char(data: &[u8], ch: char) -> bool {
        let Some(cmap) = ttf_table(data, b"cmap") else { return false };
        if cmap.len() < 4 {
            return false;
        }
        let cp = ch as u32;
        let num_tables = u16::from_be_bytes([cmap[2], cmap[3]]) as usize;
        for i in 0..num_tables {
            let rec = 4 + i * 8;
            if rec + 8 > cmap.len() {
                break;
            }
            let sub_off = u32::from_be_bytes(cmap[rec + 4..rec + 8].try_into().unwrap()) as usize;
            let Some(sub) = cmap.get(sub_off..) else { continue };
            if sub.len() < 14 {
                continue;
            }
            let format = u16::from_be_bytes([sub[0], sub[1]]);
            if format == 4 && cp <= 0xffff {
                let seg_count = (u16::from_be_bytes([sub[6], sub[7]]) / 2) as usize;
                let end_base = 14;
                let start_base = end_base + seg_count * 2 + 2;
                if start_base + seg_count * 2 > sub.len() {
                    continue;
                }
                for s in 0..seg_count {
                    let end = u16::from_be_bytes([sub[end_base + s * 2], sub[end_base + s * 2 + 1]]) as u32;
                    let start = u16::from_be_bytes([sub[start_base + s * 2], sub[start_base + s * 2 + 1]]) as u32;
                    if start <= cp && cp <= end && start != 0xffff {
                        return true;
                    }
                }
            }
        }
        false
    }

    #[test]
    fn bundled_fonts_have_distinct_families_and_expected_coverage() {
        assert_eq!(ttf_family_name(FONT_GOOGLE_SANS_LATIN).as_deref(), Some(FONT_SANS));
        assert_eq!(ttf_family_name(FONT_ROBOTO_FLEX_CYR).as_deref(), Some(FONT_SANS_CYR));
        assert_eq!(ttf_family_name(FONT_ROBOTO_MONO_LATIN).as_deref(), Some(FONT_MONO));
        assert_eq!(ttf_family_name(FONT_ROBOTO_MONO_CYR).as_deref(), Some(FONT_MONO_CYR));

        assert_ne!(ttf_family_name(FONT_ROBOTO_MONO_LATIN), ttf_family_name(FONT_ROBOTO_MONO_CYR));

        assert!(ttf_cmap_has_char(FONT_ROBOTO_MONO_LATIN, 'a'));
        assert!(ttf_cmap_has_char(FONT_ROBOTO_MONO_LATIN, '0'));
        assert!(!ttf_cmap_has_char(FONT_ROBOTO_MONO_LATIN, '\u{0410}'));
        assert!(ttf_cmap_has_char(FONT_ROBOTO_MONO_CYR, '\u{0410}'));
        assert!(ttf_cmap_has_char(FONT_ROBOTO_MONO_CYR, '\u{044f}'));
    }

    #[test]
    fn embedded_icons_load_with_expected_stroke_widths() {
        let assets = EmbeddedAssets;
        for p in ALL_ICON_PATHS {
            let bytes = assets.load(p).expect("load ok").expect("icon present");
            assert!(!bytes.is_empty(), "empty icon {p}");
        }
        let send = String::from_utf8(assets.load(Icon::Send.path()).unwrap().unwrap().into_owned()).unwrap();
        assert!(send.contains(r#"stroke-width="2.4""#));
        for ic in [Icon::Compose, Icon::Attach, Icon::Mic, Icon::MicOff] {
            let s = String::from_utf8(assets.load(ic.path()).unwrap().unwrap().into_owned()).unwrap();
            assert!(s.contains(r#"stroke-width="1.8""#), "expected 1.8 stroke on {ic:?}");
        }
        let reboot = String::from_utf8(assets.load(Icon::Reboot.path()).unwrap().unwrap().into_owned()).unwrap();
        assert!(reboot.contains("M12 3v8M7 6.5a7 7 0 1 0 10 0"));
    }
}
