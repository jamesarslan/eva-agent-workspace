//! What a file is, how large it may be in a message, and the text that a model can read of it.
//!
//! The web page, the terminal and the tool `read_file` all ask here, so they know the same files and
//! refuse them with the same words. A file is recognised by its bytes, never by its name.

#![forbid(unsafe_code)]

mod kind;
mod notebook;
mod office;
mod pdf;
mod picture;
mod quote;
mod read;
mod shape;
mod xml;

pub use kind::{
    check, check_together, clean_name, image_type, is_pdf, sound_type, Kind, Place, CHAT_TEXT_BYTES, EMPTY, IMAGE_BYTES, LARGE_FILE,
    LARGE_IMAGE, LARGE_OTHER, LARGE_PDF, LARGE_VIDEO, LONG_CHAT_TEXT, LONG_WORK_TEXT, MESSAGE_BYTES, NO_PDF, NO_VIDEO, OTHER_BYTES,
    PDF_BYTES, PER_MESSAGE, VIDEO_BYTES, WORK_TEXT_BYTES, WRONG_KIND,
};
pub use pdf::{pages, pdf_text, pdf_text_path};
pub use picture::{copy_within, fitting, forget_copies, is_unfit, kept_copy, other_picture};
pub use quote::{fenced, first_lines, quoted};
pub use read::{is_document, lines_of, read, Picture, Shown};
pub use shape::{is_cut_off, is_moving, picture_size};
