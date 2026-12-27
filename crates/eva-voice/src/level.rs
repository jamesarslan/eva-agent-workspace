//! Where somebody speaks and where it is quiet.
use std::collections::VecDeque;
use std::time::Duration;

use crate::engine::RATE;

/// One measure for each 20 ms.
pub(crate) const FRAME: usize = RATE as usize / 50;

pub(crate) const fn frames(ms: usize) -> usize {
    ms / 20
}

/// Quieter than this is silence in every room. It is low: some microphones give very soft sound, and
/// words that are lost are worse than a question about nothing.
const SILENT: u16 = 12;
/// Louder than this counts as speech in every room.
const STRONG: u16 = 1_000;
/// The room is what was heard in the last half minute.
const ROOM: usize = frames(30_000);
/// So much louder than the room is speech.
const OVER: u16 = 3;

/// The loudness of one frame, without the constant part that some microphones add.
pub(crate) fn loudness(frame: &[i16]) -> u16 {
    let count = frame.len().max(1) as f64;
    let middle = frame.iter().map(|s| f64::from(*s)).sum::<f64>() / count;
    (frame.iter().map(|s| (f64::from(*s) - middle).powi(2)).sum::<f64>() / count).sqrt() as u16
}

/// Learns how loud the room is, so that a fan is quiet and a soft voice is not.
#[derive(Debug, Default)]
pub(crate) struct Room(VecDeque<u16>);

impl Room {
    pub(crate) fn hear(&mut self, level: u16) {
        self.0.push_back(level);
        if self.0.len() > ROOM {
            self.0.pop_front();
        }
    }

    /// Louder than this is speech.
    pub(crate) fn limit(&self) -> u16 {
        let mut all: Vec<u16> = self.0.iter().copied().collect();
        if all.is_empty() {
            return SILENT;
        }
        let low = all.len() / 10;
        (*all.select_nth_unstable(low).1).saturating_mul(OVER).clamp(SILENT, STRONG)
    }
}

/// Somebody speaks here: even a short word is loud for a fifth of a second within half a second. A
/// click, a key or the button itself is not, and whisper would make a word of it.
pub(crate) fn speaks(levels: &[u16], limit: u16) -> bool {
    let half = frames(500).min(levels.len()).max(1);
    levels.windows(half).any(|near| near.iter().filter(|level| **level > limit).count() >= frames(200))
}

/// So many frames of this sound are speech.
pub(crate) fn spoken(sound: &[i16]) -> usize {
    let levels: Vec<u16> = sound.chunks_exact(FRAME).map(loudness).collect();
    let mut room = Room::default();
    levels.iter().for_each(|level| room.hear(*level));
    levels.iter().filter(|level| **level > room.limit()).count()
}

/// The sample from which somebody goes on to speak after this time, for two seconds or more. Less is
/// no sign, because whisper is not exact about when a word ended.
pub(crate) fn goes_on(sound: &[i16], after: Duration) -> Option<usize> {
    let levels: Vec<u16> = sound.chunks_exact(FRAME).map(loudness).collect();
    let mut room = Room::default();
    levels.iter().for_each(|level| room.hear(*level));
    let (at, limit) = (frames(after.as_millis() as usize), room.limit());
    let rest = levels.get(at..)?.iter().filter(|level| **level > limit).count();
    (at > 0 && rest >= frames(2_000)).then(|| quietest(&levels, at, at + frames(1_000)) * FRAME)
}

/// The best place to cut a recording: the quietest one of its last part.
pub fn quiet_place(sound: &[i16], last: Duration) -> Duration {
    let levels: Vec<u16> = sound.chunks_exact(FRAME).map(loudness).collect();
    let at = quietest(&levels, levels.len().saturating_sub(frames(last.as_millis() as usize)), levels.len());
    Duration::from_millis(at as u64 * 20)
}

/// The frame with the least sound around it.
pub(crate) fn quietest(levels: &[u16], from: usize, to: usize) -> usize {
    let around = |at: usize| {
        let near = &levels[at.saturating_sub(4)..(at + 5).min(levels.len())];
        near.iter().map(|level| u32::from(*level)).sum::<u32>() / near.len() as u32
    };
    (from..to.min(levels.len())).min_by_key(|at| (around(*at), levels[*at])).unwrap_or(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fan_is_quiet_and_a_soft_voice_is_not() {
        let limit = |levels: &[u16]| {
            let mut room = Room::default();
            levels.iter().for_each(|level| room.hear(*level));
            room.limit()
        };
        assert_eq!(limit(&[]), SILENT);
        // A fan of 200 all the time: only something three times as loud is speech.
        assert_eq!(limit(&[200; 500]), 600);
        // A soft voice in a quiet room, and a microphone that is hardly on.
        assert!(limit(&[5, 5, 90, 80, 100, 95, 100, 90, 110, 100]) < 80);
        assert!(limit(&[1, 2, 5, 15, 25, 39, 20, 13, 3, 24]) < 15);
        // Somebody who speaks without a pause is still heard.
        assert_eq!(limit(&[2500; 500]), STRONG);
    }

    #[test]
    fn a_short_word_is_speech_and_keys_are_not() {
        let word = |loud: usize| [vec![5; 30], vec![40; loud], vec![5; 30]].concat();
        assert!(speaks(&word(10), SILENT) && !speaks(&word(9), SILENT));
        assert!(!speaks(&[word(3), word(3), word(3), word(3)].concat(), SILENT));
        assert!(speaks(&[40; 12], SILENT) && !speaks(&[], SILENT));
    }

    #[test]
    fn speech_after_the_last_word_is_found() {
        let part = |ms: usize, loud: i16| (0..ms * 16).map(move |n| if n % 40 < 20 { loud } else { -loud });
        let sound: Vec<i16> = part(4000, 3000).chain(part(1000, 2)).chain(part(3000, 900)).collect();
        let on = |ms| goes_on(&sound, Duration::from_millis(ms));
        assert!((4000 * 16..5000 * 16).contains(&on(3900).unwrap()), "in the pause");
        assert_eq!((on(6100), on(7900), on(9000), on(0)), (None, None, None, None), "too little, nothing, and no answer at all");
    }

    #[test]
    fn a_constant_part_is_no_sound() {
        assert_eq!(loudness(&[900; FRAME]), 0);
        assert_eq!(loudness(&[100, -100, 100, -100]), 100);
        assert_eq!(quietest(&[9, 9, 9, 9, 9, 9, 9, 9, 1, 0, 1, 9, 9, 9, 9, 9, 9, 9, 9, 9], 2, 18), 9);
    }
}
