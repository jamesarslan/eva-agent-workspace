//! Which pictures of a conversation go along when there are too many for one request.
//!
//! A service keeps what it read of a conversation as long as its beginning stays the same. So
//! several of the oldest go at once, and then nothing changes for a while. The pictures are counted
//! from the oldest message on, so the same conversation always leads to the same ones.

use crate::message::{ImageRef, Message};

/// How much one request takes.
#[derive(Clone, Copy, Debug)]
pub struct PictureRoom {
    pub bytes: u64,
    pub count: usize,
    /// How many when one of them is large.
    pub with_large: usize,
}

/// A picture that wants to go along.
#[derive(Clone, Debug)]
pub struct Wants {
    /// The place of its message, and its own place in it.
    pub message: usize,
    pub image: usize,
    pub bytes: u64,
    pub large: bool,
}

/// A picture that there is no room for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoRoom {
    pub message: usize,
    pub image: usize,
    /// The message with the pictures that took its place.
    pub since: usize,
}

impl PictureRoom {
    fn holds(&self, pictures: &[&Wants], part: usize) -> bool {
        let count = if pictures.iter().any(|picture| picture.large) { self.with_large.min(self.count) } else { self.count };
        pictures.len() <= count / part && pictures.iter().map(|picture| picture.bytes).sum::<u64>() <= self.bytes / part as u64
    }

    /// The pictures that stay out. `pictures` are in the order of the conversation. Those of a
    /// message, or of the calls of one reply, push out older ones first.
    pub fn left_out(&self, messages: &[Message], pictures: &[Wants]) -> Vec<NoRoom> {
        let mut part = 0;
        let parts: Vec<usize> = messages.iter().map(|message| {
            part += usize::from(matches!(message, Message::User { .. } | Message::Assistant { .. }));
            part
        }).collect();
        let (mut kept, mut out) = (Vec::new(), Vec::new());
        for new in pictures.chunk_by(|a, b| parts[a.message] == parts[b.message]) {
            let mut older = kept.len();
            kept.extend(new);
            if self.holds(&kept, 1) {
                continue;
            }
            while !kept.is_empty() && if older > 0 { !self.holds(&kept, 2) } else { !self.holds(&kept, 1) } {
                let gone: &Wants = kept.remove(0);
                out.push(NoRoom { message: gone.message, image: gone.image, since: new[0].message });
                older = older.saturating_sub(1);
            }
        }
        out
    }
}

impl Message {
    /// Say `why` in place of the pictures at these places of the message.
    pub fn without_images_at(&mut self, places: &[usize], why: &str) {
        let gone: Vec<ImageRef> = self.images().iter().enumerate().filter(|(at, _)| places.contains(at)).map(|(_, image)| image.clone()).collect();
        self.without_images(|image| !gone.contains(image), why);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left_out(room: PictureRoom, messages: &[Message], pictures: &[(usize, u64, bool)]) -> Vec<(usize, usize)> {
        let wants: Vec<Wants> = pictures.iter().map(|(message, bytes, large)| Wants { message: *message, image: 0, bytes: *bytes, large: *large }).collect();
        room.left_out(messages, &wants).into_iter().map(|out| (out.message, out.since)).collect()
    }

    #[test]
    fn several_of_the_oldest_go_at_once_and_a_longer_conversation_changes_nothing_before() {
        let messages: Vec<Message> = (0..12).map(|_| Message::user("Look")).collect();
        let room = PictureRoom { bytes: 100, count: 6, with_large: 6 };
        let pictures: Vec<_> = (0..12).map(|n| (n, 1, false)).collect();
        let all = left_out(room, &messages, &pictures);
        assert_eq!(all, [(0, 6), (1, 6), (2, 6), (3, 6), (4, 10), (5, 10), (6, 10), (7, 10)]);
        for end in 1..=12 {
            let so_far = left_out(room, &messages[..end], &pictures[..end]);
            assert!(all.starts_with(&so_far), "{end}: {so_far:?}");
        }
    }

    #[test]
    fn the_newest_ones_stay_as_long_as_they_fit_alone() {
        let messages: Vec<Message> = (0..4).map(|_| Message::user("Look")).collect();
        let room = PictureRoom { bytes: 100, count: 9, with_large: 2 };
        assert_eq!(left_out(room, &messages, &[(0, 60, false), (1, 60, false)]), [(0, 1)]);
        assert_eq!(left_out(room, &messages, &[(0, 60, false), (1, 40, false)]), []);
        assert_eq!(left_out(room, &messages, &[(0, 10, false), (1, 60, false), (1, 60, false)]), [(0, 1), (1, 1)]);
        assert_eq!(left_out(room, &messages, &[(0, 1, false), (1, 1, false), (2, 1, true), (3, 1, false)]), [(0, 2), (1, 2)]);
    }
}
