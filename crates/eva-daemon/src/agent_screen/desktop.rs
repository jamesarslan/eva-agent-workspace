//! A separate X server with an ephemeral authority file. Only connect to
//! the Unix socket selected by this instance of Xvfb. Never inherit DISPLAY.
use super::{Action, ChildGuard, Home, Result, HEIGHT, WIDTH};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::{DefaultStream, RustConnection};

// Xvfb uses a 24-bit BGR image with one padding byte per pixel on the
// supported little-endian Linux hosts. PNG preserves small terminal glyphs.
pub(super) fn encode(data: &[u8]) -> Result<String> {
    let mut rgb = Vec::with_capacity(data.len() / 4 * 3);
    for bgra in data.chunks_exact(4) {
        rgb.extend_from_slice(&[bgra[2], bgra[1], bgra[0]]);
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, WIDTH.into(), HEIGHT.into());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| "display")?;
    writer.write_image_data(&rgb).map_err(|_| "display")?;
    writer.finish().map_err(|_| "display")?;
    Ok(STANDARD.encode(bytes))
}

#[cfg(test)]
#[test]
fn full_desktop_fits_the_frame_pipe_and_preserves_rgb() {
    let mut data = vec![0u8; usize::from(WIDTH) * usize::from(HEIGHT) * 4];
    // An unusually hard to compress frame, including a known first pixel.
    let mut n = 1u32;
    for byte in &mut data {
        n = n.wrapping_mul(1664525).wrapping_add(1013904223);
        *byte = (n >> 24) as u8;
    }
    data[..4].copy_from_slice(&[0x34, 0x52, 0xac, 0]);
    let encoded = encode(&data).unwrap();
    assert!(encoded.len() + 65536 < super::MAX_REPLY as usize);
    let decoded = STANDARD.decode(encoded).unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(decoded))
        .read_info()
        .unwrap();
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut buf).unwrap();
    assert_eq!(&buf[..3], &[0xac, 0x52, 0x34]);
}

pub(super) struct Desktop {
    clients: Vec<ChildGuard>,
    connection: RustConnection,
    keys: std::collections::BTreeMap<u32, (u8, bool)>,
    display: String,
    home: Home,
    authority: tempfile::NamedTempFile,
    server: ChildGuard,
}

fn auth(home: &Home, path: &std::path::Path, display: &str, cookie: &[u8]) -> Result<()> {
    let mut child = ChildGuard(
        home.program("/usr/bin/xauth")
            .arg("-f")
            .arg(path)
            .arg("-q")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|_| "display")?,
    );
    let mut input = child.0.stdin.take().ok_or("display")?;
    let hex = cookie
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    writeln!(input, "add {display} . {hex}").map_err(|_| "display")?;
    drop(input);
    if !child.0.wait().map_err(|_| "display")?.success() {
        return Err("display");
    }
    Ok(())
}

impl Desktop {
    pub fn new(home: Home) -> Result<Self> {
        let authority = tempfile::NamedTempFile::new_in(&home.home).map_err(|_| "folder")?;
        let mut cookie = [0u8; 16];
        getrandom::getrandom(&mut cookie).map_err(|_| "display")?;
        // Xvfb loads the cookie before publishing its chosen display.
        auth(&home, authority.path(), ":0", &cookie)?;
        let mut screen = home.program("/usr/bin/Xvfb");
        screen
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                &format!("{WIDTH}x{HEIGHT}x24"),
                "-nolisten",
                "tcp",
                "-noreset",
                "-auth",
            ])
            .arg(authority.path())
            .stdout(Stdio::piped());
        // The programs on this screen end with it. When this helper is killed, nothing below runs,
        // so the system ends the screen.
        eva_web::lifeline::tie(&mut screen, libc::SIGTERM);
        let mut server = ChildGuard(screen.spawn().map_err(|_| "display")?);
        let mut number = String::new();
        BufReader::new(server.0.stdout.take().ok_or("display")?)
            .read_line(&mut number)
            .map_err(|_| "display")?;
        let n = number.trim().parse::<u16>().map_err(|_| "display")?;
        let display = format!(":{n}");
        auth(&home, authority.path(), &display, &cookie)?;
        if server.0.try_wait().map_err(|_| "display")?.is_some() {
            return Err("display");
        }
        let socket = UnixStream::connect(format!("/tmp/.X11-unix/X{n}")).map_err(|_| "display")?;
        let (stream, _) = DefaultStream::from_unix_stream(socket).map_err(|_| "display")?;
        let connection = RustConnection::connect_to_stream_with_auth_info(
            stream,
            0,
            b"MIT-MAGIC-COOKIE-1".to_vec(),
            cookie.to_vec(),
        )
        .map_err(|_| "display")?;
        let setup = connection.setup();
        if setup.roots.len() != 1
            || setup.roots[0].width_in_pixels != WIDTH
            || setup.roots[0].height_in_pixels != HEIGHT
        {
            return Err("display");
        }
        let first = setup.min_keycode;
        let mapping = connection
            .get_keyboard_mapping(first, setup.max_keycode - first + 1)
            .map_err(|_| "display")?
            .reply()
            .map_err(|_| "display")?;
        let mut keys = std::collections::BTreeMap::new();
        for (i, pair) in mapping
            .keysyms
            .chunks(usize::from(mapping.keysyms_per_keycode).max(1))
            .enumerate()
        {
            for (shift, key) in pair.iter().take(2).enumerate() {
                if *key > 0 {
                    keys.entry(*key).or_insert((first + i as u8, shift == 1));
                }
            }
        }
        let mut desktop = Self {
            clients: Vec::new(),
            connection,
            keys,
            display,
            home,
            authority,
            server,
        };
        let wm = if std::path::Path::new("/usr/bin/xfwm4").is_file() {
            "/usr/bin/xfwm4"
        } else {
            "/usr/bin/openbox"
        };
        let mut command = desktop.home.program("/usr/bin/dbus-run-session");
        desktop.configure(&mut command);
        command.args(["--", wm]);
        if wm.ends_with("xfwm4") {
            command.arg("--compositor=off");
        }
        let mut child = ChildGuard(command.spawn().map_err(|_| "display")?);
        std::thread::sleep(Duration::from_millis(350));
        if child.0.try_wait().map_err(|_| "display")?.is_some() {
            return Err("display");
        }
        desktop.clients.push(child);
        Ok(desktop)
    }

    pub fn configure(&self, command: &mut Command) {
        command
            .env("DISPLAY", &self.display)
            .env("XAUTHORITY", self.authority.path());
    }

    pub fn launch(&mut self, app: &str) -> Result<Value> {
        self.clients
            .retain_mut(|c| matches!(c.0.try_wait(), Ok(None)));
        if self.clients.len() >= 12 {
            return Err("busy");
        }
        let name = if app == "files" {
            "/usr/bin/thunar"
        } else {
            "/usr/bin/xfce4-terminal"
        };
        if !std::path::Path::new(name).is_file() {
            return Err("app");
        }
        let mut cmd = self.home.program("/usr/bin/dbus-run-session");
        self.configure(&mut cmd);
        cmd.args(["--", name]);
        if app == "files" {
            cmd.arg(&self.home.home);
        } else {
            cmd.arg("--disable-server");
        }
        self.clients
            .push(ChildGuard(cmd.spawn().map_err(|_| "app")?));
        Ok(json!({}))
    }

    pub fn windows(&self) -> Result<Value> {
        let c = &self.connection;
        let root = c.setup().roots[0].root;
        let atom = |name: &[u8]| c.intern_atom(true, name).ok()?.reply().ok().map(|r| r.atom);
        let list = atom(b"_NET_CLIENT_LIST_STACKING").ok_or("display")?;
        let title = atom(b"_NET_WM_NAME").ok_or("display")?;
        let focused = c
            .get_input_focus()
            .ok()
            .and_then(|r| r.reply().ok())
            .map(|r| r.focus);
        let props = c
            .get_property(false, root, list, AtomEnum::WINDOW, 0, 64)
            .map_err(|_| "display")?
            .reply()
            .map_err(|_| "display")?;
        let mut windows = Vec::new();
        for id in props.value32().into_iter().flatten() {
            let Ok(size) = c.get_geometry(id).map_err(|_| "closed")?.reply() else {
                continue;
            };
            let Ok(pos) = c
                .translate_coordinates(id, root, 0, 0)
                .map_err(|_| "closed")?
                .reply()
            else {
                continue;
            };
            let Ok(name) = c
                .get_property(false, id, title, AtomEnum::ANY, 0, 48)
                .map_err(|_| "closed")?
                .reply()
            else {
                continue;
            };
            windows.push(
                json!({"title":String::from_utf8_lossy(&name.value),"x":pos.dst_x,"y":pos.dst_y,
                "width":size.width,"height":size.height,"focused":Some(id)==focused}),
            );
        }
        Ok(json!({"width":WIDTH,"height":HEIGHT,"windows":windows}))
    }

    pub fn frame(&mut self) -> Result<Vec<u8>> {
        let root = self.connection.setup().roots[0].root;
        let shot = self
            .connection
            .get_image(ImageFormat::Z_PIXMAP, root, 0, 0, WIDTH, HEIGHT, u32::MAX)
            .map_err(|_| "closed")?
            .reply()
            .map_err(|_| "closed")?;
        if shot.depth != 24 || shot.data.len() != usize::from(WIDTH) * usize::from(HEIGHT) * 4 {
            return Err("display");
        }
        Ok(shot.data)
    }
    fn event(&self, kind: u8, detail: u8, x: u16, y: u16) -> Result<()> {
        self.connection
            .xtest_fake_input(
                kind,
                detail,
                0,
                self.connection.setup().roots[0].root,
                x as i16,
                y as i16,
                0,
            )
            .map_err(|_| "closed")?;
        Ok(())
    }
    fn key(&self, key: u32, shift: bool, ctrl: bool, alt: bool, meta: bool) -> Result<()> {
        let (code, needs_shift) = self.keys.get(&key).copied().ok_or("key")?;
        let mut modifiers = Vec::new();
        for (enabled, sym) in [
            (shift || needs_shift, 0xffe1),
            (ctrl, 0xffe3),
            (alt, 0xffe9),
            (meta, 0xffeb),
        ] {
            if enabled {
                modifiers.push(self.keys.get(&sym).ok_or("key")?.0);
            }
        }
        for &k in &modifiers {
            self.event(KEY_PRESS_EVENT, k, 0, 0)?;
        }
        self.event(KEY_PRESS_EVENT, code, 0, 0)?;
        self.event(KEY_RELEASE_EVENT, code, 0, 0)?;
        for k in modifiers.into_iter().rev() {
            self.event(KEY_RELEASE_EVENT, k, 0, 0)?;
        }
        Ok(())
    }
    pub fn input(&self, a: &Action) -> Result<Value> {
        match a.op.as_str() {
            "type" => {
                let text = a.text.replace("\r\n", "\n");
                if text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
                {
                    return Err("key");
                }
                for c in text.chars() {
                    let stroke = |key| self.key(key, false, false, false, false);
                    match c {
                        '\r' | '\n' => stroke(0xff0d)?,
                        '\t' => stroke(0xff09)?,
                        _ if self.keys.contains_key(&(c as u32)) => stroke(c as u32)?,
                        _ => {
                            self.key('u' as u32, true, true, false, false)?;
                            for digit in format!("{:x}", c as u32).chars() {
                                stroke(digit as u32)?;
                            }
                            stroke(0xff0d)?;
                        }
                    }
                }
            }
            "key" => {
                let key = match a.key.as_str() {
                    "Backspace" => 0xff08,
                    "Tab" => 0xff09,
                    "Enter" => 0xff0d,
                    "Escape" => 0xff1b,
                    "Home" => 0xff50,
                    "ArrowLeft" => 0xff51,
                    "ArrowUp" => 0xff52,
                    "ArrowRight" => 0xff53,
                    "ArrowDown" => 0xff54,
                    "PageUp" => 0xff55,
                    "PageDown" => 0xff56,
                    "End" => 0xff57,
                    "Delete" => 0xffff,
                    _ => a.key.chars().next().ok_or("key")? as u32,
                };
                self.key(key, a.shift, a.ctrl, a.alt, a.meta)?;
            }
            _ => {
                let (x, y) = a.point()?;
                self.event(MOTION_NOTIFY_EVENT, 0, x, y)?;
                let scroll = a.op == "scroll";
                let button = if scroll {
                    if a.dy > 0 {
                        5
                    } else {
                        4
                    }
                } else if a.right {
                    3
                } else {
                    1
                };
                if a.op != "move" {
                    for _ in 0..if scroll {
                        3
                    } else if a.double {
                        2
                    } else {
                        1
                    } {
                        if a.op != "up" {
                            self.event(BUTTON_PRESS_EVENT, button, 0, 0)?;
                        }
                        if a.op != "down" {
                            self.event(BUTTON_RELEASE_EVENT, button, 0, 0)?;
                        }
                    }
                }
            }
        }
        self.connection.flush().map_err(|_| "closed")?;
        Ok(json!({}))
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // Xvfb removes its socket and lock on TERM, not on KILL. Clients
        // and their private D-Bus sessions exit when their X server exits.
        if matches!(self.server.0.try_wait(), Ok(None)) {
            // SAFETY: this is our unreaped child process, never a user display.
            unsafe {
                libc::kill(self.server.0.id() as i32, libc::SIGTERM);
            }
            for _ in 0..20 {
                if !matches!(self.server.0.try_wait(), Ok(None)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
