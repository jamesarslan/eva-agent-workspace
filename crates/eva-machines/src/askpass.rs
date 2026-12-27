//! One password for one question.
//!
//! OpenSSH does the sign-in. When it needs a password it starts the program named in
//! `SSH_ASKPASS` and hands it the question. That program is Eva itself in a tiny mode
//! ([`ask`]): it carries the question over a private socket to the running Eva, which
//! gives the password out once, for the password question of this one computer, and to
//! nothing else.

use zeroize::Zeroizing;

/// Names the socket. It holds no secret.
pub const SOCKET_ENV: &str = "EVA_SSH_QUESTION";

/// ssh reads at most this much of an answer.
const MOST: usize = 1023;

/// A password on its way. It has no `Debug` and no `Clone`, and its memory is wiped at the end.
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    /// ssh cuts an answer at the end of the line and after 1023 bytes.
    pub fn usable(&self) -> bool {
        !self.0.is_empty() && self.0.len() <= MOST && !self.0.contains(['\n', '\r', '\0'])
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

/// Overwrite bytes that held a password.
pub fn wipe(bytes: &mut [u8]) {
    use zeroize::Zeroize;
    bytes.zeroize();
}

/// Who signs in where, as ssh itself says it in its questions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Who {
    pub user: String,
    pub host: String,
}

impl Who {
    /// Read from `ssh -G`, which knows the person's SSH settings.
    pub(crate) fn read(settings: &str) -> Self {
        let value = |key: &str| {
            settings.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(' '))
                .map(str::trim).unwrap_or_default().to_owned()
        };
        let alias = value("hostkeyalias");
        Self {
            user: value("user"),
            host: if alias.is_empty() || alias == "none" { value("hostname") } else { alias },
        }
    }
}

/// What ssh wants to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// The password of this user on this computer.
    Password,
    /// The password of another computer, for example of one on the way there.
    Elsewhere,
    /// The passphrase of a key on this computer.
    Passphrase,
    HostKey,
    /// A code, a new password or anything Eva does not know.
    Other,
}

/// ssh cuts long names in its question.
fn head(text: &str, most: usize) -> &str {
    text.get(..most).unwrap_or(text)
}

pub(crate) fn question(prompt: &str, who: &Who) -> Question {
    let said = prompt.trim().to_lowercase();
    let (user, host) = (who.user.to_lowercase(), who.host.to_lowercase());
    if user.is_empty() || host.is_empty() {
        return Question::Other;
    }
    let ending = "'s password:";
    if said == format!("{user}@{host}{ending}")
        || said == format!("{}@{}{ending}", head(&user, 30), head(&host, 128))
    {
        return Question::Password;
    }
    if let Some(rest) = said.strip_prefix(&format!("({user}@{host}) ")) {
        let asked = rest.trim();
        let mine = asked == "password:" || asked == "password"
            || asked == format!("password for {user}:")
            || asked.starts_with(&format!("password for {user}@")) && asked.ends_with(':')
            || asked.starts_with(&format!("{user}@")) && asked.ends_with(ending);
        return if mine { Question::Password } else { Question::Other };
    }
    if said.starts_with("enter passphrase") {
        Question::Passphrase
    } else if said.contains("continue connecting") || said.contains("fingerprint") {
        Question::HostKey
    } else if said.ends_with(ending) {
        Question::Elsewhere
    } else {
        Question::Other
    }
}

/// The one try. It answers the right question once and stops at anything else.
pub(crate) struct Try {
    who: Who,
    secret: Option<Secret>,
    /// Why it stopped. `Password` here means: the same password was asked for again.
    pub stopped: Option<Question>,
    pub given: bool,
}

impl Try {
    pub fn new(who: Who, secret: Secret) -> Self {
        Self { who, secret: Some(secret), stopped: None, given: false }
    }

    /// The answer to a question, or nothing: then the sign-in ends here.
    pub fn answer(&mut self, prompt: &str) -> Option<Secret> {
        let asked = question(prompt, &self.who);
        if asked == Question::Password && self.stopped.is_none() {
            if let Some(secret) = self.secret.take() {
                self.given = true;
                return Some(secret);
            }
        }
        self.secret = None;
        self.stopped.get_or_insert(asked);
        None
    }
}

/// Eva's tiny mode: ssh started this program with a question. Returns the exit code.
#[cfg(unix)]
pub fn ask(socket: &std::path::Path) -> i32 {
    use std::io::{Read, Write};
    use std::net::Shutdown;
    use std::time::Duration;
    // ssh sets this for a yes or no, or only to show something. Neither is a password.
    if std::env::var_os("SSH_ASKPASS_PROMPT").is_some() {
        return 1;
    }
    let Some(prompt) = std::env::args().nth(1) else {
        return 1;
    };
    let answer = || -> std::io::Result<Zeroizing<Vec<u8>>> {
        let mut eva = std::os::unix::net::UnixStream::connect(socket)?;
        eva.set_read_timeout(Some(Duration::from_secs(10)))?;
        eva.write_all(prompt.as_bytes())?;
        eva.shutdown(Shutdown::Write)?;
        // Room from the start, so that no half answer stays behind in memory.
        let mut answer = Zeroizing::new(Vec::with_capacity(2 * MOST));
        eva.take(MOST as u64).read_to_end(&mut answer)?;
        Ok(answer)
    };
    match answer() {
        Ok(mut answer) if !answer.is_empty() => {
            answer.push(b'\n');
            let mut out = std::io::stdout().lock();
            i32::from(out.write_all(&answer).and_then(|_| out.flush()).is_err())
        }
        _ => 1,
    }
}

#[cfg(not(unix))]
pub fn ask(_: &std::path::Path) -> i32 {
    1
}

/// Where the questions arrive: a socket in a folder that only this user can open.
#[cfg(unix)]
pub(crate) struct Desk {
    folder: std::path::PathBuf,
    socket: std::os::unix::net::UnixListener,
}

#[cfg(unix)]
impl Desk {
    pub fn open() -> std::io::Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut random = [0u8; 12];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
            .map_err(|_| std::io::Error::other("no random numbers"))?;
        let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
        // The path of a socket has to be short.
        let temp = std::env::temp_dir();
        let temp = if temp.as_os_str().len() > 60 { std::path::PathBuf::from("/tmp") } else { temp };
        let folder = temp.join(format!("eva-{name}"));
        std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
        let path = folder.join("ask");
        let socket = std::os::unix::net::UnixListener::bind(&path)
            .and_then(|socket| socket.set_nonblocking(true).map(|()| socket));
        let ready = socket.and_then(|socket| {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map(|()| socket)
        });
        match ready {
            Ok(socket) => Ok(Self { folder, socket }),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&folder);
                Err(e)
            }
        }
    }

    pub fn path(&self) -> std::path::PathBuf {
        self.folder.join("ask")
    }

    /// Answer a question that waits. `false` when it was refused.
    pub fn serve(&self, answer: &mut dyn FnMut(&str) -> Option<Secret>) -> bool {
        use std::io::{Read, Write};
        use std::time::Duration;
        let Ok((mut caller, _)) = self.socket.accept() else {
            return true;
        };
        let _ = caller.set_nonblocking(false);
        let _ = caller.set_read_timeout(Some(Duration::from_secs(5)));
        let mut prompt = Vec::new();
        if (&mut caller).take(4096).read_to_end(&mut prompt).is_err() {
            return true;
        }
        match std::str::from_utf8(&prompt).ok().and_then(answer) {
            Some(secret) => caller.write_all(secret.bytes()).is_ok(),
            None => false,
        }
    }
}

#[cfg(unix)]
impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.path());
        let _ = std::fs::remove_dir(&self.folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Who {
        Who { user: "Mila".into(), host: "gpu-box".into() }
    }

    #[test]
    fn only_the_password_question_of_this_computer_is_recognised() {
        for (prompt, expected) in [
            ("Mila@gpu-box's password: ", Question::Password),
            ("(Mila@gpu-box) Password: ", Question::Password),
            ("(mila@GPU-box) Password:", Question::Password),
            ("(Mila@gpu-box) Password for Mila@gpu-box:", Question::Password),
            ("(Mila@gpu-box) Mila@gpu-box's password: ", Question::Password),
            ("Mila@jump-box's password: ", Question::Elsewhere),
            ("root@gpu-box's password: ", Question::Elsewhere),
            ("Enter passphrase for key '/home/user/.ssh/id_ed25519': ", Question::Passphrase),
            ("Enter passphrase for Mila@gpu-box's password: ", Question::Passphrase),
            ("The authenticity of host 'gpu-box' can't be established.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ", Question::HostKey),
            ("(Mila@gpu-box) Verification code: ", Question::Other),
            ("(Mila@gpu-box) New password: ", Question::Other),
            ("(Mila@gpu-box) One-time password (OATH) for `mila': ", Question::Other),
            ("(Mila@jump-box) Password: ", Question::Other),
            ("Password: ", Question::Other),
            ("Allow use of key?", Question::Other),
            ("", Question::Other),
        ] {
            assert_eq!(question(prompt, &me()), expected, "{prompt}");
        }
        let long = Who { user: "u".repeat(40), host: "h".repeat(140) };
        let cut = format!("{}@{}'s password: ", "u".repeat(30), "h".repeat(128));
        assert_eq!(question(&cut, &long), Question::Password);
        assert_eq!(question("@'s password: ", &Who::default()), Question::Other);
    }

    #[test]
    fn the_password_is_given_once_and_never_after_a_strange_question() {
        let secret = || Secret::new("correct horse".into());
        let mut one = Try::new(me(), secret());
        assert_eq!(one.answer("Mila@gpu-box's password: ").unwrap().bytes(), b"correct horse");
        assert!(one.answer("(Mila@gpu-box) Password: ").is_none());
        assert_eq!((one.given, one.stopped), (true, Some(Question::Password)));

        for strange in ["Enter passphrase for key 'k': ", "Are you sure you want to continue connecting (yes/no)?", "(Mila@gpu-box) Code: "] {
            let mut one = Try::new(me(), secret());
            assert!(one.answer(strange).is_none(), "{strange}");
            assert!(one.answer("Mila@gpu-box's password: ").is_none(), "{strange}");
            assert!(!one.given && one.stopped.is_some_and(|q| q != Question::Password));
        }
    }

    #[test]
    fn ssh_would_cut_these_passwords() {
        for bad in ["", "two\nlines", "a\rb", "nul\0", &"x".repeat(1024)] {
            assert!(!Secret::new(bad.to_owned()).usable());
        }
        assert!(Secret::new("pass word 'with' \"signs\" \\ and ü".into()).usable());
    }

    #[test]
    fn the_name_in_the_question_comes_from_the_ssh_settings() {
        let settings = "user mila\nhostname 192.0.2.10\nport 2222\nuserknownhostsfile x\n";
        assert_eq!(Who::read(settings), Who { user: "mila".into(), host: "192.0.2.10".into() });
        let alias = format!("{settings}hostkeyalias gpu-box\n");
        assert_eq!(Who::read(&alias).host, "gpu-box");
    }

    #[cfg(unix)]
    #[test]
    fn the_socket_is_private_and_gone_afterwards() {
        use std::os::unix::fs::PermissionsExt;
        let desk = Desk::open().unwrap();
        let (folder, path) = (desk.folder.clone(), desk.path());
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder), mode(&path)), (0o700, 0o600));
        assert!(path.as_os_str().len() < 100);
        // Nobody waits: that is no refusal.
        assert!(desk.serve(&mut |_| unreachable!()));
        drop(desk);
        assert!(!folder.exists());
    }
}
