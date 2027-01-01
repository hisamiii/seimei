//! Clipboard paste decision logic for chat and detail composers.
//!
//! On Linux/Wayland a clipboard data offer frequently carries several MIME targets at once:
//! copying an image from a browser offers `image/png` alongside `text/plain;charset=utf-8`
//! (the image URL) and `text/html`; copying an image file from a file manager offers
//! `text/uri-list` (`file://` URIs) alongside a thumbnail; screenshot tools offer only
//! `image/png`. GPUI's Wayland clipboard reads text before image, so `read_from_clipboard()`
//! returns only the text target whenever one exists, and arboard without the
//! `wayland-data-control` feature cannot talk to Wayland at all.
//!
//! This module provides the pure decision function that, given whether an image target is
//! present and what the text target contains, decides whether a paste should attach the
//! image, insert the text, or do nothing. The heuristic for mixed image+text clipboards:
//! text that is merely metadata *about* the image (empty, a `file://` URI, an http(s) URL,
//! or a bare image filename) yields to the image; real textual content wins over a
//! possibly-stale image (e.g. a clipboard manager that kept an old image target when new
//! text was copied).
//!
//! Tradeoff: the Wayland data offer protocol exposes no per-target timestamps or
//! change counters, so a clipboard manager that merges a stale image target with a fresh
//! URL copy is indistinguishable from a fresh "copy image" whose text target is the image
//! URL. We treat URL/filename/empty text alongside an image as image metadata (image wins);
//! anything else is treated as real content (text wins).

/// What a paste action should do with the current clipboard contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteDecision {
    /// Attach the clipboard image to the composer.
    PasteImage,
    /// Insert the clipboard text into the focused input.
    PasteText,
    /// Clipboard is empty or unreadable; swallow the paste.
    Nothing,
}

/// Classification of the text target on the clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardTextKind {
    /// Empty or whitespace-only string.
    Empty,
    /// One or more `file://` URIs, as offered by file managers.
    FileUri,
    /// A single http(s) URL, as offered by browsers on "copy image" / "copy link".
    WebUrl,
    /// A bare filename ending in a known image extension.
    ImageFilename,
    /// Real textual content: sentences, code, multi-line text, non-image URLs, etc.
    Content,
}

/// Known image file extensions (lowercase, without the dot).
const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "avif"];

/// Classifies a clipboard text string by what kind of content it represents.
pub fn classify_clipboard_text(text: &str) -> ClipboardTextKind {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return ClipboardTextKind::Empty;
    }
    let lines: Vec<&str> = trimmed.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // file:// URI list from file managers (single or multiple lines).
    if !lines.is_empty() && lines.iter().all(|l| l.starts_with("file://")) {
        return ClipboardTextKind::FileUri;
    }
    if lines.len() == 1 {
        let line = lines[0];
        // Single http(s) URL: browser "copy image" puts the image URL in text/plain.
        if line.starts_with("http://") || line.starts_with("https://") {
            return ClipboardTextKind::WebUrl;
        }
        // Bare filename with a known image extension and no spaces.
        let lower = line.to_ascii_lowercase();
        if !lower.contains(' ') && IMAGE_EXTENSIONS.iter().any(|ext| lower.ends_with(&format!(".{ext}"))) {
            return ClipboardTextKind::ImageFilename;
        }
    }
    ClipboardTextKind::Content
}

/// Returns true when the text is merely metadata about an accompanying image
/// (empty, file URI, web URL, or image filename) rather than real content.
pub fn is_image_metadata_text(text: &str) -> bool {
    !matches!(classify_clipboard_text(text), ClipboardTextKind::Content)
}

/// Decides what a paste should do, given whether the clipboard offers an image
/// and what its text target contains (if any).
pub fn decide_paste(has_image: bool, text: Option<&str>) -> PasteDecision {
    match (has_image, text) {
        (false, None) => PasteDecision::Nothing,
        (false, Some(_)) => PasteDecision::PasteText,
        (true, None) => PasteDecision::PasteImage,
        (true, Some(t)) => {
            if is_image_metadata_text(t) {
                PasteDecision::PasteImage
            } else {
                PasteDecision::PasteText
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- classify_clipboard_text ---

    #[test]
    fn classifies_empty_and_whitespace_as_empty() {
        assert_eq!(classify_clipboard_text(""), ClipboardTextKind::Empty);
        assert_eq!(classify_clipboard_text("   "), ClipboardTextKind::Empty);
        assert_eq!(classify_clipboard_text("\n\n"), ClipboardTextKind::Empty);
        assert_eq!(classify_clipboard_text("  \t \n "), ClipboardTextKind::Empty);
    }

    #[test]
    fn classifies_file_uris() {
        assert_eq!(classify_clipboard_text("file:///home/user/pic.png"), ClipboardTextKind::FileUri);
        assert_eq!(classify_clipboard_text("file:///a.png\r\nfile:///b.png"), ClipboardTextKind::FileUri);
        assert_eq!(classify_clipboard_text("file:///a.png\nfile:///b.png\n"), ClipboardTextKind::FileUri);
    }

    #[test]
    fn classifies_web_urls() {
        assert_eq!(classify_clipboard_text("https://example.com/image.png"), ClipboardTextKind::WebUrl);
        assert_eq!(classify_clipboard_text("http://example.com/page"), ClipboardTextKind::WebUrl);
        assert_eq!(classify_clipboard_text("  https://example.com/img.jpg  "), ClipboardTextKind::WebUrl);
    }

    #[test]
    fn classifies_image_filenames() {
        assert_eq!(classify_clipboard_text("screenshot.png"), ClipboardTextKind::ImageFilename);
        assert_eq!(classify_clipboard_text("photo.JPG"), ClipboardTextKind::ImageFilename);
        assert_eq!(classify_clipboard_text("image.webp"), ClipboardTextKind::ImageFilename);
        assert_eq!(classify_clipboard_text("anim.gif"), ClipboardTextKind::ImageFilename);
        assert_eq!(classify_clipboard_text("vector.svg"), ClipboardTextKind::ImageFilename);
    }

    #[test]
    fn classifies_real_content() {
        assert_eq!(classify_clipboard_text("hello world"), ClipboardTextKind::Content);
        assert_eq!(classify_clipboard_text("see https://example.com for details"), ClipboardTextKind::Content);
        assert_eq!(classify_clipboard_text("line one\nline two"), ClipboardTextKind::Content);
        assert_eq!(classify_clipboard_text("document.pdf"), ClipboardTextKind::Content);
        assert_eq!(classify_clipboard_text("my vacation photo.png"), ClipboardTextKind::Content);
        assert_eq!(classify_clipboard_text("https://a.com\nhttps://b.com"), ClipboardTextKind::Content);
        // A URL plus extra text on the same line is content, not a bare URL.
        assert_eq!(classify_clipboard_text("check this https://example.com"), ClipboardTextKind::Content);
    }

    // --- is_image_metadata_text ---

    #[test]
    fn metadata_text_covers_empty_uri_url_filename() {
        assert!(is_image_metadata_text(""));
        assert!(is_image_metadata_text("   "));
        assert!(is_image_metadata_text("file:///tmp/shot.png"));
        assert!(is_image_metadata_text("https://example.com/img.png"));
        assert!(is_image_metadata_text("screenshot.png"));
    }

    #[test]
    fn content_text_is_not_metadata() {
        assert!(!is_image_metadata_text("hello world"));
        assert!(!is_image_metadata_text("document.pdf"));
        assert!(!is_image_metadata_text("line one\nline two"));
    }

    // --- decide_paste ---

    #[test]
    fn no_image_no_text_is_nothing() {
        assert_eq!(decide_paste(false, None), PasteDecision::Nothing);
    }

    #[test]
    fn no_image_with_text_is_paste_text() {
        assert_eq!(decide_paste(false, Some("hello")), PasteDecision::PasteText);
        assert_eq!(decide_paste(false, Some("")), PasteDecision::PasteText);
    }

    #[test]
    fn image_without_text_is_paste_image() {
        assert_eq!(decide_paste(true, None), PasteDecision::PasteImage);
    }

    #[test]
    fn image_with_metadata_text_is_paste_image() {
        // Screenshot tools that also set an empty text target.
        assert_eq!(decide_paste(true, Some("")), PasteDecision::PasteImage);
        assert_eq!(decide_paste(true, Some("  ")), PasteDecision::PasteImage);
        // Browser "copy image": text target is the image URL.
        assert_eq!(decide_paste(true, Some("https://example.com/photo.jpg")), PasteDecision::PasteImage);
        // File manager copy: text target is a file:// URI.
        assert_eq!(decide_paste(true, Some("file:///home/user/pic.png")), PasteDecision::PasteImage);
        // Bare image filename.
        assert_eq!(decide_paste(true, Some("screenshot.png")), PasteDecision::PasteImage);
    }

    #[test]
    fn image_with_real_content_text_is_paste_text() {
        // Clipboard manager kept a stale image target when fresh text was copied.
        assert_eq!(decide_paste(true, Some("hello world")), PasteDecision::PasteText);
        assert_eq!(decide_paste(true, Some("meeting notes for Tuesday")), PasteDecision::PasteText);
        assert_eq!(decide_paste(true, Some("document.pdf")), PasteDecision::PasteText);
        assert_eq!(decide_paste(true, Some("line one\nline two")), PasteDecision::PasteText);
    }
}
