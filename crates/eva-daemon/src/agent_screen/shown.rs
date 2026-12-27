//! Whether a program has a window on this Mac. A browser there goes on without one, so nothing else
//! tells that the person closed the sign-in window.
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
use objc2_core_graphics::{
    kCGNullWindowID, kCGWindowBounds, kCGWindowOwnerPID, CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo,
    CGWindowListOption,
};

/// Browsers also keep strips and dots that nobody sees. A window, a small popup too, is larger both
/// ways.
const SMALLEST: f64 = 100.0;

type Entry = CFDictionary<CFString, CFType>;

/// All windows count: minimised ones, those of a hidden app and those on another desktop. None when
/// macOS names no windows at all, as for a program without a desktop session. This reads no titles
/// and no contents, so macOS asks nobody for it.
pub(super) fn has_window(pid: u32) -> Option<bool> {
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionAll, kCGNullWindowID)?;
    // SAFETY: macOS documents this list as dictionaries with these texts as keys.
    let list: CFRetained<CFArray<Entry>> = unsafe { CFRetained::cast_unchecked(list) };
    (!list.is_empty()).then(|| list.iter().any(|entry| owner(&entry) == Some(i64::from(pid)) && large(&entry)))
}

fn owner(entry: &Entry) -> Option<i64> {
    // SAFETY: a constant of the system.
    let owner = entry.get(unsafe { kCGWindowOwnerPID })?;
    owner.downcast_ref::<CFNumber>()?.as_i64()
}

/// One without a size counts as a window, so that no sign-in is cut off.
fn large(entry: &Entry) -> bool {
    // SAFETY: a constant of the system.
    let Some(bounds) = entry.get(unsafe { kCGWindowBounds }) else { return true };
    let mut place = CGRect::default();
    // SAFETY: `place` is valid for the call, which takes only what it knows from the dictionary.
    let read = unsafe { CGRectMakeWithDictionaryRepresentation(bounds.downcast_ref::<CFDictionary>(), &mut place) };
    !read || place.size.width >= SMALLEST && place.size.height >= SMALLEST
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test may run without a desktop. With one, some program always has a window there.
    #[test]
    fn a_program_without_a_window_has_none() {
        let Some(own) = has_window(std::process::id()) else { return };
        assert!(!own, "a test shows no window");
        let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionAll, kCGNullWindowID).unwrap();
        let list: CFRetained<CFArray<Entry>> = unsafe { CFRetained::cast_unchecked(list) };
        let owners: Vec<_> = list.iter().filter_map(|entry| owner(&entry)).collect();
        assert_eq!(owners.len(), list.len(), "every window has an owner");
        assert!(list.iter().any(|entry| large(&entry)) && list.iter().any(|entry| !large(&entry)), "sizes are not read");
    }
}
