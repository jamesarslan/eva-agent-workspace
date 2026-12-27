//! English speech becomes words with the library of transcribe.cpp. Eva gets that library ready made,
//! checks it against its hash and starts this program with it, so a fault in it ends this program and
//! not Eva. The program answers like the server of whisper.cpp, on this computer only.
//!
//! [`library`] calls functions of another language, which Rust cannot check. It is the only part of
//! Eva's own code with `unsafe` in it besides the Mac app, and it is kept as small as it can be.
#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod library;
pub mod server;
