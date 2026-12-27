//! The page and Eva agree on which files can be sent.

use eva_files::{
    CHAT_TEXT_BYTES, EMPTY, IMAGE_BYTES, LARGE_IMAGE, LARGE_OTHER, LARGE_PDF, LARGE_VIDEO, LONG_CHAT_TEXT, LONG_WORK_TEXT, MESSAGE_BYTES,
    OTHER_BYTES, PDF_BYTES, PER_MESSAGE, VIDEO_BYTES, WORK_TEXT_BYTES, WRONG_KIND,
};

#[test]
fn the_web_page_has_the_same_limits_and_says_the_same() {
    let page = include_str!("../web/ui/chat-attachments.js");
    for words in [WRONG_KIND, EMPTY, LARGE_IMAGE, LARGE_VIDEO, LARGE_PDF, LARGE_OTHER, LONG_WORK_TEXT] {
        assert!(page.contains(&format!("\"{words}\"")), "{words}");
    }
    // There is a button for the second half of this one.
    let (first, _) = LONG_CHAT_TEXT.split_once(". ").unwrap();
    assert!(page.contains(&format!("\"{first}.\"")), "{first}");
    let (kb, mb) = (1024, 1024 * 1024);
    for (name, bytes) in [("IMAGE_BYTES", IMAGE_BYTES), ("VIDEO_BYTES", VIDEO_BYTES as usize), ("PDF_BYTES", PDF_BYTES as usize),
        ("WORK_TEXT_BYTES", WORK_TEXT_BYTES), ("OTHER_BYTES", OTHER_BYTES as usize), ("MESSAGE_BYTES", MESSAGE_BYTES as usize)] {
        assert!(page.contains(&format!("const {name} = {} * MB;", bytes / mb)), "{name}");
    }
    assert!(page.contains(&format!("const CHAT_TEXT_BYTES = {} * KB;", CHAT_TEXT_BYTES / kb)));
    assert!(page.contains(&format!("const MAX_FILES = {PER_MESSAGE};")));
}
