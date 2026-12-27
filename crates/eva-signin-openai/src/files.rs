//! The private files of the sign-ins: one for each account, and the name of this computer.

#[cfg(any(windows, test))]
use std::ffi::OsString;
use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(windows)]
use std::sync::OnceLock;

/// Keeps others from changing an account until it is dropped, also other programs of Eva.
pub trait Held {}

pub trait Files: Send + Sync {
    /// The names of all files, in the order of the alphabet.
    fn names(&self) -> io::Result<Vec<String>>;
    /// `None` when there is no such file.
    fn read(&self, name: &str) -> io::Result<Option<String>>;
    /// Replaces the whole file in one step. Only the owner may read it.
    fn write(&self, name: &str, text: &str) -> io::Result<()>;
    fn remove(&self, name: &str) -> io::Result<()>;
    /// Waits until nobody else holds `name`. An error when this computer cannot promise that.
    fn hold(&self, name: &str) -> io::Result<Box<dyn Held>>;
}

/// A folder on the disk.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    fn folder_path(&self) -> io::Result<PathBuf> {
        let normalized: PathBuf = self.0.components().collect();
        if matches!(normalized.components().next_back(), Some(Component::Normal(_))) {
            Ok(normalized)
        } else {
            Err(invalid("login folder path must name a folder"))
        }
    }

    fn existing_folder(&self) -> io::Result<Option<PathBuf>> {
        let folder = self.folder_path()?;
        match not_found(fs::symlink_metadata(&folder))? {
            None => Ok(None),
            Some(meta) => check_folder_meta(&meta).map(|()| Some(folder)),
        }
    }

    fn existing_file(&self, name: &str) -> io::Result<Option<PathBuf>> {
        validate_name(name)?;
        let Some(folder) = self.existing_folder()? else { return Ok(None) };
        let path = folder.join(name);
        Ok(check_target(&path, "account file")?.then_some(path))
    }

    fn made(&self) -> io::Result<PathBuf> {
        let folder = self.folder_path()?;
        let created = match not_found(fs::symlink_metadata(&folder))? {
            Some(meta) => {
                check_folder_meta(&meta)?;
                false
            }
            None => {
                if let Some(parent) = folder.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent)?;
                }
                let mut dir = fs::DirBuilder::new();
                #[cfg(unix)]
                std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
                match dir.create(&folder) {
                    Ok(()) => true,
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                        check_folder_meta(&fs::symlink_metadata(&folder)?)?;
                        false
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        if let Err(error) = ensure_private_folder(&folder, created) {
            if created {
                let _ = fs::remove_dir(&folder);
            }
            return Err(error);
        }
        Ok(folder)
    }

    fn write_via(&self, name: &str, temp_name: &str, text: &str) -> io::Result<()> {
        validate_name(name)?;
        validate_name(temp_name)?;
        let folder = self.made()?;
        let target = folder.join(name);
        check_target(&target, "account file")?;
        write_temp(&folder.join(temp_name), &target, text)
    }
}

fn new_temp(temp: &Path) -> io::Result<File> {
    let mut options = open_options(false, true);
    // Keep other data handles out until the new file is private, written and
    // synced. Windows still allows the system tool to set the access rules.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    options.create_new(true).open(temp)
}

fn write_temp(temp: &Path, target: &Path, text: &str) -> io::Result<()> {
    // If creating the temp file fails (for example AlreadyExists), we do not own it and must not remove it.
    let mut file = new_temp(temp)?;
    let written = (|| -> io::Result<()> {
        ensure_private_file(&file, temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        check_target(target, "account file")?;
        fs::rename(temp, target)
    })();
    if written.is_err() {
        let _ = fs::remove_file(temp);
    }
    written
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}

fn not_found<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_options(read: bool, write: bool) -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.read(read).write(write);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
        if write {
            opts.mode(0o600);
        }
    }
    opts
}

fn validate_name(name: &str) -> io::Result<()> {
    let bad = name.is_empty()
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| matches!(c, '/' | '\\' | '\0' | ':') || c.is_control())
        || is_windows_reserved(name);
    if !bad && Path::new(name).components().eq([Component::Normal(OsStr::new(name))]) {
        Ok(())
    } else {
        Err(invalid("invalid file name"))
    }
}

fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("");
    match stem.as_bytes() {
        [_, _, _] => ["CON", "PRN", "AUX", "NUL"].iter().any(|r| stem.eq_ignore_ascii_case(r)),
        [a, b, c, b'1'..=b'9'] => [*a, *b, *c].eq_ignore_ascii_case(b"COM") || [*a, *b, *c].eq_ignore_ascii_case(b"LPT"),
        _ => false,
    }
}

fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn check_folder_meta(meta: &Metadata) -> io::Result<()> {
    if is_link(meta) {
        Err(invalid("login folder cannot be a link"))
    } else if !meta.is_dir() {
        Err(invalid("login folder is not a directory"))
    } else {
        Ok(())
    }
}

fn check_file_meta(meta: &Metadata, what: &str) -> io::Result<()> {
    #[cfg(unix)]
    let extra_links = std::os::unix::fs::MetadataExt::nlink(meta) > 1;
    #[cfg(not(unix))]
    let extra_links = false;
    if is_link(meta) || extra_links {
        Err(invalid(&format!("{what} cannot be a link")))
    } else if !meta.is_file() {
        Err(invalid(&format!("{what} is not a regular file")))
    } else {
        Ok(())
    }
}

fn check_target(path: &Path, what: &str) -> io::Result<bool> {
    match not_found(fs::symlink_metadata(path))? {
        None => Ok(false),
        Some(meta) => check_file_meta(&meta, what).map(|()| true),
    }
}

#[cfg(unix)]
fn ensure_mode(file: &File, mode: u32, dir: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = file.metadata()?;
    let expected = if dir { meta.is_dir() } else { meta.is_file() };
    if !expected {
        return Err(invalid(if dir { "login folder is not a directory" } else { "target is not a regular file" }));
    }
    if meta.permissions().mode() & 0o7777 != mode {
        file.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

fn ensure_private_folder(folder: &Path, created: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = created;
        ensure_mode(&open_options(true, false).open(folder)?, 0o700, true)
    }
    #[cfg(windows)]
    {
        // Only ACL a folder we created; leave preexisting or unrelated folders untouched.
        if created { protect_windows_path(folder, true) } else { Ok(()) }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (folder, created);
        Ok(())
    }
}

fn ensure_private_file(file: &File, path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = path;
        ensure_mode(file, 0o600, false)
    }
    #[cfg(windows)]
    {
        let _ = file;
        protect_windows_path(path, false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, path);
        Ok(())
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn system_tool(exe: &str) -> io::Result<PathBuf> {
    let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR"));
    let path = windows_system_exe(root.as_deref(), exe)?;
    let meta = fs::symlink_metadata(&path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(invalid("Windows system tool is invalid"));
    }
    Ok(path)
}

#[cfg(windows)]
fn current_windows_sid() -> io::Result<&'static str> {
    use std::os::windows::process::CommandExt;

    static SID: OnceLock<String> = OnceLock::new();
    if let Some(sid) = SID.get() {
        return Ok(sid.as_str());
    }
    let output = Command::new(system_tool("whoami.exe")?)
        .args(["/user", "/fo", "csv", "/nh"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other("could not read current user SID"));
    }
    let sid = parse_whoami_sid(&String::from_utf8_lossy(&output.stdout))?;
    Ok(SID.get_or_init(|| sid).as_str())
}

#[cfg(windows)]
fn protect_windows_path(path: &Path, directory: bool) -> io::Result<()> {
    use std::os::windows::process::CommandExt;

    let sid = current_windows_sid()?;
    let tool = system_tool("icacls.exe")?;
    // A new object can have explicit grants, including a logon SID, even if
    // its parent passes on no rules. Removing inheritance alone keeps them.
    // Only freshly created, empty paths come here. Reset their explicit
    // entries, then replace inherited access before writing any account data.
    let mut reset = Command::new(&tool);
    reset.arg(path).args(["/reset", "/L", "/Q"]);
    let mut grant = Command::new(&tool);
    grant.args(icacls_args(path, sid, directory));
    for command in [&mut reset, &mut grant] {
        let output = command.creation_flags(CREATE_NO_WINDOW).output()?;
        if !output.status.success() {
            return Err(io::Error::new(ErrorKind::PermissionDenied, "could not set private permissions"));
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn windows_system_exe(system_root: Option<&OsStr>, exe: &str) -> io::Result<PathBuf> {
    let root = system_root
        .filter(|v| !v.is_empty())
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "SystemRoot is not set"))?;
    let root = root.to_str().ok_or_else(|| invalid("SystemRoot is not valid UTF-8"))?;
    let b = root.as_bytes();
    let drive_abs = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    if !drive_abs || root.contains('\0') || root.split(['\\', '/']).any(|part| part == "..") {
        return Err(invalid("SystemRoot must be an absolute drive path"));
    }
    Ok(PathBuf::from(format!("{}\\System32\\{exe}", root.trim_end_matches(['\\', '/']))))
}

#[cfg(any(windows, test))]
fn parse_whoami_sid(output: &str) -> io::Result<String> {
    let err = || io::Error::other("could not read current user SID");
    let mut lines = output.lines().map(str::trim).filter(|line| !line.is_empty());
    let (Some(line), None) = (lines.next(), lines.next()) else { return Err(err()) };
    let rest = next_csv_field(line).and_then(|(_, rest)| rest.strip_prefix(',')).ok_or_else(err)?;
    let (sid, tail) = next_csv_field(rest).ok_or_else(err)?;
    let sid = sid.trim();
    if !tail.is_empty() || !is_valid_windows_sid(sid) {
        return Err(err());
    }
    Ok(sid.to_owned())
}

#[cfg(any(windows, test))]
fn next_csv_field(line: &str) -> Option<(&str, &str)> {
    let Some(after_open) = line.strip_prefix('"') else {
        return Some(line.split_at(line.find(',').unwrap_or(line.len())));
    };
    let bytes = after_open.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            if bytes.get(i + 1) == Some(&b'"') {
                i += 2;
                continue;
            }
            let rest = &after_open[i + 1..];
            return (rest.is_empty() || rest.starts_with(',')).then_some((&after_open[..i], rest));
        }
        i += 1;
    }
    None
}

#[cfg(any(windows, test))]
fn is_valid_windows_sid(sid: &str) -> bool {
    let Some(rest) = sid.strip_prefix("S-1-") else { return false };
    let mut parts = rest.split('-');
    let valid = |p: &str| !p.is_empty() && p.len() <= 20 && p.bytes().all(|b| b.is_ascii_digit());
    parts.next().is_some_and(valid) && parts.next().is_some_and(valid) && parts.all(valid)
}

#[cfg(any(windows, test))]
fn icacls_args(path: &Path, sid: &str, directory: bool) -> Vec<OsString> {
    let grant = if directory { format!("*{sid}:(OI)(CI)F") } else { format!("*{sid}:F") };
    let mut args = vec![path.as_os_str().to_os_string()];
    args.extend(
        ["/inheritance:r", "/remove:g", "*S-1-1-0", "/remove:g", "*S-1-5-11", "/remove:g", "*S-1-5-32-545", "/grant:r", &grant, "/L", "/Q"]
            .into_iter()
            .map(OsString::from),
    );
    args
}

impl Held for File {}

impl Files for Folder {
    fn names(&self) -> io::Result<Vec<String>> {
        let Some(folder) = self.existing_folder()? else { return Ok(Vec::new()) };
        let Some(entries) = not_found(fs::read_dir(&folder))? else { return Ok(Vec::new()) };
        let mut names = Vec::new();
        for entry in entries {
            let Some(entry) = not_found(entry)? else { continue };
            let Some(meta) = not_found(fs::symlink_metadata(entry.path()))? else { continue };
            if is_link(&meta) || !meta.is_file() {
                continue;
            }
            if let Ok(name) = entry.file_name().into_string() {
                if validate_name(&name).is_ok() {
                    names.push(name);
                }
            }
        }
        names.sort();
        Ok(names)
    }

    fn read(&self, name: &str) -> io::Result<Option<String>> {
        let Some(path) = self.existing_file(name)? else { return Ok(None) };
        let Some(mut file) = not_found(open_options(true, false).open(&path))? else { return Ok(None) };
        check_file_meta(&file.metadata()?, "account file")?;
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        Ok(Some(text))
    }

    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        validate_name(name)?;
        let temp_name = format!(".{name}.{}.{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        self.write_via(name, &temp_name, text)
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        if let Some(path) = self.existing_file(name)? {
            not_found(fs::remove_file(&path))?;
        }
        Ok(())
    }

    fn hold(&self, name: &str) -> io::Result<Box<dyn Held>> {
        validate_name(name)?;
        let folder = self.made()?;
        let path = folder.join(format!(".{name}.lock"));
        check_target(&path, "lock file")?;
        let file = open_options(false, true).create(true).truncate(false).open(&path)?;
        check_file_meta(&file.metadata()?, "lock file")?;
        file.lock()?;
        // On Unix fchmod is an in-process syscall; on Windows the empty lock holds no secrets
        // and running icacls on a held lock slows polls and can interfere with renewals.
        #[cfg(unix)]
        ensure_private_file(&file, &path)?;
        Ok(Box::new(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_does_not_delete_preexisting_temp_file_on_create_new_collision() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder::new(dir.path().join("chatgpt"));
        folder.write("acct.json", "original").unwrap();

        let temp_name = ".acct.json.taken";
        let temp_path = dir.path().join("chatgpt").join(temp_name);
        fs::write(&temp_path, "owned-by-other").unwrap();

        let err = folder.write_via("acct.json", temp_name, "updated").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&temp_path).unwrap(), "owned-by-other");
        assert_eq!(folder.read("acct.json").unwrap().as_deref(), Some("original"));
    }

    #[test]
    fn write_cleans_up_temp_file_when_post_create_step_fails() {
        let dir = tempfile::tempdir().unwrap();
        let login_dir = dir.path().join("chatgpt");
        let folder = Folder::new(&login_dir);
        folder.write("ok.json", "ok").unwrap();

        // Target is a directory: create_new succeeds for temp, then post-create target check/rename fails,
        // and the temp file we created must be removed.
        let target_dir = login_dir.join("dir_target");
        fs::create_dir(&target_dir).unwrap();
        let temp_path = login_dir.join(".dir_target.temp");
        assert!(write_temp(&temp_path, &target_dir, "data").is_err());
        assert!(!temp_path.exists());

        // Public write also rejects directory target and leaves no temp files.
        assert!(folder.write("dir_target", "data").is_err());
        let leftover: Vec<_> = fs::read_dir(&login_dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(".dir_target."))
            .collect();
        assert!(leftover.is_empty(), "leftover temp files: {leftover:?}");
    }

    #[test]
    fn rejects_non_simple_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder::new(dir.path().join("chatgpt"));
        folder.write("good.json", "ok").unwrap();

        let bad_names = [
            "",
            ".",
            "..",
            "../escape.json",
            "sub/file.json",
            "sub\\file.json",
            "/abs.json",
            "\\abs.json",
            "a/",
            "a\\",
            "a:stream",
            "C:drive.json",
            "bad\0name",
            "bad\nname",
            "trailing.",
            "trailing ",
            "CON",
            "nul.json",
            "com1.json",
            "LPT9.txt",
        ];

        for bad in bad_names {
            assert_eq!(folder.read(bad).unwrap_err().kind(), ErrorKind::InvalidInput, "read({bad:?})");
            assert_eq!(folder.write(bad, "x").unwrap_err().kind(), ErrorKind::InvalidInput, "write({bad:?})");
            assert_eq!(folder.remove(bad).unwrap_err().kind(), ErrorKind::InvalidInput, "remove({bad:?})");
            assert_eq!(folder.hold(bad).err().unwrap().kind(), ErrorKind::InvalidInput, "hold({bad:?})");
        }
    }

    #[test]
    fn basic_roundtrip_remove_and_hold_work() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder::new(dir.path().join("chatgpt"));

        assert!(folder.names().unwrap().is_empty());
        assert_eq!(folder.read("missing.json").unwrap(), None);
        folder.remove("missing.json").unwrap();

        let held = folder.hold("acct").unwrap();
        folder.write("acct.json", "first").unwrap();
        folder.write("acct.json", "second").unwrap();
        assert_eq!(folder.read("acct.json").unwrap().as_deref(), Some("second"));
        assert!(folder.names().unwrap().contains(&"acct.json".to_owned()));
        drop(held);

        folder.remove("acct.json").unwrap();
        assert_eq!(folder.read("acct.json").unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_preserves_private_permissions_including_preexisting_folder_and_lock() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let login_dir = dir.path().join("chatgpt");
        fs::create_dir(&login_dir).unwrap();
        fs::set_permissions(&login_dir, fs::Permissions::from_mode(0o755)).unwrap();

        // Preexisting overly broad lock file.
        let lock_path = login_dir.join(".acct.lock");
        fs::write(&lock_path, "").unwrap();
        fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o644)).unwrap();

        let folder = Folder::new(&login_dir);
        let held = folder.hold("acct").unwrap();
        folder.write("acct.json", "fake-bytes").unwrap();
        drop(held);

        assert_eq!(fs::metadata(&login_dir).unwrap().permissions().mode() & 0o7777, 0o700);
        assert_eq!(fs::metadata(login_dir.join("acct.json")).unwrap().permissions().mode() & 0o7777, 0o600);
        assert_eq!(fs::metadata(&lock_path).unwrap().permissions().mode() & 0o7777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn unix_refuses_symlinked_folder_account_file_and_lock() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let outside_file = outside.join("secret.json");
        fs::write(&outside_file, "outside-data").unwrap();

        // Linked login folder (with and without trailing slash).
        let linked_dir = dir.path().join("linked_chatgpt");
        symlink(&outside, &linked_dir).unwrap();
        for path in [linked_dir.clone(), PathBuf::from(format!("{}/", linked_dir.display()))] {
            let folder = Folder::new(path);
            assert!(folder.names().is_err());
            assert!(folder.read("secret.json").is_err());
            assert!(folder.write("new.json", "x").is_err());
            assert!(folder.remove("secret.json").is_err());
            assert!(folder.hold("secret").is_err());
        }
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "outside-data");

        // Linked account file and lock inside a real login folder.
        let login_dir = dir.path().join("real_chatgpt");
        let folder = Folder::new(&login_dir);
        folder.write("good.json", "ok").unwrap();

        let linked_acct = login_dir.join("linked.json");
        symlink(&outside_file, &linked_acct).unwrap();
        assert!(folder.read("linked.json").is_err());
        assert!(folder.write("linked.json", "overwrite").is_err());
        assert!(folder.remove("linked.json").is_err());
        assert!(!folder.names().unwrap().contains(&"linked.json".to_owned()));
        assert!(linked_acct.symlink_metadata().is_ok());
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "outside-data");

        let linked_lock = login_dir.join(".acct.lock");
        symlink(&outside_file, &linked_lock).unwrap();
        assert!(folder.hold("acct").is_err());
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "outside-data");
    }

    #[cfg(unix)]
    #[test]
    fn unix_refuses_hardlinked_account_file_and_lock() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.json");
        fs::write(&outside, "outside-data").unwrap();

        let login_dir = dir.path().join("chatgpt");
        let folder = Folder::new(&login_dir);
        folder.write("good.json", "ok").unwrap();

        let hard_acct = login_dir.join("hard.json");
        fs::hard_link(&outside, &hard_acct).unwrap();
        assert!(folder.read("hard.json").is_err());
        assert!(folder.write("hard.json", "overwrite").is_err());
        assert!(folder.remove("hard.json").is_err());

        let hard_lock = login_dir.join(".hard.lock");
        fs::hard_link(&outside, &hard_lock).unwrap();
        assert!(folder.hold("hard").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn only_the_current_user_can_read_new_sign_in_files_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let login = dir.path().join("account folder");
        let account = Folder::new(&login);
        for value in ["first", "replacement"] {
            account.write("test.json", value).unwrap();
            assert_eq!(account.read("test.json").unwrap().as_deref(), Some(value));
            check_private_access(&login, &login.join("test.json"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn new_sign_in_paths_drop_explicit_grants_before_the_first_write() {
        use std::os::windows::process::CommandExt;

        let parent = tempfile::tempdir().unwrap();
        let login = parent.path().join("account folder");
        let temp = login.join("empty.tmp");
        let tool = system_tool("icacls.exe").unwrap();
        let add_rule = |path: &Path| {
            let result = Command::new(&tool)
                .arg(path)
                .args(["/grant", "*S-1-5-18:R", "/L", "/Q"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .unwrap();
            assert!(result.status.success());
        };
        // Simulate explicit entries on a new directory and on an empty
        // account file, independent of the permissions on the test runner.
        fs::create_dir(&login).unwrap();
        add_rule(&login);
        ensure_private_folder(&login, true).unwrap();
        let file = new_temp(&temp).unwrap();
        add_rule(&temp);
        assert!(File::open(&temp).is_err());
        ensure_private_file(&file, &temp).unwrap();
        assert!(File::open(&temp).is_err());
        drop(file);
        check_private_access(&login, &temp);
        assert!(fs::read(&temp).unwrap().is_empty());
    }

    #[cfg(windows)]
    fn check_private_access(folder: &Path, file: &Path) {
        use std::os::windows::process::CommandExt;

        let powershell = system_tool(r"WindowsPowerShell\v1.0\powershell.exe").unwrap();
        // Inspect the effective entries by SID, independent of the display language.
        let check = r#"
            $ErrorActionPreference = 'Stop'
            $me = [Security.Principal.WindowsIdentity]::GetCurrent().User
            foreach ($path in @($env:CHECK_FOLDER, $env:CHECK_FILE)) {
                $acl = Get-Acl -LiteralPath $path
                if (!$acl.AreAccessRulesProtected) { exit 1 }
                $rules = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
                if (!$rules.Count) { exit 2 }
                foreach ($r in $rules) {
                    if ($r.IsInherited -or $r.IdentityReference -ne $me -or
                        $r.AccessControlType -ne 'Allow') { exit 3 }
                }
            }
        "#;
        let result = Command::new(&powershell)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", check])
            // Windows PowerShell must load its own Get-Acl, even when
            // PowerShell 7 started the test with its module search path.
            .env_remove("PSModulePath")
            .env("CHECK_FOLDER", folder)
            .env("CHECK_FILE", file)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(result.status.success(), "private access check failed ({})", result.status);
    }

    #[test]
    fn windows_sid_parsing_and_tool_paths() {
        let sid = parse_whoami_sid("\"HOST\\demo-user\",\"S-1-5-21-100-200-300-1001\"\r\n").unwrap();
        assert_eq!(sid, "S-1-5-21-100-200-300-1001");

        let comma_user = parse_whoami_sid("\"DOMAIN\\User, Demo \"\"One\"\"\",\"S-1-12-1-10-20-30-40\"\n").unwrap();
        assert_eq!(comma_user, "S-1-12-1-10-20-30-40");

        for bad in [
            "",
            "\"HOST\\demo-user\"",
            "\"HOST\\demo-user\",\"not-a-sid\"",
            "\"HOST\\demo-user\",\"S-1-5\"",
            "\"HOST\\demo-user\",\"S-1-5-21-100;calc\"",
            "\"HOST\\a\",\"S-1-5-18\"\n\"HOST\\b\",\"S-1-5-19\"",
        ] {
            let err = parse_whoami_sid(bad).unwrap_err();
            assert!(!err.to_string().contains("demo-user"));
        }

        assert_eq!(
            windows_system_exe(Some(OsStr::new("C:\\Windows")), "icacls.exe").unwrap(),
            PathBuf::from("C:\\Windows\\System32\\icacls.exe")
        );
        assert_eq!(
            windows_system_exe(Some(OsStr::new("D:\\Win\\")), "whoami.exe").unwrap(),
            PathBuf::from("D:\\Win\\System32\\whoami.exe")
        );
        assert!(windows_system_exe(None, "icacls.exe").is_err());
        assert!(windows_system_exe(Some(OsStr::new("relative\\Windows")), "icacls.exe").is_err());
        assert!(windows_system_exe(Some(OsStr::new("\\\\server\\share")), "icacls.exe").is_err());
        assert!(windows_system_exe(Some(OsStr::new("C:\\Windows\\..\\Other")), "icacls.exe").is_err());

        let dir_args = icacls_args(Path::new("C:\\data\\chatgpt"), "S-1-5-21-1-2-3-1000", true);
        assert_eq!(
            dir_args,
            vec![
                OsString::from("C:\\data\\chatgpt"),
                OsString::from("/inheritance:r"),
                OsString::from("/remove:g"),
                OsString::from("*S-1-1-0"),
                OsString::from("/remove:g"),
                OsString::from("*S-1-5-11"),
                OsString::from("/remove:g"),
                OsString::from("*S-1-5-32-545"),
                OsString::from("/grant:r"),
                OsString::from("*S-1-5-21-1-2-3-1000:(OI)(CI)F"),
                OsString::from("/L"),
                OsString::from("/Q"),
            ]
        );
        let file_args = icacls_args(Path::new("C:\\data\\chatgpt\\.acct.1.0"), "S-1-5-21-1-2-3-1000", false);
        assert_eq!(
            file_args,
            vec![
                OsString::from("C:\\data\\chatgpt\\.acct.1.0"),
                OsString::from("/inheritance:r"),
                OsString::from("/remove:g"),
                OsString::from("*S-1-1-0"),
                OsString::from("/remove:g"),
                OsString::from("*S-1-5-11"),
                OsString::from("/remove:g"),
                OsString::from("*S-1-5-32-545"),
                OsString::from("/grant:r"),
                OsString::from("*S-1-5-21-1-2-3-1000:F"),
                OsString::from("/L"),
                OsString::from("/Q"),
            ]
        );
    }
}
