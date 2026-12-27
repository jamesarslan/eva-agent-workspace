//! Pictures of a conversation: those of tools are kept next to the session and sent while there is
//! room for them, a model that cannot see goes on without them, and so does one that cannot open one.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use super::Harness;
use crate::error::HarnessError;
use crate::event::HarnessEvent;
use crate::message::{ImageRef, Message};
use crate::picture_room::{PictureRoom, Wants};
use crate::saved_outputs::save_picture;
use crate::session::Session;
use crate::tool::ToolOutput;

/// The most that the pictures of tools may take up in one request. They go along again with every
/// step, and services refuse requests of more than about 20 MB.
const ROOM: PictureRoom = PictureRoom { bytes: 10 * 1024 * 1024, count: 20, with_large: 20 };

const NOT_SEEN: &str = "this model cannot see pictures. Go on without it, and tell the person so when it matters";
/// For the person.
pub(super) const BLIND: &str = "This model cannot see pictures, so it goes on without the ones it opened.";

const NOT_OPENED: &str = "it could not be opened. Go on without it, and tell the person so when it matters";
/// So many names stand in a line for the person.
const NAMES: usize = 5;

/// Pictures that the model could not open.
#[derive(Default)]
pub(super) struct NotOpened {
    /// It refused them before, and the session knows it.
    known: Vec<PathBuf>,
    /// Left out now, because one of them may be the reason of a refusal.
    tried: Vec<ImageRef>,
    /// How many ways to find the one were tried.
    ways: usize,
}

/// The parts of a turn that are about pictures.
#[derive(Default)]
pub(super) struct Pictures {
    /// Those that came with the message of this turn. Without them there is nothing to answer.
    sent_now: Vec<PathBuf>,
    not_opened: NotOpened,
    /// What the person already read in this turn.
    told: Vec<String>,
}

pub(super) fn keep(session: &Session, output: &mut ToolOutput) -> Vec<ImageRef> {
    let number = session.messages().len();
    let mut images = Vec::new();
    for (at, picture) in std::mem::take(&mut output.pictures).iter().enumerate() {
        match save_picture(session.path(), number, at, picture) {
            Ok(image) => images.push(image),
            Err(e) => output.content.push_str(&format!("\n[eva: {} could not be kept, so you do not see it: {e}]", picture.name)),
        }
    }
    images
}

pub(super) fn shown_by_tools(request: &[Message]) -> bool {
    request.iter().any(|message| matches!(message, Message::Tool { images, .. } if !images.is_empty()))
}

/// The pictures that came since the last message.
pub(super) fn of_this_turn(messages: &[Message]) -> Vec<PathBuf> {
    let begin = messages.iter().rposition(|message| matches!(message, Message::User { .. })).unwrap_or(0);
    messages[begin..].iter().flat_map(Message::images).map(|image| image.path.clone()).collect()
}

impl Harness {
    /// Get ready for the turn that this message begins.
    pub(super) fn begin_pictures(&self, session: &Session, message: &Message) {
        self.blind.store(false, Ordering::Relaxed);
        *self.pictures() = Pictures {
            sent_now: message.images().iter().map(|image| image.path.clone()).collect(),
            not_opened: NotOpened { known: session.pictures_not_opened(), ..Default::default() },
            told: Vec::new(),
        };
    }

    fn pictures(&self) -> std::sync::MutexGuard<'_, Pictures> {
        self.pictures.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A request with the pictures that go along: those that the model can open, those of tools
    /// while there is room for them, and for a model that cannot see only the ones the person sent
    /// just now.
    pub(super) fn with_pictures<'v>(&self, mut request: Cow<'v, [Message]>) -> Cow<'v, [Message]> {
        if request.iter().all(|message| message.images().is_empty()) {
            return request;
        }
        let pictures = self.pictures();
        let out = &pictures.not_opened;
        let opens = |image: &ImageRef| !out.known.contains(&image.path) && !out.tried.iter().any(|tried| tried.path == image.path);
        if request.iter().flat_map(Message::images).any(|image| !opens(image)) {
            request.to_mut().iter_mut().for_each(|message| message.without_images(opens, NOT_OPENED));
        }
        let now = &pictures.sent_now;
        if self.blind.load(Ordering::Relaxed) {
            if goes_without(&request, now) {
                for message in request.to_mut() {
                    let kept: Vec<ImageRef> = message.images().iter().filter(|image| stays(message, image, now)).cloned().collect();
                    let why = if matches!(message, Message::Tool { .. }) { NOT_SEEN } else { "this model cannot see it" };
                    message.without_images(|image| kept.contains(image), why);
                }
            }
        } else if shown_by_tools(&request) {
            those_that_fit(&mut request);
        }
        request
    }

    /// Whether a model that refused pictures can be asked again without some of them.
    pub(super) fn goes_without_pictures(&self, request: &[Message]) -> bool {
        goes_without(request, &self.pictures().sent_now)
    }

    /// After a refusal because of one picture: leave out the ones that are most likely the reason.
    /// Services do not name it. `false` when it can only be one that the person sent just now.
    pub(super) fn leave_one_out(&self, request: &[Message]) -> bool {
        let mut pictures = self.pictures();
        let Pictures { sent_now, not_opened, .. } = &mut *pictures;
        let broken = |image: &ImageRef| std::fs::read(&image.path).is_ok_and(|bytes| eva_files::is_cut_off(&bytes));
        let since = request.iter().rposition(|message| matches!(message, Message::Assistant { .. })).unwrap_or(0);
        let here: Vec<(usize, &ImageRef)> = request.iter().enumerate()
            .flat_map(|(at, message)| message.images().iter().map(move |image| (at, image)))
            .filter(|(_, image)| !image.is_pdf())
            .collect();
        if here.iter().any(|(_, image)| sent_now.contains(&image.path) && broken(image)) {
            return false;
        }
        while not_opened.ways < 3 {
            let way = not_opened.ways;
            not_opened.ways += 1;
            let likely = |at: usize, image: &ImageRef| match way {
                0 => broken(image),
                1 => at > since,
                _ => true,
            };
            let out: Vec<ImageRef> = here.iter()
                .filter(|(at, image)| !sent_now.contains(&image.path) && likely(*at, image))
                .map(|(_, image)| (*image).clone())
                .collect();
            if !out.is_empty() {
                not_opened.tried.extend(out);
                return true;
            }
        }
        false
    }

    /// The model answered, so the pictures that were left out for it stay out.
    pub(super) fn went_without(&self, session: &mut Session) -> Result<(), HarnessError> {
        let mut pictures = self.pictures();
        let out = &mut pictures.not_opened;
        out.ways = 0;
        let paths: Vec<PathBuf> = std::mem::take(&mut out.tried).into_iter().map(|image| image.path).collect();
        if paths.is_empty() {
            return Ok(());
        }
        out.known.extend(paths.iter().cloned());
        session.leave_pictures_out(paths)
    }

    /// What the person should know about the pictures of the request that is on its way, once in a
    /// turn. `now` are the pictures of the tools in this turn.
    pub(super) fn picture_news(&self, now: &[PathBuf]) -> Vec<HarnessEvent> {
        let mut pictures = self.pictures();
        let without = goes_on_without(&pictures.not_opened.tried);
        let came_now = |about: &PathBuf| now.contains(about) || pictures.sent_now.contains(about);
        let notes: Vec<String> = crate::model::take_picture_notes().into_iter().filter(|(about, _)| came_now(about)).map(|(_, text)| text).collect();
        let mut news = Vec::new();
        for message in without.into_iter().chain(notes) {
            if !pictures.told.contains(&message) {
                pictures.told.push(message.clone());
                news.push(HarnessEvent::Warning { message });
            }
        }
        news
    }
}

fn goes_on_without(tried: &[ImageRef]) -> Option<String> {
    let names: Vec<&str> = tried.iter().take(NAMES).map(|image| image.name.as_str()).collect();
    let names = match tried.len().saturating_sub(NAMES) {
        0 => names.join(", "),
        more => format!("{} and {more} more", names.join(", ")),
    };
    match tried.len() {
        0 => None,
        1 => Some(format!("The model could not open a picture, which may be damaged or too large. It goes on without it: {names}.")),
        _ => Some(format!("The model could not open a picture, which may be damaged or too large. The service does not say which one, so it goes on without these: {names}.")),
    }
}

fn goes_without(request: &[Message], now: &[PathBuf]) -> bool {
    request.iter().any(|message| message.images().iter().any(|image| !stays(message, image, now)))
}

/// A PDF is no picture, and what the person sent just now is what they ask about.
fn stays(message: &Message, image: &ImageRef, now: &[PathBuf]) -> bool {
    matches!(message, Message::User { .. }) && (image.is_pdf() || now.contains(&image.path))
}

/// Leave out the pictures of tools that a request has no room for. Each one leaves a line behind.
fn those_that_fit(request: &mut Cow<'_, [Message]>) {
    let shown: Vec<Wants> = request.iter().enumerate()
        .filter(|(_, message)| matches!(message, Message::Tool { .. }))
        .flat_map(|(at, message)| message.images().iter().enumerate().map(move |(image, shown)| {
            Wants { message: at, image, bytes: std::fs::metadata(&shown.path).map_or(0, |m| m.len()), large: false }
        }))
        .collect();
    let out = ROOM.left_out(request, &shown);
    for gone in out.chunk_by(|a, b| a.message == b.message) {
        let places: Vec<usize> = gone.iter().map(|gone| gone.image).collect();
        request.to_mut()[gone[0].message].without_images_at(&places, "shown earlier; call the tool again to see it");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(dir: &std::path::Path, name: &str, size: usize) -> Message {
        let path = dir.join(name);
        std::fs::write(&path, vec![0; size]).unwrap();
        let image = ImageRef { path, mime: "image/png".into(), name: name.into(), ..Default::default() };
        Message::Tool { tool_call_id: "1".into(), name: "read_file".into(), content: "Picture".into(), is_error: false, images: vec![image] }
    }

    #[test]
    fn the_newest_pictures_go_and_the_others_leave_a_line() {
        let dir = std::env::temp_dir().join(format!("eva-pictures-that-go-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mine = Message::user_with_images("Look", shown(&dir, "mine.png", 9).images().to_vec());
        let all = [mine.clone(), shown(&dir, "old.png", 9), shown(&dir, "large.png", ROOM.bytes as usize), shown(&dir, "new.png", 9)];
        let mut request = Cow::Borrowed(&all[..]);
        those_that_fit(&mut request);
        assert_eq!(request[0], mine, "what the person sent is not touched");
        assert_eq!(request.iter().map(|m| m.images().len()).collect::<Vec<_>>(), [1, 0, 0, 1]);
        assert!(matches!(&request[1], Message::Tool { content, .. } if content.contains("[Image old.png: shown earlier")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
